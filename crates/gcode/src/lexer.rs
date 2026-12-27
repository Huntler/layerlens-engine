//! Parallel tokeniser: turns text lines into compact commands. No machine state here.

use std::collections::BTreeMap;

use rayon::prelude::*;

use crate::{Cancel, Error, Feature, Flavour, Progress};

/// Parameter slots of a motion command.
pub(crate) const PX: usize = 0;
pub(crate) const PY: usize = 1;
pub(crate) const PZ: usize = 2;
pub(crate) const PE: usize = 3;
pub(crate) const PF: usize = 4;
pub(crate) const PI: usize = 5;
pub(crate) const PJ: usize = 6;
pub(crate) const PR: usize = 7;

/// Parameters of a motion-like command: a presence mask and values.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Params {
    pub mask: u8,
    pub v: [f64; 8],
}

/// M204 parameters in mm/s²: S sets both print and travel; P print, T travel, R retract.
/// Bit k of `mask` is set when value k was given.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Accel {
    pub mask: u8,
    pub s: f32,
    pub p: f32,
    pub t: f32,
    pub r: f32,
}

/// Klipper `SET_VELOCITY_LIMIT` parameters. Bit k of `mask` is set when value k was given
/// (1 = ACCEL, 2 = SQUARE_CORNER_VELOCITY, 4 = VELOCITY).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct VelLimit {
    pub mask: u8,
    pub accel: f32,
    pub junction: f32,
    pub velocity: f32,
}

/// Slots kept for M201/M203 (X Y Z E) and, for M205, additionally J (the junction deviation).
const SLOTS_XYZE: u8 = (1 << PX) | (1 << PY) | (1 << PZ) | (1 << PE);
const SLOTS_XYZEJ: u8 = SLOTS_XYZE | (1 << PJ);
/// The T parameter of M104/M109 was absent: the temperature applies to the current tool.
pub(crate) const NO_TOOL: u8 = 255;
/// Klipper machine setting, whole word, case-insensitive.
const VEL_LIMIT_WORD: &[u8] = b"SET_VELOCITY_LIMIT";
const ADVANCE_WORD: &[u8] = b"SET_PRESSURE_ADVANCE";

impl Params {
    pub fn has(&self, i: usize) -> bool {
        self.mask & (1 << i) != 0
    }
    pub fn get(&self, i: usize) -> Option<f64> {
        if self.has(i) { Some(self.v[i]) } else { None }
    }
}

/// Feature tag from a `;TYPE:` / `; FEATURE:` comment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FeatTag {
    Known(Feature),
    /// Custom G-code (start/end/tool-change): never deposits.
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Cmd {
    /// G0/G1 (code 1) or G2/G3 arcs (code 2 = CW, 3 = CCW).
    Move(u8, Params),
    AbsAll,
    RelAll,
    AbsE,
    RelE,
    SetPos(Params),
    Tool(u32),
    ColourChange,
    LayerChange,
    ZHeight(f32),
    LayerHeight(f32),
    Width(f32),
    Feature(FeatTag),
    /// `; OBJECT_ID:`: the moves that follow print this object (Bambu Studio).
    Object(u32),
    WipeStart,
    WipeEnd,
    /// The stages of a Prusa/Orca tool change on the wipe tower (`; CP TOOLCHANGE …`).
    Toolchange(ToolchangeStage),
    // Motion-log commands, only emitted with `Options::motion_log`. The interpreter ignores them for now.
    /// G4: the machine waits this many seconds (P was milliseconds, S seconds; no parameter: 0).
    Wait(f32),
    /// M400 or G28: the machine stops before the next move.
    Sync,
    /// G28 or G92 with X/Y/Z: the position was redefined or homed; the next move is not a travel.
    Jump,
    /// M204: acceleration limits.
    Accel(Accel),
    /// M205: X Y Z E jerk, J junction deviation.
    Jerk(Params),
    /// M201: maximum accelerations X Y Z E, mm/s².
    MaxAccel(Params),
    /// M203: maximum speeds X Y Z E, mm/s (never mm/min, whatever the flavour says).
    MaxSpeed(Params),
    /// Klipper SET_VELOCITY_LIMIT.
    VelLimit(VelLimit),
    /// M106/M107: the part cooling fan, 0…1 (M107 = off).
    Fan(f32),
    /// M106 P2 (the big fan at the side) and P3 (the chamber's fan), 0…1.
    SideFan(f32),
    ChamberFan(f32),
    /// M900 K or Klipper's SET_PRESSURE_ADVANCE: pressure advance, s.
    Advance(f32),
    /// M104/M109: nozzle temperature in °C; the tool, or `NO_TOOL` when T was absent.
    NozzleTemp(f32, u8),
    /// M140/M190: bed temperature in °C.
    BedTemp(f32),
    /// M141/M191: chamber temperature in °C.
    ChamberTemp(f32),
    /// M220: feed scale in percent (100 = normal).
    FeedScale(f32),
    /// G10/G11: firmware retraction (true = retract); the length comes from the header.
    FwRetract(bool),
}

