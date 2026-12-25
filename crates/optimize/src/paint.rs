//! Paints supports onto a model: only the faces under which a print has failed get some.
//!
//! Bambu Studio keeps the paint in an attribute of each triangle. A large triangle can be painted in part: it is split into four by
//! the middles of its edges, and again, and the attribute spells that tree. Its supports of the "manual" types stand only below
//! painted faces.

use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Read};

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

/// How far beside a failed spot a face is painted, mm: a support holds a little more than what fell.
const REACH: f64 = 1.5;
/// How far above or below a face the spot may be, mm: the lines are laid in steps.
const STEPS: f64 = 0.6;
/// Pieces of a triangle with no longer edge than this, mm, or split so many times, are painted as a whole.
const FINE: f64 = 1.0;
const DEEPEST: u32 = 8;
/// A face looks down when its normal's z is below this.
const DOWN: f64 = -0.05;
/// What is lower than this lies on the plate, mm.
const PLATE: f64 = 0.3;
/// The slicer lays its plates out with gaps of a fifth of the bed.
const STRIDE: f64 = 1.2;
const MODEL: &str = "3D/3dmodel.model";
/// An object may be made of others, but not deeper than this.
const NESTED: u32 = 4;

/// Faces that need support.
pub(crate) struct Paint {
    /// The model files with painted faces, by their names in the project.
    pub files: BTreeMap<String, Vec<u8>>,
    /// Height of the highest painted face, mm.
    pub top: f32,
}

type V3 = [f64; 3];
/// Rows of a transform, the way along last.
type Affine = [[f64; 4]; 3];
const STAYS: Affine = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];

/// The 12 numbers of a 3MF transform, which are for row vectors.
fn affine(text: &str) -> Option<Affine> {
    let v: Vec<f64> = text.split_whitespace().map(str::parse).collect::<Result<_, _>>().ok()?;
    (v.len() == 12 && v.iter().all(|x| x.is_finite())).then(|| [0, 1, 2].map(|i| [v[i], v[3 + i], v[6 + i], v[9 + i]]))
}

/// `a` after `b`.
fn after(a: &Affine, b: &Affine) -> Affine {
    a.map(|r| [0, 1, 2, 3].map(|k| r[0] * b[0][k] + r[1] * b[1][k] + r[2] * b[2][k] + if k == 3 { r[3] } else { 0.0 }))
}

fn place(m: &Affine, p: &V3) -> V3 {
    m.map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3])
}

/// Whether it turns things inside out.
fn mirrors(m: &Affine) -> bool {
    (0..3).map(|k| m[0][k] * (m[1][(k + 1) % 3] * m[2][(k + 2) % 3] - m[1][(k + 2) % 3] * m[2][(k + 1) % 3])).sum::<f64>() < 0.0
}

fn attribute(e: &BytesStart, key: &[u8]) -> Option<String> {
    let a = e.attributes().flatten().find(|a| a.key.local_name().as_ref() == key)?;
    Some(String::from_utf8_lossy(&a.value).into_owned())
}

fn number<T: std::str::FromStr>(e: &BytesStart, key: &[u8]) -> Option<T> {
    attribute(e, key)?.parse().ok()
}

/// A triangle of a model file.
struct Triangle {
    corners: [usize; 3],
    /// Where in the file an attribute can be put in; `None` when the user has painted it already.
    open: Option<usize>,
}

/// An object: a mesh, or others put together.
#[derive(Default)]
struct Object {
    points: Vec<V3>,
    triangles: Vec<Triangle>,
    parts: Vec<Component>,
}

struct Component {
    /// The file it is in; `None` for the same one.
    file: Option<String>,
    object: u32,
    at: Affine,
}

/// A model file.
struct Model {
    text: String,
    objects: BTreeMap<u32, Object>,
    /// Where the copies of the objects stand.
    items: Vec<(u32, Affine)>,
}

