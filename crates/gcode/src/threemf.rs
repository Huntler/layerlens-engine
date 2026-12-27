//! `.gcode.3mf` archives: a zip with `Metadata/plate_N.gcode`, and how the printed objects go together.

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use quick_xml::events::Event;

use crate::{Cancel, Error, Options, Progress, Toolpaths, read_bytes};

/// The most one file of an archive may unpack to. A few megabytes can unpack to more than any memory holds.
const MAX_ENTRY: u64 = 1 << 30;
/// How deep the XML may nest; the files of a project stay below ten.
const MAX_DEPTH: usize = 64;

/// Unpacks one file of an archive. The size the archive states is only a claim, so it is not trusted.
fn unpack<R: Read>(entry: &mut zip::read::ZipFile<'_, R>) -> Result<Vec<u8>, Error> {
    let too_big = || Error::Archive(format!("{} is too big", entry.name()));
    if entry.size() > MAX_ENTRY {
        return Err(too_big());
    }
    let mut out = Vec::with_capacity(entry.size().min(1 << 26) as usize);
    entry.by_ref().take(MAX_ENTRY + 1).read_to_end(&mut out)?;
    if out.len() as u64 > MAX_ENTRY {
        return Err(Error::Archive(format!("{} is too big", entry.name())));
    }
    Ok(out)
}

fn archive(bytes: &[u8]) -> Result<zip::ZipArchive<Cursor<&[u8]>>, Error> {
    zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| Error::Archive(e.to_string()))
}

/// Lists the plate numbers (1-based) that carry G-code in a `.gcode.3mf` archive, sorted.
pub fn plates_3mf(bytes: &[u8]) -> Result<Vec<u32>, Error> {
    let zip = archive(bytes)?;
    let mut plates: Vec<u32> = zip.file_names().filter_map(|n| n.strip_prefix("Metadata/plate_")?.strip_suffix(".gcode")?.parse().ok()).collect();
    plates.sort_unstable();
    if plates.is_empty() {
        return Err(Error::Archive("no Metadata/plate_N.gcode inside".into()));
    }
    Ok(plates)
}

/// Extracts the raw G-code bytes of one plate.
pub fn plate_bytes_3mf(bytes: &[u8], plate: u32) -> Result<Vec<u8>, Error> {
    let mut zip = archive(bytes)?;
    let mut f = zip.by_name(&format!("Metadata/plate_{plate}.gcode")).map_err(|_| Error::PlateNotFound(plate))?;
    unpack(&mut f)
}

/// Reads one plate (1-based) of a `.gcode.3mf` archive.
pub fn read_3mf(bytes: &[u8], plate: u32, opts: &Options, progress: &dyn Progress, cancel: &Cancel) -> Result<Toolpaths, Error> {
    progress.report("UNZIPPING", 0.0);
    let g = plate_bytes_3mf(bytes, plate)?;
    read_bytes(&g, opts, progress, cancel)
}

/// A printed object and where it belongs in the assembly.
#[derive(Clone, Debug, PartialEq)]
pub struct AssemblyPart {
    /// Its name in the project.
    pub name: String,
    /// The plate (1-based) it is printed on.
    pub plate: u32,
    /// Its label in the plate's G-code (`ObjectBounds::id`).
    pub object: u32,
    /// Rows of the rigid transform from the plate's G-code coordinates to the assembly:
    /// x' = `m[0][0]` x + `m[0][1]` y + `m[0][2]` z + `m[0][3]`.
    pub placement: [[f32; 4]; 3],
}

/// How the objects of a project go together (the slicer's assembly view).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Assembly {
    /// The parts on sliced plates, plate by plate.
    pub parts: Vec<AssemblyPart>,
    /// Names of the assembled objects that are on no sliced plate.
    pub missing: Vec<String>,
}

/// Rows of an affine transform for column vectors.
type Affine = [[f64; 4]; 3];

/// The 12 numbers of a 3MF transform, which are for row vectors.
fn affine(text: &str) -> Option<Affine> {
    let v: Vec<f64> = text.split_whitespace().map(str::parse).collect::<Result<_, _>>().ok()?;
    (v.len() == 12 && v.iter().all(|x| x.is_finite())).then(|| [0, 1, 2].map(|i| [v[i], v[3 + i], v[6 + i], v[9 + i]]))
}

