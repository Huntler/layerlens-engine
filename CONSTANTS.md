# Constants of the simulation

Written by `cargo run -p layerlens-simulate --example constants > CONSTANTS.md` from the comments in the source; do not edit.
317 constants, 77 of them marked as estimated: no source was found, or the value was set by eye. Numbers of the
materials are in `materials.rs` and `polymer.rs`, those of the printers in `profiles.rs` and `config.rs`.

## `channel.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `RINGS` | `8` | Rings of the profile that leaves the tip, all of the same area. |
| `CELLS` | `28` | Rings of the radial grid. |
| `CROWD` | `1.5` | How much the radial grid crowds towards the wall: the faces are at `1 − (1 − i/N)^CROWD`. |
| `STEPS` | `[36, 20, 16]` | Steps along the melt zone, the cone and the bore. |
| `GLASS` | `12.0 * std::f64::consts::LN_10` | Viscosity of a plastic below its softening temperature, ln(Pa·s): 10¹² Pa·s, a glass (as in [`crate::polymer`]). |

## `collapse.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `STEP` | `0.4` | A line is looked at this often, mm: the strands of an infill below must not slip through. |
| `ACROSS` | `[0.0, -0.11, 0.11, -0.22, 0.22, -0.33, 0.33, -0.44, 0.44]` | Places across a line, in widths, that are looked at for something below. |
| `SPANS` | `1.5` | A gap this long between two firm places stays part of the line, mm: about as wide as the nozzle's face, which presses on both sides of it at once (estimated). |
| `REACHES` | `0.05` | What is this much further down than the strand is thick is still reached, mm: the melt is pushed out. |
| `DROPS` | `1.0` | A strand that ends this much lower than it was meant to be, or this far from there, is no line of the part any more, mm. |
| `LOST` | `3.0` | A strand that ends this much lower than it was meant to be, or this far from there, is no line of the part any more, mm. |
| `SMOOTH` | `0.35` | Length of the beads a fallen strand is drawn with, mm. |
| `CLINGS` | `0.5` | Share of the last piece that stays on the nozzle when a strand tears off, and how much it carries before it is wiped off on the next firm line, mm³ (estimated). |
| `DRIP` | `0.1` | Share of the last piece that stays on the nozzle when a strand tears off, and how much it carries before it is wiped off on the next firm line, mm³ (estimated). |
| `RIDE` | `3000` | The nozzle's way between two lines is followed for at most so many steps, and a wait for so long, s. |
| `WAIT` | `1.0` | The nozzle's way between two lines is followed for at most so many steps, and a wait for so long, s. |
| `ROUND` | `0.2146` | Part of a line's cross-section that its round sides leave out, in heights: `1 − π/4`. |
| `EMPTIES` | `0.6` | A retraction of this much takes the pressure off the nozzle and draws the melt back into it, off what hangs there, mm³ (estimated: about what a direct drive holds under pressure, see [`nozzle`](crate::nozzle)). |

## `cooling.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `FILM` | `6` | Layers of the melt film a line starts with, from the plastic below up. |
| `POINTS` | `12` | Points of the cooling curve, and the first and the last of their times, s. |
| `CURVE_S` | `[1e-3, 20.0]` | Points of the cooling curve, and the first and the last of their times, s. |
| `DEPTH` | `4.0` | The plastic below is followed down to here at least, mm: within [`CURVE_S`] the heat gets about 2 mm far. |
| `LONGEST_S` | `600.0` | A line that has not set by now is taken never to do so, s. |
| `DAMPED` | `6` | Steps after a change at a face that are fully implicit, to damp the jump, and the weight of the new temperature after them: a little over a half, second order in time but for this. |
| `WEIGHT` | `0.55` | Steps after a change at a face that are fully implicit, to damp the jump, and the weight of the new temperature after them: a little over a half, second order in time but for this. |