impl Model {
    fn read(text: String) -> Option<Model> {
        let mut objects: BTreeMap<u32, Object> = BTreeMap::new();
        let mut items = Vec::new();
        let mut now = 0;
        let mut reader = Reader::from_str(&text);
        loop {
            let event = reader.read_event().ok()?;
            let (e, ends) = match &event {
                Event::Start(e) => (e, 1),
                Event::Empty(e) => (e, 2),
                Event::Eof => break,
                _ => continue,
            };
            let transform = || attribute(e, b"transform").map_or(Some(STAYS), |t| affine(&t));
            match e.local_name().as_ref() {
                b"object" => {
                    now = number(e, b"id")?;
                    objects.insert(now, Object::default());
                }
                b"vertex" => objects.get_mut(&now)?.points.push([number(e, b"x")?, number(e, b"y")?, number(e, b"z")?]),
                b"triangle" => {
                    let corners = [number(e, b"v1")?, number(e, b"v2")?, number(e, b"v3")?];
                    let end = usize::try_from(reader.buffer_position()).ok()? - ends;
                    objects.get_mut(&now)?.triangles.push(Triangle { corners, open: attribute(e, b"paint_supports").is_none().then_some(end) });
                }
                b"component" => {
                    let file = attribute(e, b"path").map(|p| p.trim_start_matches('/').to_string());
                    objects.get_mut(&now)?.parts.push(Component { file, object: number(e, b"objectid")?, at: transform()? });
                }
                b"item" => items.push((number(e, b"objectid")?, transform()?)),
                _ => {}
            }
        }
        Some(Model { text, objects, items })
    }
}

/// What the project says about its objects.
#[derive(Default)]
struct Placed {
    /// Object and which copy of it, for all on the plate.
    on_plate: Vec<(u32, usize)>,
    /// Parts of objects that are not printed: modifiers, blockers and the like.
    unprinted: Vec<(u32, u32)>,
}

impl Placed {
    fn read(xml: &str, wanted: u32) -> Option<Placed> {
        let mut out = Placed::default();
        let (mut object, mut plate, mut copy) = (0, 0, [None; 2]);
        let mut reader = Reader::from_str(xml);
        loop {
            match reader.read_event().ok()? {
                Event::Start(e) | Event::Empty(e) => match e.local_name().as_ref() {
                    b"object" => object = number(&e, b"id").unwrap_or(0),
                    b"part" if attribute(&e, b"subtype").is_some_and(|s| s != "normal_part") => out.unprinted.push((object, number(&e, b"id")?)),
                    b"plate" => plate = 0,
                    b"model_instance" => copy = [None; 2],
                    b"metadata" => match attribute(&e, b"key").unwrap_or_default().as_str() {
                        "plater_id" => plate = number(&e, b"value").unwrap_or(0),
                        "object_id" => copy[0] = number(&e, b"value"),
                        "instance_id" => copy[1] = number(&e, b"value"),
                        _ => {}
                    },
                    _ => {}
                },
                Event::End(e) if e.local_name().as_ref() == b"model_instance" => {
                    if let ([Some(object), Some(copy)], true) = (copy, plate == wanted) {
                        out.on_plate.push((object, copy as usize));
                    }
                }
                Event::Eof => return Some(out),
                _ => {}
            }
        }
    }
}

/// The size of the bed, mm.
fn bed(config: &str) -> Option<[f64; 2]> {
    let config: serde_json::Value = serde_json::from_str(config).ok()?;
    let mut size = [[f64::MAX, f64::MIN]; 2];
    for corner in config.get("printable_area")?.as_array()? {
        let (x, y) = corner.as_str()?.split_once('x')?;
        for (s, v) in size.iter_mut().zip([x, y]) {
            let v: f64 = v.trim().parse().ok()?;
            *s = [s[0].min(v), s[1].max(v)];
        }
    }
    let size = size.map(|[low, high]| high - low);
    size.iter().all(|s| s.is_finite() && *s > 1.0).then_some(size)
}

/// The failed spots, to look up what is near.
struct Spots(HashMap<[i32; 2], Vec<V3>>);

impl Spots {
    fn cell(x: f64, y: f64) -> [i32; 2] {
        [x, y].map(|v| (v / REACH).floor() as i32)
    }

    fn new(spots: &[[f32; 3]]) -> Self {
        let mut cells: HashMap<[i32; 2], Vec<V3>> = HashMap::new();
        for p in spots {
            let p = p.map(f64::from);
            cells.entry(Self::cell(p[0], p[1])).or_default().push(p);
        }
        Spots(cells)
    }