/// `a` after `b`.
fn after(a: &Affine, b: &Affine) -> Affine {
    a.map(|r| [0, 1, 2, 3].map(|k| r[0] * b[0][k] + r[1] * b[1][k] + r[2] * b[2][k] + if k == 3 { r[3] } else { 0.0 }))
}

fn invert(m: &Affine) -> Option<Affine> {
    let cof = |r: usize, c: usize| {
        let (r1, r2, c1, c2) = ((r + 1) % 3, (r + 2) % 3, (c + 1) % 3, (c + 2) % 3);
        m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1]
    };
    let det = (0..3).map(|c| m[0][c] * cof(0, c)).sum::<f64>();
    if !det.is_finite() || det.abs() < 1e-12 {
        return None;
    }
    Some([0, 1, 2].map(|i| {
        let row = [0, 1, 2].map(|k| cof(k, i) / det);
        [row[0], row[1], row[2], -(0..3).map(|k| row[k] * m[k][3]).sum::<f64>()]
    }))
}

/// Whether the transform only turns and moves: the renderer needs that, and no print is made to be stretched or mirrored.
fn is_rigid(m: &Affine) -> bool {
    let dot = |a: usize, b: usize| (0..3).map(|k| m[a][k] * m[b][k]).sum::<f64>();
    let unit = (0..3).all(|a| (0..3).all(|b| (dot(a, b) - if a == b { 1.0 } else { 0.0 }).abs() < 1e-3));
    let det = (0..3).map(|k| m[0][k] * (m[1][(k + 1) % 3] * m[2][(k + 2) % 3] - m[1][(k + 2) % 3] * m[2][(k + 1) % 3])).sum::<f64>();
    unit && det > 0.0
}

type Attrs = BTreeMap<String, String>;

/// Walks through the XML elements: `see` gets the names of the open elements, the innermost last, and its attributes.
fn walk(xml: &str, mut see: impl FnMut(&[String], &Attrs)) -> Result<(), Error> {
    let bad = |e: &dyn std::fmt::Display| Error::Archive(e.to_string());
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut open: Vec<String> = Vec::new();
    loop {
        let event = reader.read_event().map_err(|e| bad(&e))?;
        match &event {
            Event::Start(e) | Event::Empty(e) => {
                if open.len() == MAX_DEPTH {
                    return Err(bad(&"the XML nests too deeply"));
                }
                open.push(String::from_utf8_lossy(e.local_name().as_ref()).into_owned());
                let mut attrs = Attrs::new();
                for a in e.attributes().flatten() {
                    let raw = String::from_utf8_lossy(&a.value).into_owned();
                    let value = quick_xml::escape::unescape(&raw).map(|v| v.into_owned()).unwrap_or(raw);
                    attrs.insert(String::from_utf8_lossy(a.key.local_name().as_ref()).into_owned(), value);
                }
                see(&open, &attrs);
                if matches!(event, Event::Empty(_)) {
                    open.pop();
                }
            }
            Event::End(_) => {
                open.pop();
            }
            Event::Eof => return Ok(()),
            _ => {}
        }
    }
}

/// An object and which copy of it.
type Instance = (u32, u32);

/// What `model_settings.config` says.
#[derive(Default)]
struct ModelSettings {
    names: BTreeMap<u32, String>,
    /// Per object on a plate: the plate, the instance and its label in the G-code.
    placed: Vec<(u32, Instance, u32)>,
    assembled: Vec<(Instance, Affine)>,
}

fn model_settings(xml: &str) -> Result<ModelSettings, Error> {
    let mut out = ModelSettings::default();
    let (mut object, mut plate) = (None, 0u32);
    let mut on_plate: [Option<u32>; 3] = [None; 3];
    walk(xml, |open, attrs| {
        let num = |k: &str| attrs.get(k).and_then(|v| v.parse::<u32>().ok());
        let path: Vec<&str> = open.iter().skip(1).map(String::as_str).collect();
        let (key, value) = (attrs.get("key").map_or("", String::as_str), num("value"));
        match path[..] {
            ["object"] => object = num("id"),
            ["object", "metadata"] if key == "name" => {
                if let (Some(id), Some(name)) = (object, attrs.get("value")) {
                    out.names.insert(id, name.clone());
                }
            }
            ["plate"] => plate = 0,
            ["plate", "metadata"] if key == "plater_id" => plate = value.unwrap_or(0),
            ["plate", "model_instance"] => on_plate = [None; 3],
            ["plate", "model_instance", "metadata"] => {
                if let Some(i) = ["object_id", "instance_id", "identify_id"].iter().position(|k| *k == key) {
                    on_plate[i] = value;
                    if let [Some(object), Some(instance), Some(label)] = on_plate {
                        out.placed.push((plate, (object, instance), label));
                        on_plate = [None; 3];
                    }
                }
            }
            ["assemble", "assemble_item"] => {
                if let (Some(o), Some(i), Some(m)) = (num("object_id"), num("instance_id"), attrs.get("transform").and_then(|t| affine(t))) {
                    out.assembled.push(((o, i), m));
                }
            }
            _ => {}
        }
    })?;
    Ok(out)
}

