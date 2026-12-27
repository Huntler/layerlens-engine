# Changelog

## 0.1.0-rc.1

First release candidate, used by [LayerLens](https://github.com/Huntler/LayerLens) v0.1.0-rc.1.

### In it

- `.gcode` and `.gcode.3mf` parser, and toolpaths from a height grid.
- Voxeliser and wgpu path tracer (Vulkan, Metal, DirectX 12) with SVGF denoiser, scenes and translucent
  filaments, with a filament library.
- Simulation of the print move by move: nozzle pressure, heat, stress, sagging and falling plastic.
- Inspection for flaws and the fit of assembled parts.
- Search for better slicer settings and supports, by slicing, simulating and inspecting.
- `SceneView` widget for egui.

### Known limits

- The simulation constants are estimates ([CONSTANTS.md](CONSTANTS.md)); the print that would measure them
  ([CALIBRATION.md](CALIBRATION.md)) has not been measured yet. What is open is in [TODO.md](TODO.md).
- The inspection limits and the optimizer scores are estimates, not checked against real prints.
- `.bgcode`, silk anisotropy, bridge droop and rounded top edges are not done.
- Only Bambu Studio files were tried as real slicer output; other slicers are covered by synthetic tests.
- GPU tests skip without a GPU, so automated runs do not test the renderer.
- Performance targets for large prints are missed (see the status table in [README.md](README.md)).
