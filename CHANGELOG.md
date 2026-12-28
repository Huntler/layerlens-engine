# Changelog

## Unreleased

- The fluid is solved with 4 cells across the bore, not 8, in a window that ends closer to the nozzle: three to six times faster. Widths differ
  from the finer grid by hardly more than those of finer grids do among each other, and seams, lumps and overfilled fields come out the same.
  `fluid.cells` = 8 brings the finer grid back.
- Stress is only solved where there is plastic, and heat eight cells at a time: large and tall prints no longer wait for them. The
  height of the part is found on all cores after plastic has fallen. None of the three changes a result.
- The fluid model uses all cores and does less work per step: it takes about a tenth of the time on 16 threads. Pieces of the path are followed at
  the same time; the result is the same with any number of threads.
- Large solid layers no longer keep one core busy and the others waiting: lines at 45° counted as lying beside themselves. The progress goes
  on, and cancelling works, while a long path is laid.
- Solid layers take about half the work: a piece of a path begins with as much more melt in the nozzle as the pieces beside it had, so what is
  laid together rarely has to be laid again. Lines of infill from 20 mm on are cut into longer pieces, which is closer to the exact result.
- Paths are only cut into pieces as far as that keeps the cores busy. Uncut is exact and less work: 5 to 20 % faster, most where the cores had
  enough to do.
- Paths that hang are laid together with others that stay 4 mm away from them, no longer each by itself. Saves a few percent.
- `walls.melt_shrink` is optional now. Without a number, how much the lines of a wall draw on each other follows from the plastic and how
  each line cools.
- Fixed: the viscosity was up to 16 % off, and lines dragged differently in −x and −y than in +x and +y.

## 0.1.0-rc.3

The simulation is a model of the fluid now, not of lines. Correct first: it is slow, and making it faster is the next step.

### New

- `Method::Fluid`, the new default: the flow and heat of the melt in the hot end, a film of melt below the nozzle over the real surface of
  the part, and the cooling of each line through its height. Widths, heights, ridges, gaps and lumps follow from the flow.
- The filament in the G-code (`E`) decides how much plastic comes out, no longer the line width in the comments. A flow ratio shows.
- `Method::Process` keeps the older model of lines, which is many times faster. The optimizer always uses it.
- Viscosity of PLA, PETG, ABS, PC and nylon, and their heat capacity over the temperature, from measurements.
- Heat loss to air and the time a seam takes to heal follow measurements; welds come out different from before.
- The inspection judges closed surfaces as a whole: lines that melt into each other share their plastic, so one may have what the other
  lacks.
- Settings: `fluid.face`, `fluid.melt_zone_mm`, `fluid.cells`, `printer.z_stiffness_n_mm`, `printer.feeds`.

### Known limits

- Slow: a cube of 25 mm takes about 4 minutes, a Benchy up to 9, and a large print will take hours. It runs on one core.
- The force on the nozzle is only right within a factor of 4, and the pressure of ABS a third too low.
- The melt does not swell behind the bore, and the flow model has not been compared with a printed and measured line.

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
