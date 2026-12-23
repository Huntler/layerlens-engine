//! How the parts of a `.gcode.3mf` go together: `assembly_info <file>`. Each part's plate, label and box in the assembly.
use layerlens_gcode::{Bounds, Cancel, Options, assembly_3mf, read_3mf};

fn main() {
    let bytes = std::fs::read(std::env::args().nth(1).expect("a file")).expect("read the file");
    let Some(assembly) = assembly_3mf(&bytes).expect("read the assembly") else { return println!("no assembly") };
    let mut plate = None;
    for part in &assembly.parts {
        if plate.as_ref().is_none_or(|(n, _)| *n != part.plate) {
            plate = Some((part.plate, read_3mf(&bytes, part.plate, &Options::default(), &(), &Cancel::new()).expect("read the plate")));
        }
        let object = plate.as_ref().and_then(|(_, p)| p.objects.iter().find(|o| o.id == part.object));
        let Some(b) = object.map(|o| o.bounds) else {
            println!("{:>2} {:<20} not in the G-code", part.plate, part.name);
            continue;
        };
        let mut placed = Bounds::EMPTY;
        for k in 0..8 {
            let p = [0, 1, 2].map(|i| if k >> i & 1 == 0 { b.min[i] } else { b.max[i] });
            placed.add(part.placement.map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3]));
        }
        let [x, y, z] = [0, 1, 2].map(|i| format!("{:.1}…{:.1}", placed.min[i], placed.max[i]));
        println!("{:>2} {} {:<20} x {x}  y {y}  z {z}", part.plate, part.object, part.name);
    }
    println!("missing: {:?}", assembly.missing);
}
