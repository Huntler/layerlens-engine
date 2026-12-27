# Sliced fixtures (SPEC §16 A1)

Real slicer output, kept exactly as written; used by `../slicers.rs`. 0.4 mm nozzle, 1.75 mm PLA, 0.2 mm layers.

| File | Model | Special |
|---|---|---|
| `*_cube` | 20 mm cube | |
| `*_holed_noarcs`, `*_holed_arcs`, `cura_holed` | 20 × 20 × 3 mm, round hole r 6 | arc fitting off / on |
| `*_slab_m600` | 20 × 20 × 3 mm | colour change (`M600`) at Z 1.6 |
| `*_two_notower`, `cura_two` | two halves, one filament each | tool changes, no wipe tower |
| `prusa_two`, `orca_two` | the same | one nozzle, loading moves on a wipe tower |

The slicers ran headless in throwaway containers. The models and projects are made by `inputs.py` (`stl DIR`).

## PrusaSlicer 2.9.2 (Debian trixie, `prusa-slicer` 2.9.2+dfsg-1)

    C="--gcode-flavor marlin2 --bed-shape 0x0,220x0,220x220,0x220 --layer-height 0.2 --first-layer-height 0.2
       --temperature 215 --first-layer-temperature 215 --bed-temperature 60 --first-layer-bed-temperature 60
       --filament-type PLA"
    ONE="$C --center 110,110 --nozzle-diameter 0.4 --filament-diameter 1.75"
    prusa-slicer --export-gcode $ONE cube.stl
    prusa-slicer --export-gcode $ONE --arc-fitting disabled|emit_center holed.stl
    prusa-slicer --export-3mf $ONE --color-change-gcode M600 -o slab.3mf slab.stl
    python3 inputs.py 3mf .    # adds the colour change to slab.3mf, writes two.3mf
    prusa-slicer --export-gcode $ONE --color-change-gcode M600 slab.3mf

The two-filament files (temperatures and types given per extruder):

    T="$C --temperature 215,215 --filament-type PLA;PLA --nozzle-diameter 0.4,0.4 --filament-diameter 1.75,1.75 --skirts 0"
    prusa-slicer --export-gcode $T --filament-colour "#FFFFFF;#FF0000" --extruder-colour "#FFFFFF;#FF0000" two.3mf
    prusa-slicer --export-gcode $T --filament-colour "#FFFFFF;#FF0000" --filament-density 1.24,1.24
        --single-extruder-multi-material --wipe-tower --use-relative-e-distances --layer-gcode "G92 E0" two.3mf

## OrcaSlicer 2.5.4 (official `Ubuntu2404` AppImage, extracted, on Ubuntu 24.04 with `xvfb-run`)

Presets from the v2.5.4 source tree: "MyMarlin 0.4 nozzle", "0.20mm Standard @MyMarlin", "Generic PLA @System",
completed by `python3 inputs.py presets resources/profiles DIR`. `process_arcs.json` has arc fitting on;
`process_notower.json` is `process.json` with `enable_prime_tower` = 0.

    orca-slicer --load-settings "machine.json;process.json" --slice 0 --outputdir out --export-statistics
        --load-filaments pla.json cube.stl|holed.stl
    ... --load-filaments pla.json --load-custom-gcodes m600.json slab.stl
    ... --load-filaments "pla.json;pla_red.json" --load-filament-ids "1,2" --assemble left.stl right.stl

`m600.json`: `{"mode":"SingleExtruder","gcodes":[{"type":"Custom","print_z":1.6,"color":"#FF0000","extruder":1,"extra":"M600"}]}`

## CuraEngine 5.0.0 (Debian trixie, `cura-engine` 1:5.0.0-5; definitions from `cura` 5.0.0-6)

    S="-s layer_height=0.2 -s layer_height_0=0.2 -s machine_nozzle_size=0.4 -s material_diameter=1.75
       -s machine_width=220 -s machine_depth=220 -s machine_height=250 -s machine_center_is_zero=false
       -s line_width=0.4 -s wall_line_width=0.4 -s wall_line_width_0=0.4 -s wall_line_width_x=0.4
       -s skin_line_width=0.4 -s infill_line_width=0.4 -s infill_line_distance=4 -s adhesion_type=skirt
       -s material_print_temperature=215 -s material_print_temperature_layer_0=215 -s material_bed_temperature=60
       -s roofing_layer_count=0 -s top_layers=4 -s bottom_layers=4"
    P="-s mesh_position_x=-10 -s mesh_position_y=-10"
    CuraEngine slice -v -p -j custom.def.json $S -e0 -j custom_extruder_1.def.json $S -l cube.stl $P -o cura_cube.gcode

    cura_two: ... -j custom.def.json $S -s machine_extruder_count=2 -s extruders_enabled_count=2
        -s prime_tower_enable=false -e0 -j custom_extruder_1.def.json $S -s extruder_nr=0 -l left.stl $P
        -e1 -j custom_extruder_2.def.json $S -s extruder_nr=1 -l right.stl $P

The engine's command line writes placeholders into the G-code header (the Cura application fills them in), so
its statistics come from the log: `Filament (mm^3): 3203` (cube), `769` (holed), `520` and `522` (two).
CuraEngine has no arc fitting and no colour change of its own.