/// Where the objects lie on the slicer's table of plates.
fn build_items(xml: &str) -> Result<BTreeMap<Instance, Affine>, Error> {
    let mut items = BTreeMap::new();
    let mut copies: BTreeMap<u32, u32> = BTreeMap::new();
    walk(xml, |open, attrs| {
        if open.iter().skip(1).map(String::as_str).ne(["build", "item"]) {
            return;
        }
        let Some(id) = attrs.get("objectid").and_then(|v| v.parse().ok()) else { return };
        let copy = copies.entry(id).or_default();
        if let Some(m) = affine(attrs.get("transform").map_or("1 0 0 0 1 0 0 0 1 0 0 0", String::as_str)) {
            items.insert((id, *copy), m);
        }
        *copy += 1;
    })?;
    Ok(items)
}

/// The size of the bed in mm, from the project settings.
fn bed_size(json: &str) -> Option<[f64; 2]> {
    let settings: serde_json::Value = serde_json::from_str(json).ok()?;
    let mut b = [[f64::MAX, f64::MIN]; 2];
    for corner in settings.get("printable_area")?.as_array()? {
        let (x, y) = corner.as_str()?.split_once('x')?;
        for (b, v) in b.iter_mut().zip([x, y]) {
            let v: f64 = v.trim().parse().ok()?;
            *b = [b[0].min(v), b[1].max(v)];
        }
    }
    let size = b.map(|[lo, hi]| hi - lo);
    size.iter().all(|s| s.is_finite() && *s > 1.0).then_some(size)
}

