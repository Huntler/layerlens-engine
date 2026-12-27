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

The [scene guide](crates/render/scenes/README.md) explains how to make scenes.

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

Not done: `.bgcode`, silk anisotropy, bridge droop, rounded top edges.

## Licence

MIT OR Apache-2.0. Font: SIL OFL 1.1 (see NOTICE).
