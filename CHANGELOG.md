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

### Licence

- From this version on CC BY-NC-SA 4.0: non-commercial use, and changed versions under the same licence. Earlier commits were
  MIT OR Apache-2.0.

### Known limits

- The simulation constants are estimates ([CONSTANTS.md](CONSTANTS.md)); the print that would measure them
  ([CALIBRATION.md](CALIBRATION.md)) has not been measured yet.
- The inspection limits and the optimizer scores are estimates, not checked against real prints.
- `.bgcode`, silk anisotropy, bridge droop and rounded top edges are not done.
- Tested with files from Bambu Studio, PrusaSlicer 2.9.2, OrcaSlicer 2.5.4 and CuraEngine 5.0.0. The Cura application itself and
  SuperSlicer were not tried.
- GPU tests skip without a GPU, so automated runs do not test the renderer.
- A large picture (2048², 512 samples) takes 13 to 30 s on an RTX 3070, and 42 to 73 s on an Apple M3 Pro.
