# LayerLens Engine

Simulates multi-material 3D prints and renders them photo-realistically. The engine voxelises the deposited plastic and
path-traces it on the GPU (wgpu: Metal, Vulkan, DX12) with layer lines, top-surface toolpaths, seams, colour layering and
filament translucency. It has no windows, dialogs or file formats of its own: applications embed it, for example
[LayerLens](../LayerLens), the G-code viewer.

```
G-code ──▶ layerlens-gcode ──▶ Toolpaths ──▶ layerlens-voxel ──▶ Volume ──▶ layerlens-render ──▶ image / widget
```

`Toolpaths` is the only input. `layerlens-heightgrid` makes it from a grid of column heights without
G-code; other programs can build it directly (see `layerlens-toolpath`).

See [SPEC.md](SPEC.md) for the design, [DECISIONS.md](DECISIONS.md) for the choices and deviations, and the
[scene guide](crates/render/scenes/README.md) for making scenes. SPEC and DECISIONS also cover the LayerLens app.

## Build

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

## Status against §16 (measured on an Apple M3 Pro, idle GPU)

| # | Result |
|---|---|
| A1 | Bambu cube/Benchy/fox: layer counts exact, deposited volume within 0.6–1.1% of the header. **Not covered:** Orca, PrusaSlicer and Cura fixtures, arcs-off and `M600` from real slicers (only synthetic/unit tests). |
| A2 | Standard: cube +2.2%, synthetic within 5%; Benchy −7.6% (overlapping perimeters merge in the union of footprints), fox +6.9% with comment widths (−1.7% with E-derived widths, `Options::width_from_e`). |
| A3 | Passes against the §7.2 fold rendered through the §7.1 shading (worst ΔE 1.43); against the bare fold, the dark blue plateau is ΔE 3.1 because of the dielectric sheen. |
| A4 | Ø20 cylinder at Draft renders without a staircase (visual check only; the silhouette deviation isn't measured). |
| A5 | Benchy shows layer lines, top lines and seams (visual check only; no side-by-side with a photo). |
| A6 | Fox at Hero with 128 MB bindings drops to a coarser preset with a message (test). |
| A7 | Identical images for identical input (test). No snapshot tests against stored images. |
| A8 | Denoised 1 spp is closer to a 1024-spp reference than raw; bias at 256 spp below ΔE 0.5, measured on 4 × 4 averages (test). |
| A9 | Parse 46 MB fox 0.21 s · voxelise 25 M voxels 0.54 s · first quick frame 105 ms · quick preview 1080p: Benchy 322 fps, fox 131 fps · 64 spp + denoise 1080p: Benchy 1.7 s, **fox 3.6 s (target 3 s)** · 2048² × 512 spp: **Benchy 42 s, fox 73 s (target 30 s)** · fox volume 168 MB. Not run as CI benchmarks; no RTX 3060 measurement. |
| A10 | Examples build and run headless; `#![deny(missing_docs)]` on library crates; a garbage-input test instead of the 1 h `cargo fuzz` run. |

Not done: `.bgcode`, silk anisotropy, bridge droop, rounded top edges.

## Licence

MIT OR Apache-2.0. Font: SIL OFL 1.1 (see NOTICE).