## `film.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `LAYERS` | `6` | Layers of the film, from the part up to the nozzle. |
| `RIM` | `0.5` | The window reaches so far past the nozzle's face, in bores. No melt gets further in a step, and every cell more costs time. |
| `CONE` | `1.0` | The nozzle outside its flat face goes up by this much per mm (a cone of 90°, typical): what stands higher it melts and pushes away. |
| `RISES` | `0.25` | Melt that comes out from below the face goes on to the side, and its surface rises by this much per mm (fitted to the heights and widths of the full flow solutions in the tests). |
| `MELTS` | `0.1` | What stands higher than this below the nozzle's face, in bores, the hot metal melts and pushes away: heat goes 0.06 mm deep into plastic in the 10 ms the face takes to pass. |
| `BLOCKS` | `0.6` | The nozzle runs into what stands higher than this above its face, mm, and does not get through. |
| `MOUTH` | `0.5` | Above the bore there is no face but melt that moves along: it acts like a face this much further up, in radii of the bore, in the middle (estimated; the pressure there is nearly even in any case). |
| `YIELDS` | `2e7` | More pressure than this the plastic around does not hold, Pa: it yields, and the nozzle and the part give way (yield strength of warm plastics, typical). The melt that then does not fit stays where it is, thicker than the gap. |
| `SLIPS` | `1e6` | More shear stress than this a melt does not carry, Pa: it slips on the wall (from 0.1 to 0.5 MPa on, Hatzikiriakos 2012; higher here because the thinning of the viscosity has part of it already). |
| `ROUNDS` | `100` | Rounds of the pressure solver in a step, and the share of the flow by which it may be wrong. |
| `EXACT` | `2e-3` | Rounds of the pressure solver in a step, and the share of the flow by which it may be wrong. |
| `REACH` | `0.985` | How much of an error in the pressure is left after a plain round, squared: it takes many to reach the edges of the face. Sets by how much the rounds overdo their steps. |
| `HEATS` | `8` | Rounds of the solver for the heat in a step, and the change of a temperature in a round, K, below which it is done. |
| `STILL` | `1.0` | Rounds of the solver for the heat in a step, and the change of a temperature in a round, K, below which it is done. |
| `SLOWEST` | `0.1` | Slowest shear the viscosity is looked up for, 1/s, and the stiffest a skin gets, Pa·s: more changes nothing. |
| `STIFFEST` | `1e8` | Slowest shear the viscosity is looked up for, 1/s, and the stiffest a skin gets, Pa·s: more changes nothing. |
| `RATE` | `100.0` | Shear rate from which the viscosity is found where a path begins, 1/s. |
| `TABLE` | `[0.0, 420.0]` | Coldest and hottest temperature of the table of viscosities, °C. |
| `PAD` | `2` | Rows of empty cells above and below the window, so that every cell has neighbours. |

## `flow.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `JAM_MM` | `5.0` | Tag of the soft filament's jams, and how much filament passes between them, mm (estimated). |
| `TOOTH_MM` | `0.7` | Distance of the teeth of a drive gear, mm (typical). |
| `BUBBLE_MM` | `0.35` | Tag of the steam in wet filament, how much filament passes between two bubbles, mm, and how much they take or add at most (estimated). |
| `BUBBLES` | `0.45` | Tag of the steam in wet filament, how much filament passes between two bubbles, mm, and how much they take or add at most (estimated). |
| `DRIFT_MM` | `400.0` | The diameter drifts over about this much filament, mm (estimated). |
| `FILAMENT` | `2.405` | Cross-section of 1.75 mm filament, mm². |
| `CREEP_K` | `10.0` | In air this close below the softening temperature the filament gets soft before the nozzle, K, and what that costs at most (estimated). |
| `CREEP` | `0.4` | In air this close below the softening temperature the filament gets soft before the nozzle, K, and what that costs at most (estimated). |
| `SHARE` | `[0.3, 1.8]` | What comes out stays within these shares of what was asked for; more would be a blob or a gap of its own. |

## `ground.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `CELL` | `0.25` | Cell of the columns, mm, and of the lists of lines. |
| `LIST` | `1.0` | Cell of the columns, mm, and of the lists of lines. |
| `MARGIN` | `15.0` | Room around the print for what rolls off it, mm. |
| `BEYOND` | `45.0` | The plate goes on so far beyond that, mm; there it is empty but for what is known line by line. |
| `KEEPS` | `3.0` | Lines are kept this far below the layer in progress, mm; from a little less on the columns count. |
| `DEEP` | `2.5` | Lines are kept this far below the layer in progress, mm; from a little less on the columns count. |
| `JOINS` | `0.1` | Plastic in a column with less air between than this is one, mm. |
| `CLIMBS` | `0.6` | A step this high is still climbed, mm; higher it is a wall. |
| `WIDEST` | `0.6` | No line is wider than twice this, mm. |

## `heat.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `CELL` | `2.0` | Cell of the grid that remembers when plastic last landed, mm. |
| `BED_REACH` | `10.0` | The bed's warmth fades over this height, mm (estimated). |
| `STILL` | `25.0` | Heat carried off by still air and by radiation, W/(m²·K) (fitted to measured PLA, arXiv:2305.04307), and what a full part fan adds (from the cooling of a line of PLA seen by an infrared camera, Herder et al., Smart Mater. Struct. 2026, 35, 065039). |
| `FAN` | `135.0` | Heat carried off by still air and by radiation, W/(m²·K) (fitted to measured PLA, arXiv:2305.04307), and what a full part fan adds (from the cooling of a line of PLA seen by an infrared camera, Herder et al., Smart Mater. Struct. 2026, 35, 065039). |
| `NEUTRAL_SPEED` | `120.0` | Speed at which a surface has its neutral gloss, mm/s (estimated). |
| `REACH` | `10.0` | How far in from its edge a layer still shrinks against the one it is fused to, mm (estimated). |
| `BED_C` | `60.0` | Temperatures to take when the file names none, °C. |

## `lanes.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `WIDE` | `8` | Numbers in a lane. |