/// What the filament is doing during a `; CP TOOLCHANGE` block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ToolchangeStage {
    /// Printing normally.
    None,
    /// Ramming onto the tower; it ends with the first retraction.
    Unload,
    /// The filament is out of the nozzle: cooling and loading moves push E but put nothing down.
    Loading,
}

pub(crate) struct Lexed {
    pub chunks: Vec<Vec<Cmd>>,
    pub meta: Vec<(String, String)>,
    pub unknown_commands: BTreeMap<String, u32>,
    pub unknown_features: BTreeMap<String, u32>,
    pub flavour: Flavour,
    pub lines: u64,
    pub has_layer_markers: bool,
}

struct ChunkOut {
    cmds: Vec<Cmd>,
    meta: Vec<(String, String)>,
    unknown_commands: BTreeMap<String, u32>,
    unknown_features: BTreeMap<String, u32>,
    lines: u64,
    has_layer_markers: bool,
}

pub(crate) fn lex_parallel(bytes: &[u8], motion_log: bool, progress: &dyn Progress, cancel: &Cancel) -> Result<Lexed, Error> {
    let threads = rayon::current_num_threads().max(1);
    let target = (bytes.len() / (threads * 8)).max(1 << 16);
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        let mut end = (start + target).min(bytes.len());
        while end < bytes.len() && bytes[end - 1] != b'\n' {
            end += 1;
        }
        ranges.push((start, end));
        start = end;
    }
    let n = ranges.len().max(1);
    let done = std::sync::atomic::AtomicUsize::new(0);
    let outs: Vec<ChunkOut> = ranges
        .par_iter()
        .enumerate()
        .map(|(i, &(s, e))| {
            if cancel.is_cancelled() {
                return None;
            }
            let out = lex_chunk(&bytes[s..e], i == 0, motion_log);
            let d = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            progress.report("PARSING", 0.6 * d as f32 / n as f32);
            Some(out)
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(Error::Cancelled)?;

    let head_len = bytes.len().min(8192);
    let flavour = detect_flavour(&bytes[..head_len]);
    let mut lexed = Lexed {
        chunks: Vec::with_capacity(outs.len()),
        meta: Vec::new(),
        unknown_commands: BTreeMap::new(),
        unknown_features: BTreeMap::new(),
        flavour,
        lines: 0,
        has_layer_markers: false,
    };
    for o in outs {
        lexed.lines += o.lines;
        lexed.has_layer_markers |= o.has_layer_markers;
        lexed.meta.extend(o.meta);
        for (k, v) in o.unknown_commands {
            *lexed.unknown_commands.entry(k).or_default() += v;
        }
        for (k, v) in o.unknown_features {
            *lexed.unknown_features.entry(k).or_default() += v;
        }
        lexed.chunks.push(o.cmds);
    }
    Ok(lexed)
}

fn detect_flavour(head: &[u8]) -> Flavour {
    let s = String::from_utf8_lossy(head);
    if s.contains("BambuStudio") {
        Flavour::Bambu
    } else if s.contains("OrcaSlicer") {
        Flavour::Orca
    } else if s.contains("SuperSlicer") {
        Flavour::SuperSlicer
    } else if s.contains("PrusaSlicer") {
        Flavour::Prusa
    } else if s.contains("Cura") || s.contains(";FLAVOR:") {
        Flavour::Cura
    } else {
        Flavour::Unknown
    }
}

fn lex_chunk(bytes: &[u8], first: bool, motion_log: bool) -> ChunkOut {
    let mut out = ChunkOut {
        cmds: Vec::with_capacity(bytes.len() / 24),
        meta: Vec::new(),
        unknown_commands: BTreeMap::new(),
        unknown_features: BTreeMap::new(),
        lines: 0,
        has_layer_markers: false,
    };
    // Header "key: value" pairs are only read at the very top of the file, before any command.
    let mut in_header = first;
    for line in bytes.split(|&b| b == b'\n') {
        out.lines += 1;
        let line = trim(line);
        if line.is_empty() {
            continue;
        }
        let (code, comment) = match line.iter().position(|&b| b == b';') {
            Some(p) => (trim(&line[..p]), Some(&line[p + 1..])),
            None => (line, None),
        };
        if let Some(c) = comment {
            lex_comment(c, &mut out, in_header);
        }
        if !code.is_empty() {
            in_header = false;
            lex_code(code, &mut out, motion_log);
        }
    }
    out
}

fn trim(s: &[u8]) -> &[u8] {
    let mut a = 0;
    let mut b = s.len();
    while a < b && s[a].is_ascii_whitespace() {
        a += 1;
    }
    while b > a && s[b - 1].is_ascii_whitespace() {
        b -= 1;
    }
    &s[a..b]
}

fn value_after<'a>(c: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    if c.starts_with(prefix) { Some(trim(&c[prefix.len()..])) } else { None }
}