/// Reads how the printed objects of a `.gcode.3mf` go together. `None` when the archive does not say, or when none of the
/// objects is on a sliced plate.
pub fn assembly_3mf(bytes: &[u8]) -> Result<Option<Assembly>, Error> {
    /// The slicer lays its plates out with gaps of a fifth of the bed.
    const STRIDE: f64 = 1.2;
    let mut zip = archive(bytes)?;
    let mut text = |name: &str| {
        let out = unpack(&mut zip.by_name(name).ok()?).ok()?;
        Some(String::from_utf8_lossy(&out).into_owned())
    };
    let (Some(model), Some(settings)) = (text("3D/3dmodel.model"), text("Metadata/model_settings.config")) else { return Ok(None) };
    let stride = text("Metadata/project_settings.config").and_then(|s| bed_size(&s)).unwrap_or([256.0; 2]).map(|s| s * STRIDE);
    let items = build_items(&model)?;
    let settings = model_settings(&settings)?;
    let sliced = plates_3mf(bytes)?;
    // From the plate to the object's own coordinates, then to the assembly.
    let placement = |on: &Instance, assembled: &Affine| {
        let item = items.get(on)?;
        let mut corner: Affine = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
        (0..2).for_each(|i| corner[i][3] = (item[i][3] / stride[i]).floor() * stride[i]);
        let m = after(assembled, &after(&invert(item)?, &corner));
        is_rigid(&m).then(|| m.map(|r| r.map(|v| v as f32)))
    };
    let mut parts = Vec::new();
    let mut missing = Vec::new();
    for (on, assembled) in &settings.assembled {
        let name = settings.names.get(&on.0).cloned().unwrap_or_else(|| format!("Object {}", on.0));
        let printed = settings.placed.iter().enumerate().find(|(_, p)| p.1 == *on && sliced.contains(&p.0));
        match printed.and_then(|(at, p)| Some((at, p, placement(on, assembled)?))) {
            Some((at, &(plate, _, object), placement)) => parts.push((plate, at, AssemblyPart { name, plate, object, placement })),
            None => missing.push(name),
        }
    }
    parts.sort_by_key(|p| (p.0, p.1));
    let parts: Vec<AssemblyPart> = parts.into_iter().map(|p| p.2).collect();
    Ok((!parts.is_empty()).then_some(Assembly { parts, missing }))
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn pack(files: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).expect("start");
            zip.write_all(text.as_bytes()).expect("write");
        }
        zip.finish().expect("finish").into_inner()
    }

    const MODEL: &str = r#"<?xml version="1.0"?><model xmlns:p="x"><resources/><build>
        <item objectid="4" p:UUID="a" transform="1 0 0 0 1 0 0 0 1 50 60 5"/>
        <item objectid="8" transform="0 1 0 -1 0 0 0 0 1 340 -200 2"/>
        <item objectid="9" transform="1 0 0 0 1 0 0 0 1 20 20 0"/></build></model>"#;
    const SETTINGS: &str = r#"<config>
        <object id="4"><metadata key="name" value="Lid &amp; hinge"/><part id="1"><metadata key="name" value="Inner"/></part></object>
        <object id="8"><metadata key="name" value="Wall"/></object><object id="9"><metadata key="name" value="Later"/></object>
        <plate><metadata key="plater_id" value="1"/><model_instance><metadata key="object_id" value="4"/>
          <metadata key="instance_id" value="0"/><metadata key="identify_id" value="101"/></model_instance></plate>
        <plate><metadata key="plater_id" value="2"/><model_instance><metadata key="object_id" value="8"/>
          <metadata key="instance_id" value="0"/><metadata key="identify_id" value="102"/></model_instance></plate>
        <plate><metadata key="plater_id" value="3"/><model_instance><metadata key="object_id" value="9"/>
          <metadata key="instance_id" value="0"/><metadata key="identify_id" value="103"/></model_instance></plate>
        <assemble><assemble_item object_id="8" instance_id="0" transform="1 0 0 0 0 1 0 -1 0 10 20 30" offset="0 0 0"/>
          <assemble_item object_id="4" instance_id="0" transform="1 0 0 0 1 0 0 0 1 0 0 0"/>
          <assemble_item object_id="9" instance_id="0" transform="1 0 0 0 1 0 0 0 1 0 0 0"/></assemble></config>"#;

    #[test]
    fn the_assembly_places_every_sliced_object() {
        let bed = r#"{"printable_area": ["0x0", "200x0", "200x250", "0x250"]}"#;
        let bytes = pack(&[
            ("3D/3dmodel.model", MODEL),
            ("Metadata/model_settings.config", SETTINGS),
            ("Metadata/project_settings.config", bed),
            ("Metadata/plate_1.gcode", ""),
            ("Metadata/plate_2.gcode", ""),
        ]);
        let a = assembly_3mf(&bytes).expect("reads").expect("an assembly");
        assert_eq!(a.missing, ["Later"]);
        let got: Vec<_> = a.parts.iter().map(|p| (p.name.as_str(), p.plate, p.object)).collect();
        assert_eq!(got, [("Lid & hinge", 1, 101), ("Wall", 2, 102)]);
        let at = |m: &[[f32; 4]; 3], p: [f32; 3]| m.map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3]);
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3);
        assert!(near(at(&a.parts[0].placement, [51.0, 62.0, 8.0]), [1.0, 2.0, 3.0]));
        // Plate 2 starts at (240, −300), so the wall's middle is at (100, 100, 2). The build turns its x to the plate's y and
        // its y to −x: this point is (3, −1, 4) in the wall. The assembly turns y to z and z to −y.
        let p = at(&a.parts[1].placement, [101.0, 103.0, 6.0]);
        assert!(near(p, [13.0, 16.0, 29.0]), "{p:?}");
    }

    #[test]
    fn without_an_assembly_there_is_none() {
        assert_eq!(assembly_3mf(&pack(&[("Metadata/plate_1.gcode", "")])).expect("reads"), None);
        let unsliced = pack(&[("3D/3dmodel.model", MODEL), ("Metadata/model_settings.config", SETTINGS), ("Metadata/plate_9.gcode", "")]);
        assert_eq!(assembly_3mf(&unsliced).expect("reads"), None);
        let broken = pack(&[("3D/3dmodel.model", "<a></b>"), ("Metadata/model_settings.config", SETTINGS), ("Metadata/plate_1.gcode", "")]);
        assert!(assembly_3mf(&broken).is_err());
    }
}