## `lay.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `TOLERANCE` | `0.005` | A cut bead may miss the nozzle's real path by this much, mm. |
| `WIDTH_TOLERANCE` | `0.012` | A cut bead may be this much too wide or too narrow, mm. |
| `PER_PERIOD` | `16.0` | The ringing is looked at this often per period. |
| `FLOW_STEP` | `0.25` | Where the flow changes, it is looked at this often, mm. |
| `MIN_LEN` | `1e-5` | Segments shorter than this have no bead, as in [`layerlens_beads::nominal`]. |
| `ROUND` | `0.2146` | Part of a bead's cross-section that its round sides leave out, in heights: `1 − π/4`. |
| `SCAR_START` | `0.22` | Extra plastic where a loop starts and missing plastic where it ends, and how far that reaches in mm (estimated). |
| `SCAR_END` | `0.12` | Extra plastic where a loop starts and missing plastic where it ends, and how far that reaches in mm (estimated). |
| `SCAR_MM` | `0.35` | Extra plastic where a loop starts and missing plastic where it ends, and how far that reaches in mm (estimated). |

## `layer_lines.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `MAX_ERROR` | `0.3` | How far the nozzle's height may be off at most, as a share of the layer's height. |
| `MIN_HEIGHT` | `0.3` | The share of a layer's height its beads may lose at most; the width takes up the rest, so the volume stays. |

## `lean.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `CELL` | `1.0` | Cell and height of a slab, mm; larger for a print that would need more than so many. |
| `MOST` | `24_000_000` | Cell and height of a slab, mm; larger for a print that would need more than so many. |
| `EMPTY` | `0.08` | A cell with less plastic than this is air. |
| `NONE` | `u32::MAX` | Nothing: no island. |

## `materials.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `STEPS` | `6.0` | The step in the heat capacity at the glass transition is spread over this range to both sides, K (typical of DSC curves). |
| `ROOM_C` | `25.0` | Room temperature, at which filament is measured and fed, °C. |

## `melt.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `WIRE` | `[45.0, 255.0]` | Heat a 0.4 mm wire loses to still air, and on top of it to the part fan at full speed, W/(m²·K) (Churchill-Bernstein for a cylinder in air of about 3 m/s). |
| `USUAL` | `9.802e-5` | How much a PLA line flows before it sets, at 215 °C with the fan in 25 °C air, 1/Pa: the neutral case. |

## `nozzle.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `BORE` | `1.5` | Length of the straight bore, in nozzle diameters (typical: 0.6 mm at 0.4 mm). |
| `CHANNEL` | `2.0` | Diameter of the melt channel, mm, and the length of the cone down to the bore (typical). |
| `CONE` | `1.4` | Diameter of the melt channel, mm, and the length of the cone down to the bore (typical). |
| `SLICES` | `4` | Slices of the cone. |
| `VOLUME` | `80.0` | Volume of melt in the hot end when the file does not say, mm³ (typical). |
| `SQUEEZED` | `1.0e-9` | How much of a melt's volume a pressure takes away, 1/Pa (typical of plastics at printing temperature). |
| `DIRECT` | `35.0` | Filament between the gear and the melt of a direct drive, mm (typical). |
| `TUBE` | `6.0e-10` | A Bowden tube takes in this much per mm of its length and pressure, mm³/(mm·Pa): it widens, and the filament snakes in it (estimated, so that half a metre lags by a few tenths of a second as published for such drives). |
| `RATED` | `0.15` | The part of the melt's temperature still missing in the middle when it leaves, at the rated flow (estimated; the rating is where prints begin to suffer). |
| `GRAETZ` | `0.819` | First term of Graetz's series for a round channel: what a melt that slips in as a plug is still short of. |
| `MELTS` | `15.0` | What a hot end melts when the file does not say, mm³/s (typical). |
| `GRIP` | `60.0` | Pushing force at which the drive gear loses its grip or the motor its step, N (typical). |
| `LIGHT` | `0.4` | It slips from this share of that force on, and at all of it loses that much (estimated). |
| `SLIP` | `0.03` | It slips from this share of that force on, and at all of it loses that much (estimated). |
| `GRINDS` | `0.6` | Of what the gear cannot push at most this share is missing: below that it grinds and catches again (estimated). |
| `FACE` | `1.25` | Radius of the flat face around the bore, in nozzle diameters (typical). |
| `SLOW` | `0.2` | The slow part of the line that pressure advance is tuned with, as a share of the usual flow (typical). |

## `plan.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `ACCEL` | `5_000.0` | Acceleration when neither the file nor the config names one, mm/s². |
| `JERK` | `9.0` | XY jerk limit when the file names no corner limit, mm/s. |
| `FEED` | `50.0` | Speed of a move that comes without one, mm/s. |
| `MIN_LEN` | `1e-5` | Shorter moves do not travel (mm). |

## `polymer.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `WLF` | `51.6` | The temperature part of the viscosity's WLF curve, K (universal value). |
| `GLASS` | `12.0` | Below this viscosity's power of ten nothing is a melt any more, Pa·s: a glass. |
| `SOFTENS` | `20.0` | The glass gets soft over this range above its setting temperature, K (typical for amorphous plastics). |
| `HEALS` | `3.8` | A seam takes so many times as long to heal as the viscosity alone says: 23 against 6 ms for a printed PLA at 190 °C (Lacambra-Andreu et al., Rheol. Acta 2022). |
| `PLOUGHED` | `500.0` | How fast plastic is sheared that the nozzle ploughs through, 1/s (0.1 mm at 50 mm/s, estimated). |
| `ASA` | `Polymer { d1_pa_s: 3.5e12, ..ABS }` | ASA: as [`ABS`], a little stiffer when hot (estimated). |