fn lex_comment(c: &[u8], out: &mut ChunkOut, in_header: bool) {
    let t = trim(c);
    // Layer changes.
    if t == b"LAYER_CHANGE" || t == b"CHANGE_LAYER" || (t.starts_with(b"LAYER:") && !t.starts_with(b"LAYER_COUNT")) {
        out.has_layer_markers = true;
        out.cmds.push(Cmd::LayerChange);
        return;
    }
    type Tag = (&'static [u8], fn(f32) -> Cmd);
    let tagged: [Tag; 6] = [
        (b"Z:", Cmd::ZHeight),
        (b"Z_HEIGHT:", Cmd::ZHeight),
        (b"HEIGHT:", Cmd::LayerHeight),
        (b"LAYER_HEIGHT:", Cmd::LayerHeight),
        (b"WIDTH:", Cmd::Width),
        (b"LINE_WIDTH:", Cmd::Width),
    ];
    for (p, f) in tagged {
        if let Some(v) = value_after(t, p) {
            if let Some(x) = parse_num(v) {
                out.cmds.push(f(x as f32));
            }
            return;
        }
    }
    if let Some(v) = value_after(t, b"TYPE:").or_else(|| value_after(t, b"FEATURE:")) {
        let name = String::from_utf8_lossy(v);
        let tag = map_feature(&name).unwrap_or_else(|| {
            *out.unknown_features.entry(name.into_owned()).or_default() += 1;
            FeatTag::Known(Feature::Other)
        });
        out.cmds.push(Cmd::Feature(tag));
        return;
    }
    if let Some(id) = value_after(t, b"OBJECT_ID:") {
        if let Some(id) = std::str::from_utf8(trim(id)).ok().and_then(|s| s.parse().ok()) {
            out.cmds.push(Cmd::Object(id));
        }
        return;
    }
    if t == b"WIPE_START" {
        out.cmds.push(Cmd::WipeStart);
        return;
    }
    if t == b"WIPE_END" {
        out.cmds.push(Cmd::WipeEnd);
        return;
    }
    if let Some(v) = value_after(t, b"CP TOOLCHANGE ") {
        let stage = match v {
            b"UNLOAD" => Some(ToolchangeStage::Unload),
            b"LOAD" => Some(ToolchangeStage::Loading),
            b"WIPE" | b"END" => Some(ToolchangeStage::None),
            _ => None,
        };
        out.cmds.extend(stage.map(Cmd::Toolchange));
        return;
    }
    // Cura writes the layer count after its start G-code, outside the header.
    if let Some(v) = value_after(t, b"LAYER_COUNT:") {
        out.meta.push(("LAYER_COUNT".into(), String::from_utf8_lossy(v).into_owned()));
        return;
    }
    // Metadata: "key = value" anywhere (Prusa puts its config at the end), "key: value" in the header only.
    if let Some(p) = find(t, b" = ") {
        let k = trim(&t[..p]);
        if !k.is_empty() && k.len() < 80 && !k.contains(&b' ') {
            out.meta.push((String::from_utf8_lossy(k).into_owned(), String::from_utf8_lossy(trim(&t[p + 3..])).into_owned()));
        }
    } else if in_header && let Some(p) = t.iter().position(|&b| b == b':') {
        let k = trim(&t[..p]);
        if !k.is_empty() && k.len() < 80 {
            out.meta.push((String::from_utf8_lossy(k).into_owned(), String::from_utf8_lossy(trim(&t[p + 1..])).into_owned()));
        }
    }
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

/// Maps slicer feature names (Prusa/Orca/SuperSlicer `;TYPE:`, Bambu `; FEATURE:`, Cura `;TYPE:`) to features.
pub(crate) fn map_feature(name: &str) -> Option<FeatTag> {
    let n = name.trim().to_ascii_lowercase();
    use Feature as F;
    let f = match n.as_str() {
        "custom" => return Some(FeatTag::Custom),
        "outer wall" | "external perimeter" | "overhang wall" | "overhang perimeter" | "wall-outer" => F::OuterWall,
        "inner wall" | "perimeter" | "internal perimeter" | "wall-inner" | "floating vertical shell" => F::InnerWall,
        "top surface" | "top solid infill" | "skin" => F::Top,
        "bottom surface" | "bottom solid infill" => F::Bottom,
        "sparse infill" | "internal infill" | "infill" | "fill" => F::SparseInfill,
        "internal solid infill" | "solid infill" | "gap infill" | "gap fill" | "thin wall" => F::SolidInfill,
        "bridge" | "bridge infill" | "internal bridge" | "internal bridge infill" | "external bridge infill" => F::Bridge,
        "support"
        | "support material"
        | "support interface"
        | "support material interface"
        | "support transition"
        | "support-interface"
        | "support-infill" => F::Support,
        "ironing" => F::Ironing,
        "prime tower" | "wipe tower" | "prime-tower" => F::WipeTower,
        "skirt" | "brim" | "skirt/brim" | "skirt brim" => F::SkirtBrim,
        "mixed" | "unknown" => F::Other,
        _ => return None,
    };
    Some(FeatTag::Known(f))
}

fn lex_code(code: &[u8], out: &mut ChunkOut, motion_log: bool) {
    // Klipper machine settings are words, not G/M codes. Recognised either way so that the unknown-command
    // counts do not depend on the log; the command itself is only emitted with the log on.
    if is_whole_word(code, VEL_LIMIT_WORD) {
        if motion_log {
            out.cmds.push(Cmd::VelLimit(parse_vel_limit(&code[VEL_LIMIT_WORD.len()..])));
        }
        return;
    }
    if is_whole_word(code, ADVANCE_WORD) {
        if motion_log {
            let value = |t: &[u8]| t.get(8..).filter(|_| t[..8].eq_ignore_ascii_case(b"ADVANCE=")).and_then(parse_num);
            let set = code.split(|b| b.is_ascii_whitespace()).filter(|t| t.len() > 8).find_map(value);
            out.cmds.extend(set.map(|v| Cmd::Advance(v as f32)));
        }
        return;
    }
    let letter = code[0].to_ascii_uppercase();
    let mut i = 1;
    let (major, minor, ni) = parse_code_number(code, i);
    i = ni;
    let Some(major) = major else {
        count_unknown(code, out);
        return;
    };
    let params = |i| parse_params(&code[i..]);
    let cmd = match (letter, major, minor) {
        (b'G', 0 | 1, 0) => Cmd::Move(1, params(i)),
        (b'G', 2, 0) => Cmd::Move(2, params(i)),
        (b'G', 3, 0) => Cmd::Move(3, params(i)),
        (b'G', 90, 0) => Cmd::AbsAll,
        (b'G', 91, 0) => Cmd::RelAll,
        (b'G', 92, 0) => {
            let p = params(i);
            if motion_log && (p.has(PX) || p.has(PY) || p.has(PZ)) {
                // The position was redefined: the next logged move is a jump, not a travel.
                out.cmds.push(Cmd::Jump);
            }
            Cmd::SetPos(p)
        }
        (b'M', 82, 0) => Cmd::AbsE,
        (b'M', 83, 0) => Cmd::RelE,
        (b'M', 600, 0) => Cmd::ColourChange,
        (b'T', n, 0) => Cmd::Tool(n),
        // Known, harmless, or handled through their effects: firmware retraction, AMS blocks, temperatures, fans,
        // motion settings, waits, homing, levelling, progress. With the motion log on, the ones the log needs
        // become commands; the rest stay ignored either way.
        (b'G', 4 | 10 | 11 | 17 | 21 | 28 | 29 | 80, _)
        | (b'M', 73 | 104 | 105 | 106 | 107 | 109 | 140 | 141 | 190 | 191 | 201 | 203 | 204 | 205 | 220 | 221 | 400 | 620 | 621 | 84 | 900, _) => {
            if motion_log {
                log_machine_command(letter, major, &code[i..], out);
            }
            return;
        }
        _ => {
            count_unknown(code, out);
            return;
        }
    };
    out.cmds.push(cmd);
}

/// Whether `code` starts with the whole word `w`, case-insensitively (a word boundary must follow).
fn is_whole_word(code: &[u8], w: &[u8]) -> bool {
    code.len() >= w.len() && code[..w.len()].eq_ignore_ascii_case(w) && (code.len() == w.len() || code[w.len()].is_ascii_whitespace())
}

/// Parses `letter value` pairs for up to 4 given letters (upper-case, in order). Returns a presence mask
/// (bit k = letter k was given) and one value per letter. Only numbers directly after the letters count.
fn letter_vals(s: &[u8], letters: &[u8]) -> (u8, [f32; 4]) {
    let mut mask = 0u8;
    let mut v = [0.0f32; 4];
    let mut i = 0;
    while i < s.len() {
        let c = s[i].to_ascii_uppercase();
        i += 1;
        let Some(k) = letters.iter().position(|&l| l == c) else {
            continue;
        };
        let st = i;
        while i < s.len() && (s[i].is_ascii_digit() || matches!(s[i], b'.' | b'-' | b'+')) {
            i += 1;
        }
        if let Some(x) = parse_num(&s[st..i]) {
            mask |= 1 << k;
            v[k] = x as f32;
        }
    }
    (mask, v)
}

/// Klipper `SET_VELOCITY_LIMIT ACCEL= SQUARE_CORNER_VELOCITY= VELOCITY=`; unknown words are skipped.
fn parse_vel_limit(s: &[u8]) -> VelLimit {
    let mut out = VelLimit::default();
    for tok in s.split(|&b| b.is_ascii_whitespace()) {
        let Some(eq) = tok.iter().position(|&b| b == b'=') else {
            continue;
        };
        let Some(v) = parse_num(&tok[eq + 1..]) else {
            continue;
        };
        let key = &tok[..eq];
        if key.eq_ignore_ascii_case(b"ACCEL") {
            out.mask |= 1;
            out.accel = v as f32;
        } else if key.eq_ignore_ascii_case(b"SQUARE_CORNER_VELOCITY") {
            out.mask |= 2;
            out.junction = v as f32;
        } else if key.eq_ignore_ascii_case(b"VELOCITY") {
            out.mask |= 4;
            out.velocity = v as f32;
        }
    }
    out
}

/// Drops the parameter slots the command does not use.
fn keep_slots(p: Params, keep: u8) -> Params {
    Params { mask: p.mask & keep, ..p }
}

/// M106/M107: the fan the P parameter selects, at `speed`: the part fan (absent, 0 or 1), Bambu's side fan (2) or its
/// chamber fan (3). Others are left out.
fn fan(s: &[u8], speed: f32) -> Option<Cmd> {
    let (mask, v) = letter_vals(s, b"P");
    match if mask == 0 { 0 } else { v[0] as i32 } {
        0 | 1 => Some(Cmd::Fan(speed)),
        2 => Some(Cmd::SideFan(speed)),
        3 => Some(Cmd::ChamberFan(speed)),
        _ => None,
    }
}

/// Turns the machine-setting commands of the ignored list into motion-log commands. Everything else in that
/// list has no effect on the log. Only numbers directly after the listed letters count as parameters.
fn log_machine_command(letter: u8, major: u32, rest: &[u8], out: &mut ChunkOut) {
    match (letter, major) {
        (b'G', 4) => {
            // P is milliseconds, S is seconds; without a parameter the wait never ends (logged as 0 s).
            let (mask, v) = letter_vals(rest, b"PS");
            let s = if mask & 1 != 0 {
                v[0] / 1000.0
            } else if mask & 2 != 0 {
                v[1]
            } else {
                0.0
            };
            out.cmds.push(Cmd::Wait(s));
        }
        // Firmware retraction (G10 in, G11 out); any other parameter means something else: skip.
        (b'G', 10 | 11) if parse_params(rest).mask == 0 => out.cmds.push(Cmd::FwRetract(major == 10)),
        (b'G', 28) => {
            // Homed axes go to 0 unless unknown; keep it simple: the next move jumps and syncs.
            out.cmds.push(Cmd::Jump);
            out.cmds.push(Cmd::Sync);
        }
        (b'M', 104 | 109) => {
            // T is optional and may name another tool; the interpreter decides whether to ignore it.
            let (mask, v) = letter_vals(rest, b"ST");
            if mask & 1 != 0 {
                let tool = if mask & 2 != 0 { v[1].clamp(0.0, 255.0) as u8 } else { NO_TOOL };
                out.cmds.push(Cmd::NozzleTemp(v[0], tool));
            }
        }
        (b'M', 106) => {
            let (mask, v) = letter_vals(rest, b"S");
            if mask & 1 != 0 {
                out.cmds.extend(fan(rest, (v[0] / 255.0).clamp(0.0, 1.0)));
            }
        }
        (b'M', 107) => out.cmds.extend(fan(rest, 0.0)),
        (b'M', 900) => {
            let (mask, v) = letter_vals(rest, b"K");
            if mask & 1 != 0 && v[0] >= 0.0 {
                out.cmds.push(Cmd::Advance(v[0]));
            }
        }
        (b'M', 140 | 190) => {
            let (mask, v) = letter_vals(rest, b"S");
            if mask & 1 != 0 {
                out.cmds.push(Cmd::BedTemp(v[0]));
            }
        }
        (b'M', 141 | 191) => {
            let (mask, v) = letter_vals(rest, b"S");
            if mask & 1 != 0 {
                out.cmds.push(Cmd::ChamberTemp(v[0]));
            }
        }
        (b'M', 204) => {
            // S sets both print and travel; P print, T travel, R retract.
            let (mask, v) = letter_vals(rest, b"SPTR");
            if mask != 0 {
                out.cmds.push(Cmd::Accel(Accel { mask, s: v[0], p: v[1], t: v[2], r: v[3] }));
            }
        }
        (b'M', 205) => {
            let p = keep_slots(parse_params(rest), SLOTS_XYZEJ);
            if p.mask != 0 {
                out.cmds.push(Cmd::Jerk(p));
            }
        }
        (b'M', 201) => {
            let p = keep_slots(parse_params(rest), SLOTS_XYZE);
            if p.mask != 0 {
                out.cmds.push(Cmd::MaxAccel(p));
            }
        }
        (b'M', 203) => {
            let p = keep_slots(parse_params(rest), SLOTS_XYZE);
            if p.mask != 0 {
                out.cmds.push(Cmd::MaxSpeed(p));
            }
        }
        (b'M', 220) => {
            // S is the feed percentage (100 = normal speed).
            let (mask, v) = letter_vals(rest, b"S");
            if mask & 1 != 0 {
                out.cmds.push(Cmd::FeedScale(v[0]));
            }
        }
        (b'M', 400) => out.cmds.push(Cmd::Sync),
        _ => {}
    }
}

fn count_unknown(code: &[u8], out: &mut ChunkOut) {
    let end = code.iter().position(|b| b.is_ascii_whitespace()).unwrap_or(code.len()).min(16);
    let key = String::from_utf8_lossy(&code[..end]).to_ascii_uppercase();
    *out.unknown_commands.entry(key).or_default() += 1;
}

fn parse_code_number(code: &[u8], mut i: usize) -> (Option<u32>, u32, usize) {
    let s = i;
    let mut v: u32 = 0;
    while i < code.len() && code[i].is_ascii_digit() {
        v = v.saturating_mul(10).saturating_add((code[i] - b'0') as u32);
        i += 1;
    }
    if i == s {
        return (None, 0, i);
    }
    let mut minor: u32 = 0;
    if i < code.len() && code[i] == b'.' {
        i += 1;
        while i < code.len() && code[i].is_ascii_digit() {
            // Saturating, as above: a file may carry any number of digits.
            minor = minor.saturating_mul(10).saturating_add((code[i] - b'0') as u32);
            i += 1;
        }
    }
    (Some(v), minor, i)
}

fn parse_params(s: &[u8]) -> Params {
    let mut p = Params::default();
    let mut i = 0;
    while i < s.len() {
        let c = s[i].to_ascii_uppercase();
        i += 1;
        let slot = match c {
            b'X' => PX,
            b'Y' => PY,
            b'Z' => PZ,
            b'E' => PE,
            b'F' => PF,
            b'I' => PI,
            b'J' => PJ,
            b'R' => PR,
            _ => continue,
        };
        let st = i;
        while i < s.len() && (s[i].is_ascii_digit() || matches!(s[i], b'.' | b'-' | b'+')) {
            i += 1;
        }
        if let Some(v) = parse_num(&s[st..i]) {
            p.mask |= 1 << slot;
            p.v[slot] = v;
        } else if st == i && slot != PF {
            // A bare axis letter (G92 E) means zero.
            p.mask |= 1 << slot;
            p.v[slot] = 0.0;
        }
    }
    p
}

/// Fast decimal parser for G-code numbers ("-.8", "130.728", "+1"). Returns `None` for garbage.
pub(crate) fn parse_num(s: &[u8]) -> Option<f64> {
    let s = trim(s);
    let mut i = 0;
    let mut neg = false;
    if i < s.len() && (s[i] == b'-' || s[i] == b'+') {
        neg = s[i] == b'-';
        i += 1;
    }
    let mut int: u64 = 0;
    let mut digits = 0;
    while i < s.len() && s[i].is_ascii_digit() {
        int = int.wrapping_mul(10).wrapping_add((s[i] - b'0') as u64);
        i += 1;
        digits += 1;
    }
    let mut frac = 0f64;
    if i < s.len() && s[i] == b'.' {
        i += 1;
        let mut f: u64 = 0;
        let mut n = 0i32;
        while i < s.len() && s[i].is_ascii_digit() {
            if n < 18 {
                f = f * 10 + (s[i] - b'0') as u64;
                n += 1;
            }
            i += 1;
            digits += 1;
        }
        frac = f as f64 / 10f64.powi(n);
    }
    if digits == 0 || digits > 30 {
        return None;
    }
    // Ignore trailing garbage such as units or "A" in "S0A".
    let v = int as f64 + frac;
    Some(if neg { -v } else { v })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(parse_num(b"-.8"), Some(-0.8));
        assert_eq!(parse_num(b"130.728"), Some(130.728));
        assert_eq!(parse_num(b"+2"), Some(2.0));
        assert_eq!(parse_num(b"x"), None);
        assert_eq!(parse_num(b""), None);
    }

    #[test]
    fn features() {
        assert_eq!(map_feature("Outer wall"), Some(FeatTag::Known(Feature::OuterWall)));
        assert_eq!(map_feature("External perimeter"), Some(FeatTag::Known(Feature::OuterWall)));
        assert_eq!(map_feature("WALL-INNER"), Some(FeatTag::Known(Feature::InnerWall)));
        assert_eq!(map_feature("Custom"), Some(FeatTag::Custom));
        assert_eq!(map_feature("Prime tower"), Some(FeatTag::Known(Feature::WipeTower)));
        assert_eq!(map_feature("whatever"), None);
    }

    #[test]
    fn params() {
        let p = parse_params(b" X1.5 Y-2 E.04");
        assert_eq!(p.get(PX), Some(1.5));
        assert_eq!(p.get(PY), Some(-2.0));
        assert_eq!(p.get(PE), Some(0.04));
        assert_eq!(p.get(PZ), None);
    }

    fn lex(s: &str, motion_log: bool) -> Vec<Cmd> {
        lex_chunk(s.as_bytes(), true, motion_log).cmds
    }

    #[test]
    fn cmd_does_not_grow() {
        // The motion-log variants must fit into the largest variant the lexer had before them.
        assert_eq!(std::mem::size_of::<Cmd>(), std::mem::size_of::<(u8, Params)>());
    }

    #[test]
    fn wait_sync_jump() {
        assert_eq!(lex("G4 P500", true), vec![Cmd::Wait(0.5)]);
        assert_eq!(lex("G4 S2.5", true), vec![Cmd::Wait(2.5)]);
        assert_eq!(lex("G4", true), vec![Cmd::Wait(0.0)]);
        assert_eq!(lex("M400", true), vec![Cmd::Sync]);
        assert_eq!(lex("G28", true), vec![Cmd::Jump, Cmd::Sync]);
        assert_eq!(lex("G92 X0 Y0 Z0", true), vec![Cmd::Jump, Cmd::SetPos(Params { mask: (1 << PX) | (1 << PY) | (1 << PZ), v: [0.0; 8] })]);
        assert_eq!(lex("G92 E0", true), vec![Cmd::SetPos(Params { mask: 1 << PE, v: [0.0; 8] })]);
        // With the log off, G92 stays what it always was: a SetPos, nothing more.
        assert_eq!(lex("G92 X0", false), vec![Cmd::SetPos(Params { mask: 1 << PX, v: [0.0; 8] })]);
    }

    #[test]
    fn accel_m204() {
        assert_eq!(lex("M204 S5000", true), vec![Cmd::Accel(Accel { mask: 1, s: 5000.0, ..Default::default() })]);
        let cmds = lex("M204 P800 T1200 R400", true);
        assert_eq!(cmds.len(), 1);
        match cmds[0] {
            Cmd::Accel(a) => assert_eq!((a.mask, a.s, a.p, a.t, a.r), (2 | 4 | 8, 0.0, 800.0, 1200.0, 400.0)),
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(lex("M204", true), vec![]);
    }

    #[test]
    fn jerk_max_acc_max_speed() {
        let cmds = lex("M205 X8 Y8 Z0.4 E1 J0.02 F9", true);
        assert_eq!(cmds.len(), 1);
        match cmds[0] {
            Cmd::Jerk(p) => {
                assert_eq!(p.get(PX), Some(8.0));
                assert_eq!(p.get(PJ), Some(0.02));
                assert!(!p.has(PF), "F is not a jerk parameter");
            }
            other => panic!("unexpected {other:?}"),
        }
        match lex("M201 X9000 Y9000 Z400 E5000", true)[0] {
            Cmd::MaxAccel(p) => {
                assert_eq!(p.get(PZ), Some(400.0));
                assert_eq!(p.get(PE), Some(5000.0));
            }
            other => panic!("unexpected {other:?}"),
        }
        match lex("M203 X200 Y200 Z20 E30", true)[0] {
            Cmd::MaxSpeed(p) => assert_eq!((p.get(PX), p.get(PE)), (Some(200.0), Some(30.0))),
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(lex("M203 F100", true), vec![], "F is not a speed parameter");
    }

    #[test]
    fn set_velocity_limit() {
        let cmds = lex("SET_VELOCITY_LIMIT ACCEL=5000 SQUARE_CORNER_VELOCITY=5.2 VELOCITY=200", true);
        assert_eq!(cmds.len(), 1);
        match cmds[0] {
            Cmd::VelLimit(v) => {
                assert_eq!(v.mask, 7);
                assert_eq!((v.accel, v.junction, v.velocity), (5000.0, 5.2, 200.0));
            }
            other => panic!("unexpected {other:?}"),
        }
        // Whole word, case-insensitive.
        assert!(matches!(lex("set_velocity_limit accel=1000", true)[0], Cmd::VelLimit(_)));
        // A longer word stays unknown, with or without the log.
        for log in [true, false] {
            let out = lex_chunk(b"SET_VELOCITY_LIMITX ACCEL=1", true, log);
            assert!(out.cmds.is_empty());
            assert_eq!(out.unknown_commands.values().sum::<u32>(), 1);
        }
        // With the log off: recognised (so not unknown) but no command.
        let out = lex_chunk(b"SET_VELOCITY_LIMIT ACCEL=1", true, false);
        assert!(out.cmds.is_empty());
        assert!(out.unknown_commands.is_empty());
    }

    #[test]
    fn fans() {
        assert_eq!(lex("M106 S127", true), vec![Cmd::Fan(127.0 / 255.0)]);
        assert_eq!(lex("M106 S255 P1", true), vec![Cmd::Fan(1.0)]);
        assert_eq!(lex("M106 P2 S255", true), vec![Cmd::SideFan(1.0)]);
        assert_eq!(lex("M106 P3 S51", true), vec![Cmd::ChamberFan(0.2)]);
        assert_eq!(lex("M107 P3", true), vec![Cmd::ChamberFan(0.0)]);
        assert_eq!(lex("M106 P5 S255", true), vec![], "a fan nobody knows");
        assert_eq!(lex("M900 K0.04 L1000 M10", true), vec![Cmd::Advance(0.04)]);
        assert_eq!(lex("SET_PRESSURE_ADVANCE EXTRUDER=extruder advance=0.05", true), vec![Cmd::Advance(0.05)]);
        assert_eq!(lex("SET_PRESSURE_ADVANCE", true), vec![]);
        assert_eq!(lex("M106", true), vec![], "without S there is no speed to log");
        assert_eq!(lex("M107", true), vec![Cmd::Fan(0.0)]);
        assert_eq!(lex("M107 P0", true), vec![Cmd::Fan(0.0)]);
        assert_eq!(lex("M107 P2", true), vec![Cmd::SideFan(0.0)]);
    }

    #[test]
    fn temperatures() {
        assert_eq!(lex("M104 S210", true), vec![Cmd::NozzleTemp(210.0, NO_TOOL)]);
        assert_eq!(lex("M109 T1 S205", true), vec![Cmd::NozzleTemp(205.0, 1)]);
        assert_eq!(lex("M140 S60", true), vec![Cmd::BedTemp(60.0)]);
        assert_eq!(lex("M191 S40", true), vec![Cmd::ChamberTemp(40.0)]);
        assert_eq!(lex("M104", true), vec![]);
    }

    #[test]
    fn feed_scale_and_firmware_retraction() {
        assert_eq!(lex("M220 S110", true), vec![Cmd::FeedScale(110.0)]);
        assert_eq!(lex("M220", true), vec![]);
        assert_eq!(lex("G10", true), vec![Cmd::FwRetract(true)]);
        assert_eq!(lex("G11 S1", true), vec![Cmd::FwRetract(false)]);
        assert_eq!(lex("G10 X1", true), vec![], "parameters other than S mean something else");
    }

    #[test]
    fn log_off_drops_the_new_commands() {
        let out = lex_chunk(
            b"G4 P500 M400 G28 M204 S5000 M205 X8 M201 X1 M203 X1 SET_VELOCITY_LIMIT ACCEL=1 M106 S127 M106 P2 S9 M900 K1 M107 M104 S210 M140 S60 M141 S40 M220 S110 G10 G11",
            true,
            false,
        );
        assert!(out.cmds.is_empty(), "{:?}", out.cmds);
        assert!(out.unknown_commands.is_empty(), "{:?}", out.unknown_commands);
    }
}
