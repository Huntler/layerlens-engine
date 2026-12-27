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
It is a model of **lines**, not of the fluid inside them: each piece of line, a *bead*, has a position, a width, a height and a
temperature history. The code is in `crates/simulate/src`. The same file, settings and seed always give the same print.

```
G-code ─▶ firmware planner ─▶ nozzle ─▶ laid line ─▶ gravity ─▶ next layer
              + vibration     pressure     │  ▲       what hangs sags or falls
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

### 2. Nozzle

*In `nozzle.rs`, `flow.rs`, `polymer.rs`.*

The melt runs through a melt zone, a cone and the bore. Its viscosity follows the Cross-WLF model: it falls with temperature and with shear.
The pressure comes slice by slice from the shear stress $\tau$ at the wall:

$$\Delta P = \frac{4\,\tau\,L}{D}$$

Melt, filament and Bowden tube give way under this pressure, so the flow lags behind the feeder (about 31 ms for PLA with a direct
drive, 238 ms for TPU). Thin starts, thick corners, seams, ooze and strings all follow from this one store of plastic. Pressure advance and
retraction act on it as they do on the printer.

### 3. The laid line

*In `process.rs`.*

Plastic fills the room that is really there: down to the plastic below and sideways to its neighbours. A line of cross-section $A$ and height
$h$ has round sides, so its width is

$$w = \frac{A}{h} + \left(1 - \frac{\pi}{4}\right) h$$

Surplus is squeezed to the free side, upwards and back into the nozzle; a shortage leaves a gap. Thin, hot walls lean away from the
nozzle and come back, which makes lumps. The first layer adds bed shape, squeeze and elephant foot.

### 4. Heat and welding

*In `thermal.rs`, `polymer.rs`.*

The heat equation is solved on a grid that fills as the plastic is laid, in cells of 0.6 mm (larger for very big prints):

$$\rho c\,\frac{\partial T}{\partial t} = \nabla\cdot(k\,\nabla T) + q$$

Free faces lose heat to air moved by the fans, and the first layer loses it to the plate. The part fan is a jet around the nozzle that reaches faces
turned away from it less.

Two lines weld while the polymer chains can crawl across the seam (reptation). The strength reached is

$$s \sim \left(\int \frac{dt}{t_\mathrm{rep}(T)}\right)^{1/4}$$

where the reptation time $t_\mathrm{rep}$ follows from the same viscosity curve as the flow. It gives the strength of every layer.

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

Parts of the model were compared with published measurements:

| What | Compared with | Result |
|---|---|---|
| Sag of cooling PLA strands | Pricci, *Polymers* 2025, 17(21), 2858 | 0.79 × the measured sag on average |
| Lift of ABS blocks, 30 to 120 mm | Ramian et al., *Materials* 2021, 14(22), 7070 | 0.98 × on average, each within 25 %; one factor is fitted |
| Weld strength of PLA | Heuer et al., *Manufacturing Rev.* 2021, 8, 32 | same order of magnitude |

Overhangs and bridges were also adjusted to photos of a test part from a Bambu Lab X2D. Other values are estimates, above all the grip of the plate and the
stress that stays in the plastic. [CONSTANTS.md](CONSTANTS.md) lists every
constant and marks the estimated ones, and [CALIBRATION.md](CALIBRATION.md) describes a print to measure them with. Treat the result as a well-founded guess, not as a guarantee.