## `process/fluid.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `TESTS` | `8.0` | A test line that long says what pressure a printer is tuned for, in bores. |
| `WIDEST` | `2.5` | So many times as wide as planned a line gets at most. At a sharp turn all that was pushed out of it is nearest to one point: it goes on along the line instead. |
| `EVENLY` | `1.0` | Over this length what a cross-section has too much is taken off the next ones, mm. |
| `LEAST` | `0.05` | At least this share of a line stays when the nozzle ploughs through it: the trace is still there. |
| `BATCH` | `24_000` | Pieces of lines that are planned before their melt is followed, without the longest path: that one alone would keep few cores busy. And the most with it, which take about a gigabyte. |
| `MOST` | `400_000` | Pieces of lines that are planned before their melt is followed, without the longest path: that one alone would keep few cores busy. And the most with it, which take about a gigabyte. |
| `FALLS` | `4.0` | Where a path hangs, something may fall within this distance, mm. |
| `APART` | `1.0` | These places are kept so far apart, mm. A path that hangs this near to its end leaves a strand on the nozzle. |
| `LEARNS` | `0.5` | How much of what the melt did in a batch counts for what to expect of the next, against all before. |

## `process/land.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `SIDE` | `64` | Cells along a side of a tile. |

## `process/stretch.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `SHORT` | `Cut { long: 4.0, early: 1.5, wrong: 0.03 }` | Length of a stretch, mm, and how much earlier it begins. |
| `LONG` | `Cut { long: 8.0, early: 5.0, wrong: 0.06 }` | The same in long lines, and from which length on a line is one, mm. In fields of them the lines swing: one with too much leaves too little room for the next. A wrong start only fades over a few millimetres there, and laying all again does not mend it. |
| `FIELD` | `20.0` | The same in long lines, and from which length on a line is one, mm. In fields of them the lines swing: one with too much leaves too little room for the next. A wrong start only fades over a few millimetres there, and laying all again does not mend it. |
| `WALL` | `30.0` | The same for walls. Few of them lie side by side, so they hardly swing, and long stretches smooth the lumps at their ends. |
| `NEAR` | `1.2` | Plastic further away than this, mm, does not matter to a line: beyond the nozzle's face and half a line. |
| `FLOOR` | `0.3` | Melt that sticks out over an edge by this much of a layer makes a floor for the next one. |
| `STRIDE` | `1.3` | A step of the nozzle is at most a cell long, and in the lines of large fields so many: two steps for a piece in place of three. Anywhere else it would show: seams get flat and thin walls lumpy. |
| `EVENS` | `6.0` | The pressure below the nozzle acts back on the melt in it evened out over this many cells: the grid makes it flicker. |
| `ASIDE` | `0.3` | The push of the melt and of the wall moves the nozzle aside by no more than this, mm. |
| `TIMES` | `6` | A batch is laid at most so often, and no more once a time leaves more than this share of what was wrong. |
| `HELPS` | `0.75` | A batch is laid at most so often, and no more once a time leaves more than this share of what was wrong. |
| `LASTS` | `0.3` | Less than this share of a change at the start of a stretch is not reckoned with where it takes over: the start would jump. |
| `CORES` | `24` | So many stretches of a batch are laid at the same time, if there are that many. Not what the computer has, or the result would depend on it. |
| `FILLS` | `8` | In so many steps the room below a nozzle that is set down in the middle of a path is filled. |
| `MOST` | `0.5` | Of what a stretch lays at most this share is taken away or added to balance the books. |

## `process/trail.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `PIECE` | `0.1` | Length of the pieces of the path in which the plastic is counted, mm, and over how much of it a cross-section is taken, mm. |
| `OVER` | `0.2` | Length of the pieces of the path in which the plastic is counted, mm, and over how much of it a cross-section is taken, mm. |
| `LATELY` | `200` | The last so many steps of the nozzle are looked at for the nearest one. |