    /// Whether one is close to a face at `p`, which rises by `slope`.
    fn at(&self, p: V3, slope: f64) -> bool {
        let [x, y] = Self::cell(p[0], p[1]);
        let near = |q: &V3| (q[0] - p[0]).hypot(q[1] - p[1]) <= REACH && (q[2] - p[2]).abs() <= STEPS + REACH * slope.min(1.5);
        (-1..=1).any(|i| (-1..=1).any(|j| self.0.get(&[x + i, y + j]).is_some_and(|c| c.iter().any(near))))
    }

    /// Whether one may be close to something within a box.
    fn within(&self, low: V3, high: V3) -> bool {
        let up = STEPS + 1.5 * REACH;
        let meets = |c: &Vec<V3>| c.iter().any(|q| q[2] >= low[2] - up && q[2] <= high[2] + up);
        let (from, to) = (Self::cell(low[0] - REACH, low[1] - REACH), Self::cell(high[0] + REACH, high[1] + REACH));
        let inside = |c: &[i32; 2]| (0..2).all(|k| c[k] >= from[k] && c[k] <= to[k]);
        let count = (0..2).map(|k| (i64::from(to[k]) - i64::from(from[k]) + 1) as usize).fold(1, usize::saturating_mul);
        if count > self.0.len() {
            return self.0.iter().any(|(c, spots)| inside(c) && meets(spots));
        }
        (from[0]..=to[0]).any(|x| (from[1]..=to[1]).any(|y| self.0.get(&[x, y]).is_some_and(meets)))
    }
}

/// Paints one triangle.
struct Brush<'a> {
    spots: &'a Spots,
    /// Where the copies of the triangle are whose faces look down there, and how steep each is.
    copies: Vec<(Affine, f64)>,
    top: f64,
}

impl Brush<'_> {
    fn new<'a>(spots: &'a Spots, places: &[Affine], corners: &[V3; 3]) -> Brush<'a> {
        let copies = places.iter().filter_map(|m| {
            let [a, b, c] = corners.map(|p| place(m, &p));
            let (u, v) = ([0, 1, 2].map(|k| b[k] - a[k]), [0, 1, 2].map(|k| c[k] - a[k]));
            let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            let long = n.iter().map(|v| v * v).sum::<f64>().sqrt();
            let up = n[2] / long * if mirrors(m) { -1.0 } else { 1.0 };
            let looks = long > 0.0 && up < DOWN && [a, b, c].iter().any(|p| p[2] >= PLATE);
            looks.then(|| (*m, (1.0 - up * up).max(0.0).sqrt() / -up))
        });
        Brush { spots, copies: copies.collect(), top: f64::MIN }
    }

    /// The tree of a piece: `4` where it needs support, `0` where not, and `3` after its four quarters.
    fn piece(&mut self, corners: &[V3; 3], depth: u32) -> String {
        let near = self.copies.iter().any(|(m, _)| {
            let p = corners.map(|p| place(m, &p));
            let rim = |pick: fn(f64, f64) -> f64| [0, 1, 2].map(|k| pick(pick(p[0][k], p[1][k]), p[2][k]));
            self.spots.within(rim(f64::min), rim(f64::max))
        });
        if !near {
            return "0".into();
        }
        let [a, b, c] = *corners;
        let long = |p: &V3, q: &V3| (0..3).map(|k| (p[k] - q[k]).powi(2)).sum::<f64>().sqrt();
        if depth == DEEPEST || long(&a, &b).max(long(&b, &c)).max(long(&c, &a)) <= FINE {
            let middle = [0, 1, 2].map(|k| (a[k] + b[k] + c[k]) / 3.0);
            let mut needs = false;
            for (m, slope) in &self.copies {
                let p = place(m, &middle);
                if self.spots.at(p, *slope) {
                    (needs, self.top) = (true, self.top.max(p[2]));
                }
            }
            return if needs { "4" } else { "0" }.into();
        }
        let half = |p: &V3, q: &V3| [0, 1, 2].map(|k| 0.5 * (p[k] + q[k]));
        let (ab, bc, ca) = (half(&a, &b), half(&b, &c), half(&c, &a));
        let quarters = [[a, ab, ca], [ab, b, bc], [bc, c, ca], [ab, bc, ca]].map(|q| self.piece(&q, depth + 1));
        if quarters[0].len() == 1 && quarters.iter().all(|q| *q == quarters[0]) {
            return quarters[0].clone();
        }
        quarters.concat() + "3"
    }
}

