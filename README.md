# LayerLens Engine

Simulates multi-material 3D prints and renders them photo-realistically. The engine voxelises the deposited plastic and
path-traces it on the GPU (wgpu: Metal, Vulkan, DX12) with layer lines, top-surface toolpaths, seams, colour layering and
filament translucency. It has no windows, dialogs or file formats of its own: applications embed it, for example
[LayerLens](https://github.com/Huntler/LayerLens), the G-code viewer.

```
G-code ──▶ layerlens-gcode ──▶ Toolpaths ──▶ layerlens-voxel ──▶ Volume ──▶ layerlens-render ──▶ image / widget
```

`Toolpaths` is the only input. `layerlens-heightgrid` makes it from a grid of column heights without
G-code; other programs can build it directly (see `layerlens-toolpath`).

The [scene guide](crates/render/scenes/README.md) explains how to make scenes.

## Build

The G-code of the tests and the demo prints are in [Git LFS](https://git-lfs.com). Install it before you clone, or run
`git lfs install && git lfs pull` afterwards.

```sh
cargo test --release --workspace   # GPU tests skip without a GPU
```

Rust 2024, stable toolchain. Create the GPU device with `layerlens_render::required_limits`: wgpu's default limits allow
too few storage buffers, and the renderer would panic.

## Workspace

| Crate | Role |
|---|---|
| `layerlens-toolpath` | the print as data (`Toolpaths`): the only input of the voxeliser and renderer |
| `layerlens-gcode` | parser + interpreter → `Toolpaths`; `.gcode.3mf`; `synth` fixtures |
| `layerlens-heightgrid` | grid of column heights + filament swaps → `Toolpaths` with perimeters and ±45° infill |
| `layerlens-optics` | filaments, TD model, colour maths, library (TOML) |
| `layerlens-voxel` | stadium rasteriser → sparse brick `Volume`, budget and presets |
| `layerlens-render` | wgpu path tracer, settings, SVGF denoiser, stills, CPU reference |
| `layerlens-simulate` | what the printer really lays down: nozzle pressure, heat, stress, plastic in the air. Constants in `CONSTANTS.md`, a print to measure them in `CALIBRATION.md` |
| `layerlens-inspect` | flaws of a simulated print and the fit of assembled parts, measured on the beads |
| `layerlens-optimize` | finds the slicer settings that print a part best: slice, simulate, inspect, learn. The app brings the slicer |
| `layerlens-egui` | `SceneView` widget for egui/eframe hosts |

`layerlens-render` has two optional features, both on by
default: `settings-book` (the book scene and its font) and `looks` (photo post-processing).

Benchmark: `cargo run --release -p layerlens-render --example bench` times fixed scenes from both apps. Save reference images
with `-- --save DIR` before a change and check the new ones with `-- --compare DIR`.

Library example: `cargo run --release -p layerlens-render --example render_file -- in.gcode out.png`.

Not done: `.bgcode`, silk anisotropy, bridge droop, rounded top edges.

## Tests

```sh
cargo test --release --workspace
fuzz/run.sh                                  # fuzz the readers; needs nightly Rust and cargo-fuzz
LAYERLENS_UPDATE_SNAPSHOTS=1 cargo test --release -p layerlens-render --test snapshots   # after an intended change of the look
```

## Licence

[CC BY-NC-SA 4.0](LICENSE): you may use, change and share the engine for non-commercial purposes if you name the authors.
Forks and other changed versions that you share must use the same licence. The font and the filament data keep their own licences, see
[NOTICE](NOTICE).

## How the simulation works

The simulation follows the G-code move by move, in the order the printer makes the moves, so every line meets what the earlier ones left behind.
It is a model of the **fluid**: it solves how the melt warms up and flows in the hot end, how it spreads below the nozzle over what
is already there, and how it gets stiff as it cools. How wide a line gets, where it is pushed to and what becomes of a surplus follow
from printer settings, temperatures and material. What the nozzle leaves behind is then measured and stored as pieces of line, *beads*,
with a position, a width and a height. The code is in `crates/simulate/src`. The same file, settings and seed always give the same print.

There are three methods. **Fluid** (the default) is what this section describes. **Process** follows the same moves but lays lines by rules
instead of solving the flow; it is many times faster. **Fast** adds the effects to the finished print.

```
G-code ─▶ firmware planner ─▶ hot end ─▶ melt film ─▶ gravity ─▶ next layer
              + vibration    flow + heat   │  ▲       what hangs sags or falls
                                           ▼  │
                                   heat in the whole part
G-code ─▶ stress in the growing part ─────────────────▶ bends the finished print
```

### 1. Motion

*In `plan.rs`, `ringing.rs`, `profiles.rs`.*

The planner of the firmware is rebuilt: trapezoidal speeds with full look-ahead, limited at corners by jerk (Marlin, Bambu), square corner
velocity (Klipper) or junction deviation. This gives the true speed and time at every point.

Each axis then rings like a weight on a spring. With $e$ the distance from the commanded position and $a$ the acceleration:

$$e'' + 2\zeta\omega\,e' + \omega^2 e = -a$$

The acceleration is constant within a ramp, so this is solved exactly instead of in small steps. Input shaping (ZV, MZV) splits
each command into delayed impulses. Friction in the guides makes an axis trail behind.

### 2. The melt in the hot end

*In `channel.rs`, `nozzle.rs`, `flow.rs`, `polymer.rs`.*

The melt runs through a melt zone, a cone and the bore. Its viscosity $\eta$ follows the Cross-WLF model, with numbers from measurements of
filaments where there are any: it falls with temperature $T$ and with shear rate $\dot\gamma$.

$$\eta = \frac{\eta_0(T)}{1 + (\eta_0(T)\,\dot\gamma / \tau^*)^{1-n}}$$

At every station the shear stress grows evenly from the middle to the wall, which gives the profile of the speed. The heat is
marched downstream: the plastic carries it along, takes it up from the wall and warms itself by its friction.

$$\rho c_p\,v\,\frac{\partial T}{\partial z} = \frac{1}{r}\frac{\partial}{\partial r}\left(k\,r\,\frac{\partial T}{\partial r}\right) + \eta\,\dot\gamma^2$$

So at a high flow the melt comes out with a cold core, colder than the nozzle is set, and needs more pressure. Melt, filament and Bowden tube give
way under this pressure, so the flow lags behind the feeder. Thin starts, thick corners, seams, ooze and strings all follow from this
one store of plastic. Pressure advance and retraction act on it as they do on the printer.

### 3. The melt below the nozzle

*In `film.rs`, `process/fluid.rs`, `process/land.rs`, `process/trail.rs`.*

The gap below the nozzle is much thinner than the nozzle's flat face is wide, so the melt flows like the lubricant in a bearing. It sticks to the
part below and to the face that moves above it, and pressure $p$ drives it to where there is less (Reynolds' equation). With $v$ the
thickness of the melt, $U$ the speed of the nozzle and $q$ what comes out of the bore:

$$\frac{\partial v}{\partial t} + \nabla\cdot(\theta\,U\,C - S\,\nabla p) = q$$

$S$ and $C$ follow from the viscosity through the height of the film, and $\theta$ is the share of the gap that is filled: the edges of the melt are
free, and where the gap is not full there is no pressure. This is solved on cells of an eighth of the bore (0.05 mm at 0.4 mm) that move with the nozzle, over the
real surface of the part. In six layers through the height the melt cools on the part, is kept warm by the nozzle and is heated by its
friction, so it gets a stiff skin on cold plastic.

The pressure acts back on the hot end, lifts the nozzle a little and pushes thin walls aside, which makes lumps. The hot metal melts what stands
in its way and takes it along. Every step balances: over a whole print the plastic laid is the filament fed, within 1 %.

### 4. Heat and welding

*In `thermal.rs`, `cooling.rs`, `heat.rs`, `polymer.rs`.*

The heat equation is solved on a grid that fills as the plastic is laid, in cells of 0.6 mm (larger for very big prints). The heat capacity $c$
depends on the temperature, with its step at the glass transition and the melting heat of crystals:

$$\rho c(T)\,\frac{\partial T}{\partial t} = \nabla\cdot(k\,\nabla T) + q$$

Free faces lose heat to air moved by the fans, and the first layer loses it to the plate. The part fan is a jet around the nozzle that reaches faces
turned away from it less.

How a line cools in its first seconds is finer than that grid, so it is followed through its own height, in thin slices from the plastic below to the
air above. Two lines weld while the polymer chains can crawl across the seam (reptation). The strength reached is

$$s \sim \left(\int \frac{dt}{t_\mathrm{rep}(T)}\right)^{1/4}$$

where the reptation time $t_\mathrm{rep}$ follows from the same viscosity curve as the flow. As the melt cools it also shrinks by about a tenth, so
every layer ends a little below the nozzle. This gives the strength of every layer.

### 5. Plastic in the air

*In `collapse.rs`, `strand.rs`, `ground.rs`, `strings.rs`.*

Where too little of a line's width has plastic below it, the nozzle cannot press it down and it becomes a **strand**: a chain of short pieces, each
with three rings of their own temperature. Weight, air drag, tension, bending, contact and friction are solved together in every step (implicit
Euler with Newton's method). Each ring is a viscoelastic Maxwell body, so one law covers melt, rubber and glass.

There is no rule for the longest possible bridge. A strand spans a gap, droops, sticks to what it touches while hot, or falls, and the next
layer is laid on whatever came of it.

### 6. Stress and warping

*In `stress.rs`, `trouble.rs`, `lean.rs`.*

Every new layer shrinks on the cooler one below. A coarse grid of elastic cells is solved as the part grows. The plate holds like springs that let go
where they are pulled harder than the grip of this plastic on this plate, so corners lift. Afterwards the part cools to room temperature.
Where the stress is higher than the weld, layers split. The nozzle can hit what stands too high, knock over a slender part, or
make a motor lose steps, which shifts all later layers.

### 7. Rendering

The beads go into a bounding volume hierarchy and are path-traced as round-sided bodies, so grooves cast real shadows. A voxel copy of the print
tells how deep each filament lies and lets light shine through thin, translucent layers.

### Inspection and optimization

`layerlens-inspect` compares every simulated bead with the planned one and groups the differences into flaws. `layerlens-optimize` uses Bayesian optimization: a
Gaussian process learns from the versions tried so far how good others are likely to be, and picks the most promising one next.

### How far to trust it

Parts of the model were compared with published measurements, and the flow below the nozzle with a published full flow solution (of a melt with
constant viscosity):

| What | Compared with | Result |
|---|---|---|
| Width and height of a line, 6 cases | Comminal et al., *Additive Manufacturing* 2018, 20 | widths 10 to 14 % too small, heights within 6 % |
| Force on the nozzle, the same cases | the same | wrong by up to a factor of 2.6 (too much plastic) or 0.26 (high gap) |
| Pressure in the hot end, ABS and PLA | Colón et al., *Additive Manufacturing* 2023, 73, 103700, and others | 0.80 × on average; ABS a third too low |
| Cooling of a wall of ABS | Seppala and Migler, *Additive Manufacturing* 2016, 12, 71 | within 13 K; the heat loss is fitted |
| Sag of cooling PLA strands | Pricci, *Polymers* 2025, 17(21), 2858 | 0.79 × the measured sag on average |
| Lift of ABS blocks, 30 to 120 mm | Ramian et al., *Materials* 2021, 14(22), 7070 | 0.98 × on average, each within 25 %; one factor is fitted |
| Weld strength of PLA | Heuer et al., *Manufacturing Rev.* 2021, 8, 32 | same order of magnitude |

Left out of the flow: the elasticity of the melt (it does not swell behind the bore), stretching at the entry of the bore, gravity and surface
tension in the film (a thousand times weaker than the pressure). The edge of the film is as high as the gap instead of round, so a bead gets its
round sides afterwards. A line in the air is a strand (section 5), not a film. The flow model as a whole has not been compared with a measured
line of a real printer yet.

Overhangs and bridges were also adjusted to photos of a test part from a Bambu Lab X2D. Other values are estimates, above all the grip of the plate and the
stress that stays in the plastic. [CONSTANTS.md](CONSTANTS.md) lists every
constant and marks the estimated ones, and [CALIBRATION.md](CALIBRATION.md) describes a print to measure them with. Treat the result as a well-founded guess, not as a guarantee.