## `process.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `STEP` | `0.25` | The print is followed in steps of this length, mm. |
| `PER_PERIOD` | `16.0` | Looks per period of the ringing. |
| `MIN_LEN` | `1e-5` | Shorter segments have no bead, as in [`nominal`]. |
| `ROUND` | `0.2146` | Part of a line's cross-section that its round sides leave out, in heights: `1 − π/4`. |
| `DROOLS` | `0.08` | What the ooze of a travel may take from the start of the next line, as a share of what a flow stores (estimated). |
| `SCARRED` | `2.5` | How much more plastic than in [`crate::lay`] a scar stronger than true takes (set so that seams of 3 stand out 0.1 to 0.2 mm). |
| `SQUEEZED` | `[0.5, 0.25, 0.25]` | Of what does not fit, this share goes to the free side, up, and back into the nozzle (estimated). |
| `POOL` | `0.8` | The melt at the tip evens out over this many line widths (estimated). |
| `CELL` | `0.2` | Cell of the map of what lies where, mm. |
| `WARM` | `1.0` | Cell of the map of when a spot was covered, mm. |
| `GLOWS` | `0.13` | Power the hot end gives to the part below it by radiating and through the thin air between, W (estimated from a square centimetre of block at 215 °C). |
| `REACH` | `10.0` | How far in from its edge a line still shrinks against what it is fused to, mm (estimated). |
| `NEUTRAL_SPEED` | `120.0` | Speed at which a surface has its neutral gloss, mm/s (estimated). |
| `TOLERANCE` | `[0.005, 0.012, 0.004]` | Errors a cut may leave: sideways, in width, in height, mm. |
| `BULGES` | `0.6` | Most a line grows past its end, in line widths, and how far back it takes the plastic for that from (estimated). |
| `DRAWS` | `1.5` | Most a line grows past its end, in line widths, and how far back it takes the plastic for that from (estimated). |
| `JUST` | `0.1` | Plastic laid less than this long ago is the line itself, which has just turned, s: a loop that meets its start took longer. |
| `DRAWN` | `2.0` | How far to the side hot plastic still draws a line, mm: about the wall loops of a usual print (estimated). |
| `STIFF` | `3.0` | A line is too stiff to kink: a pull from the side builds up and fades over this length, mm (estimated). |
| `FEELS` | `1.0` | The wall is looked at anew after this way, mm. |
| `AWAY` | `0.1` | How far a wall may be pushed aside before the nozzle slides over it, mm (estimated: a quarter of a line). |
| `HITS` | `0.5` | Plastic that stands this much of a layer's height above the tip is hit by it. |
| `TOUCHES` | `0.03` | A line touches what is less than this below it, mm (typical height of the bumps on a line). |
| `LANDS` | `0.3` | Share of its width by which a line touches that came down through the air instead of being pressed on (estimated). |
| `ALIKE_K` | `8.0` | Plastics whose set temperatures are closer than this are taken as the same kind, K: others hardly mix, and do not weld. |
| `WEAK` | `0.7` | Layers that miss this much of the strength of solid plastic are weak (estimated). |
| `CLOCK` | `32` | Lines between two looks at the clock. |
| `NONE` | `u32::MAX` | No bead. |

## `ringing.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `CHUNK` | `1 << 14` | Moves solved together. Fixed, so the result does not depend on the number of threads. |
| `FORGOTTEN` | `1e-5` | Ringing from before a chunk is followed back until this much of it is left. |
| `FILAMENT` | `2.405` | Cross-section of 1.75 mm filament, mm². |

## `run.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `STRONG` | `0.015` | Strength of a plastic as a share of its stiffness (typical: 50 MPa for the 3.5 GPa of PLA). |