/// All meshes on the plate: file and object, with where their copies are.
type Meshes = BTreeMap<(String, u32), Vec<Affine>>;

/// The project's archive, and the model files read so far.
struct Files<'a> {
    zip: zip::ZipArchive<Cursor<&'a [u8]>>,
    models: BTreeMap<String, Model>,
}

impl Files<'_> {
    fn text(&mut self, name: &str) -> Option<String> {
        let mut out = String::new();
        self.zip.by_name(name).ok()?.read_to_string(&mut out).ok()?;
        Some(out)
    }

    fn model(&mut self, name: &str) -> Option<&Model> {
        if !self.models.contains_key(name) {
            let text = self.text(name)?;
            self.models.insert(name.to_string(), Model::read(text)?);
        }
        self.models.get(name)
    }

    /// Finds the meshes of an object that stands at `at`, but for the parts in `without`.
    fn gather(&mut self, (file, id): (&str, u32), at: &Affine, without: &[u32], depth: u32, out: &mut Meshes) -> Option<()> {
        let object = self.model(file)?.objects.get(&id)?;
        if !object.triangles.is_empty() {
            out.entry((file.to_string(), id)).or_default().push(*at);
        }
        let parts = object.parts.iter().filter(|p| !without.contains(&p.object));
        let parts: Vec<_> = parts.map(|p| (p.file.clone().unwrap_or_else(|| file.to_string()), p.object, after(at, &p.at))).collect();
        for (file, id, at) in parts.into_iter().filter(|_| depth < NESTED) {
            self.gather((&file, id), &at, &[], depth + 1, out)?;
        }
        Some(())
    }
}

/// Paints the faces of the parts on a plate (1-based) that look down at one of the `spots`, mm on the plate. `None` when there is
/// none, or when the project does not say where its parts lie.
pub(crate) fn paint(project: &[u8], plate: u32, spots: &[[f32; 3]]) -> Option<Paint> {
    if spots.is_empty() {
        return None;
    }
    let mut files = Files { zip: zip::ZipArchive::new(Cursor::new(project)).ok()?, models: BTreeMap::new() };
    let placed = Placed::read(&files.text("Metadata/model_settings.config")?, plate)?;
    let config = files.text("Metadata/project_settings.config")?;
    let stride = bed(&config).unwrap_or([256.0; 2]).map(|s| s * STRIDE);
    let items = files.model(MODEL)?.items.clone();
    let mut meshes = Meshes::new();
    for (object, copy) in &placed.on_plate {
        let Some((_, at)) = items.iter().filter(|(id, _)| id == object).nth(*copy) else { continue };
        let mut at = *at;
        (0..2).for_each(|k| at[k][3] -= (at[k][3] / stride[k]).floor() * stride[k]);
        let without: Vec<u32> = placed.unprinted.iter().filter(|(o, _)| o == object).map(|(_, part)| *part).collect();
        files.gather((MODEL, *object), &at, &without, 0, &mut meshes)?;
    }
    let spots = Spots::new(spots);
    let mut top = f64::MIN;
    let mut texts: BTreeMap<&str, Vec<(usize, String)>> = BTreeMap::new();
    for ((file, id), places) in &meshes {
        let object = files.models.get(file)?.objects.get(id)?;
        for t in &object.triangles {
            let Some(open) = t.open else { continue };
            let [Some(a), Some(b), Some(c)] = t.corners.map(|i| object.points.get(i)) else { return None };
            let corners = [*a, *b, *c];
            let mut brush = Brush::new(&spots, places, &corners);
            let text = brush.piece(&corners, 0);
            if text != "0" {
                texts.entry(file).or_default().push((open, text));
                top = top.max(brush.top);
            }
        }
    }
    if texts.is_empty() {
        return None;
    }
    let mut out = BTreeMap::new();
    for (file, mut texts) in texts {
        texts.sort_unstable();
        out.insert(file.to_string(), put_in(&files.models.get(file)?.text, &texts).into_bytes());
    }
    Some(Paint { files: out, top: top as f32 })
}

