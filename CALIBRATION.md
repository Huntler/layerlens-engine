# The calibration print

A print whose results can be measured, to replace estimated numbers of the simulation by true ones. (The CALIBRATE page of
LayerLens is something else: it compares by eye and sets strengths.)

```sh
cargo run --release -p layerlens-gcode --example calibration -- calibration.gcode 215 60   # nozzle and bed, °C
cargo run --release -p layerlens-simulate --example sim_info -- calibration.gcode           # what the simulation expects
```

PLA, 0.4 mm nozzle, layers of 0.2 mm, about 20 cm³, on a plate of at least 180 × 180 mm. **It has never been printed yet.** Start
and end are plain Marlin (`G28`, heat, one line to fill the nozzle). A Bambu printer needs its own start and end: copy both from
a file of your slicer. Look through the file in LayerLens first, and stay with the printer for the first layers.

Let it cool on the plate to below 35 °C before taking it off, and write down the room temperature and the filament.

| # | Where on the plate (x, y in mm) | Measure | Which number it sets |
|---|---|---|---|
| 1 | bridges, x 10–70, y 10–56 | how far the lowest line hangs in the middle, for each gap of 10, 20, 30, 40, 50 mm; which ones lost lines | `air.part_fan_m_s`, `air.side_fan_m_s`; the viscosity of the plastic in `polymer.rs` |
| 2 | overhangs, x 85 on, y 10–66 | for 30, 45, 55, 62, 70°: how far the edge stands up (feel for it during the print, or measure the top edge) and how far the underside hangs | `LIP` and `SPRINGS` in `trouble.rs`, `DROOP` in `surface.rs`, `air.holds_from` |
| 3 | two towers, y 75 | threads between them: how many, how thick; width of the top 5 mm against the bottom 5 mm | `swells` in `nozzle.rs`, `THREAD` in `strings.rs`; `lean.rs` |
| 4 | box, x 10–50, y 95–135 | distance between the ripples behind each corner, for the speeds 40, 80, 140 and 200 mm/s (5 mm of height each): `frequency = speed / distance`. Do it for both directions. Outer size in x and y | `printer.x.frequency_hz`, `printer.y.frequency_hz`; shrinking |
| 5 | bar, x 10–130, y 150 | gap below both ends on a flat table; length with a calliper | `RELAX` and `GRIPS` in `stress.rs`; `expansion_per_k` |
| 6 | post, x 70–78, y 95–115 | how far the free ends of 2, 4, 6, 8 and 10 mm hang down | the same as for 1; no limit in the code any more |

Then change one number at a time, run the simulation on the same file and compare. Good values replace the word "estimated" in the
comment, with the printer and the date; `cargo run -p layerlens-simulate --example constants > CONSTANTS.md` writes the table again.