## `strand.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `RINGS` | `3` | Rings of a cross-section, all of the same area. |
| `GRAVITY` | `9810.0` | Gravity, mm/s². |
| `DT` | `0.004` | Time step, s, and how long one may get once nothing moves by more than `SMALL` mm in it. |
| `LONG` | `0.032` | Time step, s, and how long one may get once nothing moves by more than `SMALL` mm in it. |
| `SMALL` | `0.05` | Time step, s, and how long one may get once nothing moves by more than `SMALL` mm in it. |
| `ROUNDS` | `30` | Most rounds of Newton's method in a step, which ends once nothing moves by more than `CLOSE` mm. |
| `HALVES` | `12` | A round that goes too far is shortened up to so many times. |
| `CLOSE` | `5e-4` | See `ROUNDS`, mm. |
| `IDLE` | `0.1` | It also ends once a round gains less than this per point, nJ: a falling point gains 0.04 in a step. |
| `LAYER` | `3.5` | Thickness of the layer of slow air on the plate, mm: `5·√(ν·x/U)` for air of 3 m/s that has gone along 100 mm of it. |
| `TURNS` | `0.5` | A piece that flies turns by no more than this in a step. |
| `FAR` | `1.5` | A round moves no point further than this, mm. |
| `TENSION` | `35.0` | Surface tension of a polymer melt, µN/mm (typical: 0.035 N/m). |
| `EMITS` | `0.92` | Share of the heat a black body would radiate (typical of plastics), and its constant, W/(m²·K⁴). |
| `STEFAN` | `5.67e-8` | Share of the heat a black body would radiate (typical of plastics), and its constant, W/(m²·K⁴). |
| `AIR_CONDUCTS` | `[0.026, 7.0e-5]` | Air at 25 °C and how it changes per kelvin: conduction, W/(m·K), and kinematic viscosity, m²/s; its density, kg/m³, and Prandtl number (table values). |
| `AIR_THICK` | `[1.56e-5, 1.0e-7]` | Air at 25 °C and how it changes per kelvin: conduction, W/(m·K), and kinematic viscosity, m²/s; its density, kg/m³, and Prandtl number (table values). |
| `AIR_DENSITY` | `1.18` | Air at 25 °C and how it changes per kelvin: conduction, W/(m·K), and kinematic viscosity, m²/s; its density, kg/m³, and Prandtl number (table values). |
| `PRANDTL` | `0.71` | Air at 25 °C and how it changes per kelvin: conduction, W/(m·K), and kinematic viscosity, m²/s; its density, kg/m³, and Prandtl number (table values). |
| `PART_WAY` | `[0.0, 0.6, -0.8]` | The way the part fan blows at the nozzle: from the front and down; and the one at the side: along x (typical). |
| `SIDE_WAY` | `[1.0, 0.0, 0.0]` | The way the part fan blows at the nozzle: from the front and down; and the one at the side: along x (typical). |
| `JET` | `[18.0, 15.0]` | The jet fades over so many mm to the side and down, and how unsteady the air is (estimated). |
| `GUSTS` | `0.3` | The jet fades over so many mm to the side and down, and how unsteady the air is (estimated). |
| `SPINS` | `1.0` | A fan needs this long to change its speed, s (typical). |
| `TOUCHES` | `300.0` | Heat that goes into plastic it lies on, W/(m²·K), through a quarter of its rim (typical of a loose contact). |
| `SWELLS` | `3.0` | Linear growth per kelvin of a melt against that of its glass (typical). |
| `LOCKS` | `6.0` | Fully grown crystals stop the flow: by so many powers of ten (estimated). |
| `STRONG` | `0.015` | Strength of a set plastic as a share of its stiffness (typical), and the stress at which a melt tears, against its plateau modulus (Vinogradov and Malkin: about 1 MPa for melts with a plateau of 0.3 to 0.4 MPa). |
| `TEARS` | `3.0` | Strength of a set plastic as a share of its stiffness (typical), and the stress at which a melt tears, against its plateau modulus (Vinogradov and Malkin: about 1 MPa for melts with a plateau of 0.3 to 0.4 MPa). |
| `LEATHER` | `1.2` | Above the set temperature, what is so many times as stiff as rubber yields and does not tear (estimated). |
| `EASES` | `0.3` | What is pulled off a nozzle that does not feed gives way from this share of it on: more comes out (estimated). |
| `THINNEST` | `0.05` | A strand drawn thinner than this is gone, mm. |
| `FROZEN` | `20.0` | A strand that forgets its shape slower than this, s, and is slower than this, mm/s, has set. |
| `RESTS` | `15.0` | A strand that forgets its shape slower than this, s, and is slower than this, mm/s, has set. |
| `WETS` | `0.03` | Rough faces touch from this distance on, mm (typical height of the bumps). |
| `RUBS` | `0.3` | Friction of plastic that lies loose (typical). |
| `CLINGS` | `4.0` | What lies is held by so many times its weight: a little of it always clings or is caught. Once it came free it does not lie again for so long, s (estimated). |
| `AGAIN` | `0.1` | What lies is held by so many times its weight: a little of it always clings or is caught. Once it came free it does not lie again for so long, s (estimated). |
| `LIES` | `0.05` | Cold plastic that has lain so long stays, s. |
| `FLAT` | `0.5` | The nozzle as a body: radius of its flat end, mm, and how high its cone counts, mm (typical). |
| `CONE` | `6.0` | The nozzle as a body: radius of its flat end, mm, and how high its cone counts, mm (typical). |
| `CURLS` | `0.8` | Plastic that curls up beside the nozzle is swept down again above this, mm (estimated). |
| `FAST` | `1500.0` | Nothing moves faster than this, mm/s: about a fall from 100 mm, or a fast travel. |
| `LEAPS` | `2.0` | A step that moves a point so many times further is wrong. |
| `TANGLED` | `160` | So many points behind the nozzle a strand that lies is tangled and no longer pulled along (estimated). |
| `STIFF` | `6.0` | Cold pieces are joined up to so many times the usual length, where the cosine of the bend is above this, but not among the last so many points. |
| `STRAIGHT` | `0.995` | Cold pieces are joined up to so many times the usual length, where the cosine of the bend is above this, but not among the last so many points. |
| `FRESH` | `12` | Cold pieces are joined up to so many times the usual length, where the cosine of the bend is above this, but not among the last so many points. |
| `CURL` | `40` | Longest curl in points that the tangle holds. |
| `STANDS` | `5.0` | A cold strand counts as firm this far from where it is held, mm: further out the pull of the melt, about 10 mN, bends a 0.4 mm strand of PLA by more than 0.1 mm (`F·L³/(3·E·I)`). |
| `STILL` | `[1.0, 0.1]` | A strand that is this slow, mm/s, for so long, s, has come to rest. |
| `SWAYS` | `[0.3, 0.25]` | A cold one that is within so many mm of where it was so many seconds ago only sways. |
| `LONGEST` | `12.0` | Longest time a strand is followed after the nozzle has left it, s. |
| `OFTEN` | `8` | Steps between two looks from outside, at the air, and at what is near. |
| `FEELS` | `4` | Steps between two looks from outside, at the air, and at what is near. |
| `NEAR` | `0.25` | What is near is looked up this far around a point, mm, and again once it moved by half of it. |
| `NEXT` | `4` | So many pieces to both sides are too close by to run into. |
| `WIDE` | `1.3` | No two pieces touch further apart than this, mm. |
| `PUSHES` | `0.02` | What overlaps is pushed apart by at most this in a step, mm: it must not jump. |
| `PRESSES` | `1e4` | How stiff what it leans on is, µN/mm: a strand of 1 mm presses itself in by less than a thousandth of a millimetre. |
| `CREEPS` | `1e-3` | Slower than this, mm per step, it does not slide but creeps. |