/// Puts the paint in at its places and leaves everything else as it is.
fn put_in(model: &str, paint: &[(usize, String)]) -> String {
    let mut out = String::with_capacity(model.len() + paint.iter().map(|(_, t)| t.len() + 18).sum::<usize>());
    let mut from = 0;
    for (at, text) in paint {
        out += &model[from..*at];
        out += &format!(" paint_supports=\"{text}\"");
        from = *at;
    }
    out + &model[from..]
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Write;

    use super::*;

    /// Triangles of closed boxes from `low` to `high`, as the XML of a mesh.
    pub fn boxes(all: &[[V3; 2]]) -> String {
        const FACES: [[usize; 3]; 12] =
            [[0, 2, 3], [0, 3, 1], [4, 5, 7], [4, 7, 6], [0, 1, 5], [0, 5, 4], [2, 6, 7], [2, 7, 3], [0, 4, 6], [0, 6, 2], [1, 3, 7], [1, 7, 5]];
        let (mut points, mut faces) = (String::new(), String::new());
        for (n, ends) in all.iter().enumerate() {
            for i in 0..8 {
                points += &format!("<vertex x=\"{}\" y=\"{}\" z=\"{}\"/>", ends[i & 1][0], ends[i >> 1 & 1][1], ends[i >> 2][2]);
            }
            for f in FACES {
                let [a, b, c] = f.map(|i| i + 8 * n);
                faces += &format!("<triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\"/>");
            }
        }
        format!("<mesh><vertices>{points}</vertices><triangles>{faces}</triangles></mesh>")
    }

    /// A project from its files.
    pub fn archive(files: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).expect("starts");
            zip.write_all(text.as_bytes()).expect("writes");
        }
        zip.finish().expect("ends").into_inner()
    }

    /// The settings that put object 2 with part 1 on a plate.
    pub fn on_plate(plate: u32, subtype: &str) -> String {
        format!(
            "<config><object id=\"2\"><part id=\"1\" subtype=\"{subtype}\"/></object><plate><metadata key=\"plater_id\" value=\"{plate}\"/>\
             <model_instance><metadata key=\"object_id\" value=\"2\"/><metadata key=\"instance_id\" value=\"0\"/></model_instance></plate></config>"
        )
    }

    /// The main model: object 2 is made of `part`, which stands at `x`.
    pub fn main_model(own: &str, part: &str, x: f64) -> String {
        format!(
            "<model><resources>{own}<object id=\"2\"><components><component {part} transform=\"1 0 0 0 1 0 0 0 1 0 0 0\"/></components></object>\
             </resources><build><item objectid=\"2\" transform=\"1 0 0 0 1 0 0 0 1 {x} 128 0\"/></build></model>"
        )
    }

    /// A slab of 60 mm on a post of 20 mm.
    fn table() -> String {
        format!("<object id=\"1\">{}</object>", boxes(&[[[-5.0, -5.0, 0.0], [5.0, 5.0, 20.0]], [[-30.0, -30.0, 20.0], [30.0, 30.0, 23.0]]]))
    }

    fn simple(x: f64, plate: u32, subtype: &str) -> Vec<u8> {
        let main = main_model(&table(), "objectid=\"1\"", x);
        archive(&[(MODEL, &main), ("Metadata/model_settings.config", &on_plate(plate, subtype)), ("Metadata/project_settings.config", "{}")])
    }

    /// Spots every 0.5 mm over a square.
    fn square(from: f32, to: f32) -> Vec<[f32; 3]> {
        let n = ((to - from) * 2.0) as usize;
        (0..=n * n + 2 * n).map(|i| [from + 0.5 * (i % (n + 1)) as f32, from + 0.5 * (i / (n + 1)) as f32, 20.1]).collect()
    }

    /// The painted share of a triangle.
    fn share(text: &str) -> f64 {
        fn node(digits: &mut std::iter::Rev<std::str::Chars>) -> f64 {
            match digits.next() {
                Some('4') => 1.0,
                Some('3') => (0..4).map(|_| 0.25 * node(digits)).sum(),
                _ => 0.0,
            }
        }
        node(&mut text.chars().rev())
    }

    /// The paint of every triangle.
    fn painted(paint: &Paint, file: &str) -> Vec<(usize, String)> {
        let text = std::str::from_utf8(&paint.files[file]).expect("text");
        let paint = |t: &str| t.split_once("paint_supports=\"").map(|(_, t)| t[..t.find('"').expect("ends")].to_string());
        text.split("<triangle ").skip(1).enumerate().filter_map(|(i, t)| paint(&t[..t.find('>').expect("ends")]).map(|p| (i, p))).collect()
    }

    #[test]
    fn only_the_face_over_the_spots_is_painted() {
        let project = simple(128.0, 1, "normal_part");
        let found = paint(&project, 1, &square(103.0, 113.0)).expect("paints");
        assert!((found.top - 20.0).abs() < 0.01, "{}", found.top);
        let texts = painted(&found, MODEL);
        assert!(texts.iter().all(|(i, _)| [12, 13].contains(i)), "{texts:?}");
        // Each of the two is half of the slab.
        let area = texts.iter().map(|(_, t)| share(t) * 1800.0).sum::<f64>();
        assert!(area > 100.0 && area < 225.0, "{area}");
        let mut plain = String::from_utf8(found.files[MODEL].clone()).expect("text");
        texts.iter().for_each(|(_, t)| plain = plain.replacen(&format!(" paint_supports=\"{t}\""), "", 1));
        assert_eq!(plain, main_model(&table(), "objectid=\"1\"", 128.0));

        let all = paint(&project, 1, &square(98.0, 158.0)).expect("paints");
        assert_eq!(painted(&all, MODEL), [(12, "4".to_string()), (13, "4".to_string())]);
    }

    #[test]
    fn it_finds_parts_in_other_files_and_on_other_plates() {
        let main = main_model("", "p:path=\"/3D/Objects/object_1.model\" objectid=\"1\"", 128.0);
        let own = format!("<model><resources>{}</resources></model>", table());
        let settings = on_plate(1, "normal_part");
        let files = [
            (MODEL, main.as_str()),
            ("3D/Objects/object_1.model", &own),
            ("Metadata/model_settings.config", &settings),
            ("Metadata/project_settings.config", "{}"),
        ];
        let found = paint(&archive(&files), 1, &square(103.0, 113.0)).expect("paints");
        assert_eq!(found.files.keys().collect::<Vec<_>>(), ["3D/Objects/object_1.model"]);
        let second = simple(128.0 + 307.2, 2, "normal_part");
        assert!(paint(&second, 2, &square(103.0, 113.0)).is_some());
        assert!(paint(&second, 1, &square(103.0, 113.0)).is_none());
    }

    #[test]
    fn it_leaves_alone_what_is_none_of_its_business() {
        assert!(paint(&simple(128.0, 1, "normal_part"), 1, &[]).is_none());
        assert!(paint(&simple(128.0, 1, "support_blocker"), 1, &square(103.0, 113.0)).is_none());
        // Spots in the air, away from every face.
        let high: Vec<[f32; 3]> = square(103.0, 113.0).iter().map(|p| [p[0], p[1], 30.0]).collect();
        assert!(paint(&simple(128.0, 1, "normal_part"), 1, &high).is_none());
        // The first triangle of the underside is painted already.
        let main = main_model(&table(), "objectid=\"1\"", 128.0)
            .replace("v1=\"8\" v2=\"10\" v3=\"11\"", "v1=\"8\" v2=\"10\" v3=\"11\" paint_supports=\"8\"");
        let settings = on_plate(1, "normal_part");
        let own = archive(&[(MODEL, &main), ("Metadata/model_settings.config", &settings), ("Metadata/project_settings.config", "{}")]);
        let found = paint(&own, 1, &square(98.0, 158.0)).expect("paints");
        assert_eq!(painted(&found, MODEL), [(12, "8".to_string()), (13, "4".to_string())]);
    }
}