## `stress.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `CELL` | `2.0` | Smallest cell, mm; it grows until the print has no more than so many. |
| `MOST` | `110_000` | Smallest cell, mm; it grows until the print has no more than so many. |
| `EMPTY` | `0.06` | A cell with less plastic than this is air. |
| `POISSON` | `0.36` | How much a plastic gets wider when it is pressed flat (typical). |
| `RELAX` | `0.35` | Share of the stress that is left once the plastic has crept (estimated: it sets slowly, close to where it is soft). |
| `SHEET` | `40.0` | Stiffness of the plate's sheet, MPa per mm (estimated), and the pull at which plastic comes off it at an adhesion of 1, MPa (estimated, so that a 10 cm plate of PLA stays down on a warm bed and lifts on a cold one). |
| `GRIPS` | `1.2` | Stiffness of the plate's sheet, MPa per mm (estimated), and the pull at which plastic comes off it at an adhesion of 1, MPa (estimated, so that a 10 cm plate of PLA stays down on a warm bed and lifts on a cold one). |
| `COOLS` | `25.0` | A plate this far below the softening temperature holds a third as well, K (after Spoerk et al. 2018: adhesion rises steeply towards the glass transition). |
| `ROUNDS` | `6` | Rounds in which the plate may let go after each slab. |
| `EXACT` | `2e-3` | The solver stops at this share of the load, or after so many steps. |
| `STEPS` | `260` | The solver stops at this share of the load, or after so many steps. |
| `SHARE` | `512` | Nodes that a thread takes at least. |
| `LETS` | `0.05` | A foot that has lost this share of its contact is worth a word. |
| `LONGEST` | `5.0` | Beads longer than this are cut where the print bends, if a straight one would be off by more than the tolerance, mm. |
| `TOLERANCE` | `0.004` | Beads longer than this are cut where the print bends, if a straight one would be off by more than the tolerance, mm. |
| `FAR` | `6.0` | Beyond this the picture would show a print that has failed already, mm. |

## `strings.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `OOZE` | `0.03` | Filament that runs out of an open, idle nozzle, mm/s, where the pressure in it is not known (estimated). |
| `BLOWN` | `0.6` | The fan blows a thread aside by this many times what it hangs through (estimated). |
| `RETRACT` | `0.3` | A retraction of this much leaves a third of the ooze, mm (estimated for direct drive). |
| `WIPE` | `0.5` | Share of the ooze a wipe leaves (estimated). |
| `TIP` | `0.003` | Melt that clings to the tip and is drawn out when it leaves a wall, mm³ on average, and the share of it that stays however far the filament is pulled back (estimated). |
| `CLINGS` | `0.1` | Melt that clings to the tip and is drawn out when it leaves a wall, mm³ on average, and the share of it that stays however far the filament is pulled back (estimated). |
| `THREAD` | `[0.025, 0.15]` | Threads thinner than this tear at once, thicker ones sink onto the part, mm. |
| `GAP` | `1.0` | A gap must be this wide for a thread, mm. |
| `BREAKS` | `25.0` | Threads of this length break every other time, mm (estimated). |
| `PIECES` | `6` | Pieces of a thread: it hangs through. |
| `WET` | `3.0` | How much more soaked filament strings (estimated). |
| `STEAMS` | `0.6` | Steam in soaked filament pushes the melt out although the filament is pulled back: the least share of the ooze that is left (estimated). |

## `surface.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `CELL` | `0.2` | Cell of the pictures of a layer, mm. |
| `TOLERANCE` | `0.006` | Height errors below this are not worth a cut, mm. |
| `FIRM` | `0.8` | A bead with this much of its width on the layer below stands firm. |
| `DROOP` | `0.12` | Droop of the edge of a line that has nothing below, in layer heights (compared with photos of the 3D printer test from a Bambu Lab X2D, PLA, December 2026). |
| `LOOSE` | `8.0` | How much further a line droops where it comes loose, and how long such stretches are, mm (estimated). |
| `LOOSE_MM` | `6.0` | How much further a line droops where it comes loose, and how long such stretches are, mm (estimated). |
| `HELD_MM` | `2.0` | The end of a line that a free strand hangs on is held by it over this length, mm (estimated). |
| `KEEPS` | `0.6` | Share of the sag that the next layer takes over: it lies on cold plastic (estimated). |
| `DEEPEST` | `3.0` | Deeper than this nothing sags that is still held, mm. |
| `BALANCE` | `6` | Cells of the volume balance, in picture cells. |
| `RISE` | `0.5` | How much of an imbalance shows as height; the rest is pressed into the layer below (estimated). |
| `UNEVEN` | `0.02` | How uneven the single lines of a top are, in layer heights (estimated). |

## `thermal.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `MOST` | `6_000_000` | Large prints get larger cells than the config asks for, so that there are never more than so many. |
| `LONGEST` | `2.5` | Longest step, s, and the share of the stable one that is taken. |
| `SAFE` | `0.85` | Longest step, s, and the share of the stable one that is taken. |
| `EMPTY` | `0.05` | A cell with less plastic than this is air. |
| `QUIET` | `5e-4` | A slab rests once nothing in it changes faster than this, K/s. |
| `JET` | `18.0` | How far the part fan's air reaches along the part and down its sides, mm (estimated). |
| `DOWN` | `12.0` | How far the part fan's air reaches along the part and down its sides, mm (estimated). |
| `BEHIND` | `0.35` | What a face that looks away from the jet still gets of it (estimated). |
| `SIDE` | `[25.0, 12.0, 5.0]` | What the big fan at the side adds on faces that look at it, on top, and on the others (estimated from its size). |
| `CHAMBER` | `3.0` | What the chamber's fan adds everywhere (estimated). |
| `PLATE` | `800.0` | Heat the plate gives to the plastic on it, W/(m²·K) (typical of a pressed contact). |
| `SPINS` | `1.0` | A fan needs this long to change its speed, s (typical). |
| `BED_LAG` | `60.0` | A plate follows its setting this slowly, s, and the air in a closed printer this slowly (typical). |
| `AIR_LAG` | `1800.0` | A plate follows its setting this slowly, s, and the air in a closed printer this slowly (typical). |
| `BENDS` | `10.0` | How far down a wall bends under the nozzle, and how far to the side it is looked at, mm: below and beyond it hardly matters. |
| `QUICK` | `0.01` | The nozzle pushes on one spot for about so long, s (a face of 1 mm at 100 mm/s). |
| `POISSON` | `0.35` | Contraction across a pull (typical of plastics). |
| `BAND` | `24` | Rows that one thread works on at a time. |
| `HOLDS` | `0.28` | How much of the plate's warmth above the room the air in a closed printer takes on, and by how much its fan cuts that (estimated: a plate of 100 °C makes 45 to 50 °C). |
| `VENTS` | `2.0` | How much of the plate's warmth above the room the air in a closed printer takes on, and by how much its fan cuts that (estimated: a plate of 100 °C makes 45 to 50 °C). |

## `trouble.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `PLOUGHS` | `30.0` | Strength of the plastic the nozzle ploughs through, MPa (typical). |
| `THREAD` | `60.0` | Strength of a free filament, MPa (typical of PLA): it tears or bends out of the way of the nozzle before it takes more. |
| `SKIPS` | `45.0` | Side force at which a belt drive loses steps, N, and by how much it then is off, mm: four full steps (typical). |
| `STEP` | `0.8` | Side force at which a belt drive loses steps, N, and by how much it then is off, mm: four full steps (typical). |
| `AWAY` | `0.3` | How far a tower may be pushed aside before the nozzle slides over it, mm. |
| `SHORT` | `2.0` | Pull on the plate it takes to knock something over, in what the plate holds: a push is short, and peeling needs a while (estimated). |
| `LIP` | `10.0` | The lip of an overhang bends over this many times its first thickness (estimated: from one line in to a few millimetres). |
| `SPRINGS` | `[0.75, 0.4]` | Share of a bend that springs back once the nozzle has passed: at the edge, and further in (estimated). |
| `FLAT` | `0.02` | Differences in height that any print has, mm. |
| `HIGHEST` | `1.5` | Most an edge can stand up, mm. |
| `NEAR` | `5.0` | Hits this close to each other are one, mm. |

## `warping.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `CELL` | `2.0` | Cell of the footprint, mm. |
| `RELAX` | `0.1` | What is left of the stress once the plastic has crept (estimated). |
| `HOLD` | `1.0` | Free lift the bed holds down at an adhesion of 1, mm, and what a brim adds as a factor (estimated, so that a 10 cm plate of PLA on a warm bed just stays down). |
| `BRIM` | `2.0` | Free lift the bed holds down at an adhesion of 1, mm, and what a brim adds as a factor (estimated, so that a 10 cm plate of PLA on a warm bed just stays down). |
| `MOST` | `3.0` | Beyond this a print has come off the bed, which is not simulated, mm. |
| `LONGEST` | `5.0` | Beads longer than this are cut where the print bends, if a straight one would be off by more than the tolerance. |
| `TOLERANCE` | `0.005` | Beads longer than this are cut where the print bends, if a straight one would be off by more than the tolerance. |

## `watch.rs`

| Name | Value | What it is, unit, source |
|---|---|---|
| `LOOK` | `Duration::from_millis(45)` | Time between two looks at a layer in progress. |
| `REPORT` | `Duration::from_millis(200)` | Time between two reports of the progress. |
