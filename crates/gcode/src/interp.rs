//! Sequential interpreter: machine state, layers, deposition, widths, seams, arcs, and (optionally) the motion
//! log.

use std::collections::BTreeMap;
use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use crate::lexer::{Cmd, FeatTag, Lexed, NO_TOOL, PE, PF, PI as P_I, PJ, PR, PX, PY, PZ, Params, ToolchangeStage};
use crate::motion::{MotionLog, initial_state, retract_length};
use crate::{
    Bounds, Cancel, Error, Feature, Header, JunctionKind, Layer, MachineState, ObjectBounds, Options, Progress, Report, Segment, Tool, Toolpaths,
    Travel, move_flags,
};

/// Speed of a firmware retraction (G10/G11) in mm/s.
const FW_RETRACT_FEED: f32 = 40.0;

#[derive(Default)]
struct LayerBuild {
    z_comment: Option<f32>,
    h_comment: Option<f32>,
    /// The latest height comment of the layer: the sublayers of one layer each write their own.
    h_now: Option<f32>,
    z_extrude_max: Option<f32>,
    segments: Vec<Segment>,
    /// Index of the move that deposited each segment, in [`Motion::moves`]; only filled with the motion log on.
    segment_moves: Vec<u32>,
    travels: Vec<Travel>,
    time_s: f64,
}

struct Interp<'a> {
    opts: &'a Options,
    header: Header,
    area: f64,
    pos: [f64; 3],
    e: f64,
    abs_xyz: bool,
    abs_e: bool,
    feed: f64,
    tool: u8,
    max_tool: i32,
    feature: FeatTag,
    wiping: bool,
    toolchange: ToolchangeStage,
    in_print: bool,
    markers: bool,
    width_comment: Option<f32>,
    last_width: f32,
    continuous: bool,
    layers: Vec<LayerBuild>,
    report: Report,
    used: [bool; 16],
    /// The labelled objects so far, and the index of the one being printed.
    objects: Vec<ObjectBounds>,
    /// Object id to its index: a file may name any number of objects, a search per name would never end.
    object_index: BTreeMap<u32, usize>,
    object: Option<usize>,
    out_of_bed: u64,
    /// The end of the last extrusion in this layer, and whether a retraction (or wipe) followed it.
    travel_from: Option<([f32; 2], bool)>,
    /// The motion log, present only with `Options::motion_log`.
    log: Option<MotionLog>,
    /// Feed scale from M220 (1.0 = normal); scales the logged speed only.
    feed_scale: f64,
    /// Flags the next logged move gets from M400, G28 or G92.
    pending: u8,
    /// Firmware retraction length in mm, from the header.
    retract_len: f32,
}

pub(crate) fn interpret(lexed: &Lexed, header: Header, opts: &Options, progress: &dyn Progress, cancel: &Cancel) -> Result<Toolpaths, Error> {
    let area = PI * (header.filament_diameter as f64 * 0.5).powi(2);
    let max_tool = header.filament_colours.len() as i32 - 1;
    let last_width = header.nozzle_diameter * 1.125;
    let log = opts.motion_log.then(|| MotionLog::new([0.0, 0.0, 0.0], initial_state(&header)));
    let retract_len = if opts.motion_log { retract_length(&header) } else { 0.0 };
    let mut it = Interp {
        opts,
        header,
        area,
        pos: [0.0; 3],
        e: 0.0,
        abs_xyz: true,
        abs_e: true,
        feed: 3000.0,
        tool: 0,
        max_tool,
        feature: FeatTag::Known(Feature::Other),
        wiping: false,
        toolchange: ToolchangeStage::None,
        in_print: !lexed.has_layer_markers,
        markers: lexed.has_layer_markers,
        width_comment: None,
        last_width,
        continuous: false,
        layers: vec![LayerBuild::default()],
        report: Report::default(),
        used: [false; 16],
        objects: Vec::new(),
        object_index: BTreeMap::new(),
        object: None,
        out_of_bed: 0,
        travel_from: None,
        log,
        feed_scale: 1.0,
        pending: 0,
        retract_len,
    };
    let n = lexed.chunks.len().max(1);
    for (ci, chunk) in lexed.chunks.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        for cmd in chunk {
            it.step(cmd);
        }
        progress.report("PARSING", 0.6 + 0.35 * (ci + 1) as f32 / n as f32);
    }
    it.finish(lexed)
}

impl Interp<'_> {
    fn cur(&mut self) -> &mut LayerBuild {
        self.layers.last_mut().expect("at least one layer")
    }

    fn step(&mut self, cmd: &Cmd) {
        match *cmd {
            Cmd::Move(code, p) => self.motion(code, &p),
            Cmd::AbsAll => {
                self.abs_xyz = true;
                self.abs_e = true;
            }
            Cmd::RelAll => {
                self.abs_xyz = false;
                self.abs_e = false;
            }
            Cmd::AbsE => self.abs_e = true,
            Cmd::RelE => self.abs_e = false,
            Cmd::SetPos(p) => {
                if p.mask == 0 {
                    self.pos = [0.0; 3];
                    self.e = 0.0;
                }
                for (i, slot) in [PX, PY, PZ].into_iter().enumerate() {
                    if let Some(v) = p.get(slot) {
                        self.pos[i] = v;
                    }
                }
                if let Some(v) = p.get(PE) {
                    self.e = v;
                }
            }
            Cmd::Tool(t) => {
                if t < 16 {
                    if t as u8 != self.tool {
                        self.report.tool_changes += 1;
                    }
                    self.tool = t as u8;
                    self.max_tool = self.max_tool.max(t as i32);
                    self.continuous = false;
                    self.travel_from = None;
                    self.mark(|s| s.tool = t as u8);
                }
            }
            Cmd::ColourChange => {
                self.report.colour_changes += 1;
                let next = (self.max_tool + 1).min(15);
                self.max_tool = next;
                self.tool = next as u8;
                self.continuous = false;
                self.travel_from = None;
                self.mark(|s| s.tool = next as u8);
            }
            Cmd::LayerChange => {
                self.in_print = true;
                self.toolchange = ToolchangeStage::None;
                self.continuous = false;
                self.travel_from = None;
                if !self.cur().segments.is_empty() || self.cur().z_comment.is_some() {
                    self.layers.push(LayerBuild::default());
                }
            }
            Cmd::ZHeight(z) => {
                if self.markers {
                    let l = self.cur();
                    if l.z_comment.is_none() {
                        l.z_comment = Some(z);
                    }
                }
            }
            Cmd::LayerHeight(h) => {
                if h > 0.0 {
                    let l = self.cur();
                    if l.h_comment.is_none() {
                        l.h_comment = Some(h);
                    }
                    l.h_now = Some(h);
                }
            }
            Cmd::Width(w) => {
                if w > 0.0 {
                    self.width_comment = Some(w);
                }
            }
            Cmd::Feature(tag) => {
                if tag != self.feature {
                    self.continuous = false;
                }
                self.feature = tag;
                // The width comment outlives the feature: slicers write `; LINE_WIDTH:` only when it changes.
                let f = match tag {
                    FeatTag::Known(f) => f,
                    FeatTag::Custom => Feature::Other,
                };
                self.mark(|s| s.feature = f as u8);
            }
            Cmd::Object(id) => {
                self.object = Some(*self.object_index.entry(id).or_insert_with(|| {
                    self.objects.push(ObjectBounds { id, bounds: Bounds::EMPTY });
                    self.objects.len() - 1
                }));
            }
            Cmd::WipeStart => self.wiping = true,
            Cmd::WipeEnd => self.wiping = false,
            Cmd::Toolchange(stage) => self.toolchange = stage,
            // The machine-setting commands change the log only; they never touch the parser's own results.
            Cmd::Wait(s) => {
                if let Some(lg) = self.log.as_mut() {
                    // A wait belongs to no state change: it gets no pending flag and leaves them alone.
                    lg.push(self.pos, 0.0, s.max(0.0), move_flags::WAIT);
                }
            }
            Cmd::Sync => self.pending |= move_flags::SYNC,
            Cmd::Jump => self.pending |= move_flags::JUMP,
            Cmd::Accel(a) => self.mark(|s| {
                if a.mask & 1 != 0 {
                    // One value for both printing and travel.
                    s.accel_print = a.s;
                    s.accel_travel = a.s;
                }
                if a.mask & 2 != 0 {
                    s.accel_print = a.p;
                }
                if a.mask & 4 != 0 {
                    s.accel_travel = a.t;
                }
                if a.mask & 8 != 0 {
                    s.accel_retract = a.r;
                }
            }),
            Cmd::Jerk(p) => {
                self.mark(|s| set4(&mut s.jerk, &p));
                if let Some(j) = p.get(PJ) {
                    self.mark(|s| {
                        s.junction = j as f32;
                        s.junction_kind = JunctionKind::Deviation;
                    });
                }
                self.mark(|s| {
                    if s.junction_kind == JunctionKind::Unknown && s.jerk != [0.0; 4] {
                        s.junction_kind = JunctionKind::Jerk;
                    }
                });
            }
            Cmd::MaxAccel(p) => self.mark(|s| set4(&mut s.max_accel, &p)),
            Cmd::MaxSpeed(p) => self.mark(|s| set4(&mut s.max_speed, &p)),
            Cmd::VelLimit(v) => self.mark(|s| {
                if v.mask & 1 != 0 {
                    s.accel_print = v.accel;
                    s.accel_travel = v.accel;
                }
                if v.mask & 2 != 0 {
                    s.junction = v.junction;
                    s.junction_kind = JunctionKind::SquareCorner;
                }
                if v.mask & 4 != 0 {
                    s.max_speed[0] = v.velocity;
                    s.max_speed[1] = v.velocity;
                }
            }),
            Cmd::Fan(f) => self.mark(|s| s.fan = f),
            Cmd::SideFan(f) => self.mark(|s| s.aux_fan = f),
            Cmd::ChamberFan(f) => self.mark(|s| s.chamber_fan = f),
            Cmd::Advance(k) => self.mark(|s| s.advance_s = Some(k)),
            Cmd::NozzleTemp(t, tool) => {
                // T may name another tool than the one printing now: then the temperature is not ours.
                if tool == NO_TOOL || tool == self.tool {
                    self.mark(|s| s.nozzle_c = t);
                }
            }
            Cmd::BedTemp(t) => self.mark(|s| s.bed_c = t),
            Cmd::ChamberTemp(t) => self.mark(|s| s.chamber_c = t),
            Cmd::FeedScale(percent) => self.feed_scale = (percent as f64 / 100.0).clamp(0.0, 10.0),
            Cmd::FwRetract(retract) => {
                let e = if retract { -self.retract_len } else { self.retract_len };
                self.log_piece(self.pos, e, FW_RETRACT_FEED, 0);
            }
        }
    }

    /// Applies one change of the machine state to the log; a no-op with the log off.
    fn mark(&mut self, f: impl FnOnce(&mut MachineState)) {
        if let Some(lg) = &mut self.log {
            lg.set(f);
        }
    }

    /// Appends one logged move and returns its index (`u32::MAX` with the log off). `extra` carries the move's
    /// own flags; the flags pending from M400, G28 or G92 describe the start of this move and so belong to its
    /// first piece only, which is why they are taken here.
    fn log_piece(&mut self, to: [f64; 3], e: f32, feed: f32, extra: u8) -> u32 {
        match &mut self.log {
            Some(lg) => lg.push(to, e, feed, extra | std::mem::take(&mut self.pending)),
            None => u32::MAX,
        }
    }

    fn motion(&mut self, code: u8, p: &Params) {
        self.report.moves += 1;
        let mut target = self.pos;
        for (i, slot) in [PX, PY, PZ].into_iter().enumerate() {
            if let Some(v) = p.get(slot) {
                target[i] = if self.abs_xyz { v } else { self.pos[i] + v };
            }
        }
        let de = match p.get(PE) {
            Some(v) if self.abs_e => {
                let d = v - self.e;
                self.e = v;
                d
            }
            Some(v) => {
                self.e += v;
                v
            }
            None => 0.0,
        };
        if let Some(f) = p.get(PF).filter(|f| *f > 0.0) {
            self.feed = f;
        }
        if de > 0.0 {
            self.report.extruded_mm3 += de * self.area;
        }
        if (de < 0.0 || self.wiping)
            && let Some((_, retracted)) = self.travel_from.as_mut()
        {
            *retracted = true;
        }
        if de < 0.0 && self.toolchange == ToolchangeStage::Unload {
            self.toolchange = ToolchangeStage::Loading;
        }
        let pts = if code == 1 { vec![self.pos, target] } else { self.arc_points(code, p, target) };
        let mut total_len = 0.0;
        for w in pts.windows(2) {
            total_len += dist3(w[0], w[1]);
        }
        let t = total_len / (self.feed / 60.0).max(0.1);
        self.report.time_s += t;
        self.cur().time_s += t;

        let loading = self.toolchange == ToolchangeStage::Loading;
        let deposit = self.in_print && !self.wiping && !loading && de > 1e-7 && matches!(self.feature, FeatTag::Known(_)) && total_len > 1e-5;
        let feature = match self.feature {
            FeatTag::Known(f) => f,
            FeatTag::Custom => Feature::Other,
        };
        let logging = self.log.is_some();
        let xy_len: f64 = if deposit || logging { pts.windows(2).map(|w| dist2(w[0], w[1])).sum() } else { 0.0 };
        let n = pts.len().saturating_sub(1);
        let wipe = if self.wiping { move_flags::WIPE } else { 0 };
        let feed = (self.feed / 60.0 * self.feed_scale) as f32;
        let broke = de < 0.0 || dist2(self.pos, target) > 1e-6;
        // One move per path piece; a deposited piece records its move together with its segment.
        for (k, w) in pts.windows(2).enumerate() {
            let l = dist2(w[0], w[1]);
            let de_piece = if xy_len > 1e-5 { de * l / xy_len } else { de };
            if l == 0.0 && de_piece == 0.0 && w[0][2] == w[1][2] {
                continue; // nothing changes: no move at all
            }
            let mut extra = wipe;
            if code > 1 && k + 1 < n {
                // Every piece of a tessellated arc but its last one is an inner piece.
                extra |= move_flags::ARC;
            }
            let mv = self.log_piece(w[1], de_piece as f32, feed, extra);
            if deposit {
                if xy_len > 1e-5 && l > 1e-9 {
                    self.deposit(w[0], w[1], de_piece, feature, mv);
                }
            } else if broke {
                self.continuous = false;
            }
        }
        self.pos = target;
    }

    fn deposit(&mut self, a: [f64; 3], b: [f64; 3], de: f64, feature: Feature, mv: u32) {
        let logging = self.log.is_some();
        let len = dist2(a, b);
        let nozzle = self.header.nozzle_diameter;
        let h = self.cur().h_now.or(self.header.layer_height).unwrap_or(0.2).max(0.01) as f64;
        let width = match self.width_comment.filter(|_| !self.opts.width_from_e) {
            Some(w) => w,
            None => {
                self.report.estimated_widths += 1;
                if len >= self.opts.min_width_estimate_len as f64 {
                    // The sides of a line are round, so it is wider than a box of the same plastic. The width comments mean the same.
                    let w = (de * self.area / (len * h) + (1.0 - PI / 4.0) * h) as f32;
                    self.last_width = w.clamp(0.5 * nozzle, 2.5 * nozzle);
                }
                self.last_width
            }
        }
        .clamp(0.5 * nozzle, 2.5 * nozzle);
        let seam_start = feature.is_wall() && !self.continuous;
        let (a2, b2) = ([a[0] as f32, a[1] as f32], [b[0] as f32, b[1] as f32]);
        if let Some((from, retracted)) = self.travel_from.take()
            && (from[0] - a2[0]).hypot(from[1] - a2[1]) > 1.0
        {
            let filament = self.tool;
            self.cur().travels.push(Travel { a: from, b: a2, filament, retracted });
        }
        self.travel_from = Some((b2, false));
        self.continuous = true;
        self.used[self.tool as usize] = true;
        self.report.deposited_mm3 += de * self.area;
        self.report.segments += 1;
        if !(-5.0..=400.0).contains(&a[0]) || !(-5.0..=400.0).contains(&a[1]) {
            self.out_of_bed += 1;
        }
        let z = a[2].max(b[2]) as f32;
        if let Some(i) = self.object
            && !matches!(feature, Feature::WipeTower | Feature::SkirtBrim | Feature::Support)
        {
            let r = width * 0.5;
            let bounds = &mut self.objects[i].bounds;
            bounds.add([a2[0].min(b2[0]) - r, a2[1].min(b2[1]) - r, z - h as f32]);
            bounds.add([a2[0].max(b2[0]) + r, a2[1].max(b2[1]) + r, z]);
        }
        let tool = self.tool;
        let l = self.cur();
        l.z_extrude_max = Some(l.z_extrude_max.map_or(z, |m| m.max(z)));
        l.segments.push(Segment {
            a: [a[0] as f32, a[1] as f32],
            b: [b[0] as f32, b[1] as f32],
            width,
            z_top: z,
            height: l.h_now.unwrap_or(f32::INFINITY),
            filament: tool,
            feature,
            seam_start,
        });
        if logging {
            l.segment_moves.push(mv);
        }
    }

    fn arc_points(&self, code: u8, p: &Params, end: [f64; 3]) -> Vec<[f64; 3]> {
        let s = self.pos;
        let cw = code == 2;
        let center = if p.has(P_I) || p.has(PJ) {
            [s[0] + p.get(P_I).unwrap_or(0.0), s[1] + p.get(PJ).unwrap_or(0.0)]
        } else if let Some(r) = p.get(PR) {
            let d = [end[0] - s[0], end[1] - s[1]];
            let l = (d[0] * d[0] + d[1] * d[1]).sqrt();
            if l < 1e-9 || r.abs() < l * 0.5 - 1e-6 {
                return vec![s, end];
            }
            let h = (r * r - l * l * 0.25).max(0.0).sqrt();
            let m = [(s[0] + end[0]) * 0.5, (s[1] + end[1]) * 0.5];
            let perp = [-d[1] / l, d[0] / l];
            // CW with positive R: centre to the right of the chord; negative R picks the long way.
            let sign = if cw == (r > 0.0) { -1.0 } else { 1.0 };
            [m[0] + sign * h * perp[0], m[1] + sign * h * perp[1]]
        } else {
            return vec![s, end];
        };
        let r = ((s[0] - center[0]).powi(2) + (s[1] - center[1]).powi(2)).sqrt();
        if !r.is_finite() || r < 1e-6 {
            return vec![s, end];
        }
        let a0 = (s[1] - center[1]).atan2(s[0] - center[0]);
        let a1 = (end[1] - center[1]).atan2(end[0] - center[0]);
        let mut sweep = a1 - a0;
        let same = dist2(s, end) < 1e-6;
        if cw {
            if sweep >= -1e-9 || same {
                sweep -= TAU;
            }
        } else if sweep <= 1e-9 || same {
            sweep += TAU;
        }
        // Not `clamp`: it panics when an arc's radius is below the smallest chord error.
        let err = (self.opts.arc_chord_error as f64).max(1e-4).min(r);
        let step = 2.0 * (1.0 - err / r).clamp(-1.0, 1.0).acos();
        let n = ((sweep.abs() / step.max(1e-4)).ceil() as usize).clamp(1, 4096);
        let mut pts = Vec::with_capacity(n + 1);
        pts.push(s);
        for i in 1..n {
            let t = i as f64 / n as f64;
            let a = a0 + sweep * t;
            pts.push([center[0] + r * a.cos(), center[1] + r * a.sin(), s[2] + (end[2] - s[2]) * t]);
        }
        pts.push(end);
        pts
    }

    fn finish(mut self, lexed: &Lexed) -> Result<Toolpaths, Error> {
        let header = std::mem::take(&mut self.header);
        let mut builds: Vec<LayerBuild> = std::mem::take(&mut self.layers).into_iter().filter(|l| !l.segments.is_empty()).collect();
        if builds.is_empty() {
            return Err(Error::NoExtrusion);
        }
        // Z of each layer: the slicer's comment when present, else the highest extrusion.
        let ztop = |l: &LayerBuild| l.z_comment.or(l.z_extrude_max).unwrap_or(0.0);
        builds.sort_by(|a, b| ztop(a).total_cmp(&ztop(b)));
        // Merge layers at the same Z (sequential printing, or several markers per Z).
        let mut merged: Vec<LayerBuild> = Vec::with_capacity(builds.len());
        for l in builds {
            match merged.last_mut() {
                Some(m) if (ztop(m) - ztop(&l)).abs() < 1e-3 => {
                    m.segments.extend(l.segments);
                    m.segment_moves.extend(l.segment_moves);
                    m.travels.extend(l.travels);
                    m.time_s += l.time_s;
                }
                _ => merged.push(l),
            }
        }
        let mut layers = Vec::with_capacity(merged.len());
        // The move indices travel with their segments through the sorting and merging above.
        let mut segment_moves: Vec<Vec<u32>> = Vec::with_capacity(merged.len());
        let mut prev = 0.0f32;
        for mut l in merged {
            let z = ztop(&l);
            // Trust the slicer's height unless it would overlap the previous layer.
            let gap = z - prev;
            let h = match l.h_comment {
                Some(hc) if hc <= gap + 1e-3 => hc,
                _ => gap,
            }
            .clamp(0.01, 2.0);
            // Fit every segment into the layer: one as high as the layer takes its Z exactly; a thinner one (a
            // sublayer of mixed filaments) keeps its own height, inside the layer.
            for s in &mut l.segments {
                if s.height >= h - 1e-3 {
                    s.height = h;
                    s.z_top = z;
                } else {
                    s.height = s.height.max(0.01);
                    // clamp panics when its bounds are the wrong way round; keep them ordered and NaN out.
                    let lo = (z - h + s.height).min(z);
                    s.z_top = if s.z_top.is_nan() { z } else { s.z_top.clamp(lo, z) };
                }
            }
            segment_moves.push(l.segment_moves);
            layers.push(Layer { z_top: z, height: h, segments: l.segments, time_s: l.time_s as f32, travels: l.travels });
            prev = z;
        }

        let mut report = self.report;
        report.unknown_commands = lexed.unknown_commands.clone();
        report.unknown_features = lexed.unknown_features.clone();
        report.header_layer_count = header.layer_count;
        if let Some(n) = header.layer_count
            && n as usize != layers.len()
        {
            report.warnings.push(format!("The header announces {n} layers; {} layers with extrusion were found.", layers.len()));
        }
        if self.out_of_bed > 0 {
            report.warnings.push(format!("{} segments lie outside the bed area.", self.out_of_bed));
        }
        if !header.nozzle_from_file {
            report.warnings.push(format!("No nozzle diameter in the file; using {:.2} mm.", header.nozzle_diameter));
        }
        if !report.unknown_features.is_empty() {
            report.warnings.push(format!("{} unknown feature names were shown as OTHER.", report.unknown_features.len()));
        }
        if report.colour_changes > 0 {
            report.warnings.push(format!("{} M600 colour changes; each starts a new filament slot.", report.colour_changes));
        }

        let tool_count = (self.max_tool + 1).max(1) as usize;
        let tools = (0..tool_count.min(16))
            .map(|i| Tool {
                color: header.filament_colours.get(i).copied().flatten(),
                kind: header.filament_types.get(i).cloned().filter(|s| !s.is_empty()),
                name: header.filament_names.get(i).cloned().filter(|s| !s.is_empty()),
                used: self.used[i],
            })
            .collect();
        let motion = self.log.take().map(|lg| Arc::new(lg.into_motion(segment_moves)));
        let mut objects = self.objects;
        objects.retain(|o| !o.bounds.is_empty());
        let mut paths = Toolpaths { layers, tools, header, bounds: Bounds::EMPTY, model_bounds: Bounds::EMPTY, report, motion, objects };
        paths.update_bounds();
        Ok(paths)
    }
}

/// Writes the X Y Z E parameters of a command into a `[x, y, z, e]` array; absent parameters keep their value.
fn set4(dst: &mut [f32; 4], p: &Params) {
    for (i, slot) in [PX, PY, PZ, PE].into_iter().enumerate() {
        if let Some(v) = p.get(slot) {
            dst[i] = v as f32;
        }
    }
}

fn dist2(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt()
}

fn dist3(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2) + (b[2] - a[2]).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use crate::{Cancel, Feature, Options, read_bytes};

    fn read(s: &str) -> crate::Toolpaths {
        read_bytes(s.as_bytes(), &Options::default(), &(), &Cancel::new()).expect("parses")
    }

    #[test]
    fn simple_square_two_layers() {
        let g = "; nozzle_diameter = 0.4\nG90\nM83\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\n;TYPE:External perimeter\nG1 X0 Y0 Z0.2 F1200\n\
                 G1 X10 Y0 E0.5\nG1 X10 Y10 E0.5\nG1 X20 Y10\nG1 E-0.8\n;LAYER_CHANGE\n;Z:0.4\n;HEIGHT:0.2\nG1 Z0.4\nG1 E0.8\nG1 X30 Y10 E0.5\n";
        let p = read(g);
        assert_eq!(p.layers.len(), 2);
        assert!((p.layers[1].z_top - 0.4).abs() < 1e-6);
        assert_eq!(p.layers[0].segments.len(), 2);
        assert!(p.layers[0].segments[0].seam_start);
        assert!(!p.layers[0].segments[1].seam_start);
        assert_eq!(p.layers[0].segments[0].feature, Feature::OuterWall);
        // Width from E: 0.5 mm³·area / (10 mm · 0.2 mm), and what the round sides leave out
        let area = std::f32::consts::PI * 0.875f32.powi(2);
        let w = 0.5 * area / (10.0 * 0.2) + (1.0 - std::f32::consts::PI / 4.0) * 0.2;
        assert!((p.layers[0].segments[0].width - w.clamp(0.2, 1.0)).abs() < 1e-3);
    }

    #[test]
    fn rotate_z_turns_about_the_model_centre() {
        let g = "; nozzle_diameter = 0.4\nG90\nM83\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\n;TYPE:External perimeter\nG1 X0 Y0 Z0.2 F1200\n\
                 G1 X20 Y0 E0.5\nG1 X20 Y10 E0.5\n";
        let p = read(g);
        let c = p.model_bounds.center();
        let r = p.rotated_z(std::f32::consts::FRAC_PI_2);
        // A 20 × 10 footprint becomes 10 × 20 around the same centre; z is untouched.
        let (s0, s1) = (p.model_bounds.size(), r.model_bounds.size());
        assert!((s1[0] - s0[1]).abs() < 1e-3 && (s1[1] - s0[0]).abs() < 1e-3 && (s1[2] - s0[2]).abs() < 1e-6);
        let rc = r.model_bounds.center();
        assert!((rc[0] - c[0]).abs() < 1e-3 && (rc[1] - c[1]).abs() < 1e-3);
        // +90° maps (x, y) from the centre to (−y, x).
        let (a0, a) = (p.layers[0].segments[0].a, r.layers[0].segments[0].a);
        let (dx, dy) = (a0[0] - c[0], a0[1] - c[1]);
        assert!((a[0] - (c[0] - dy)).abs() < 1e-3 && (a[1] - (c[1] + dx)).abs() < 1e-3, "{a:?}");
        // A full turn is a no-op.
        let full = p.rotated_z(std::f32::consts::TAU);
        assert_eq!(full.layers[0].segments[0].a, p.layers[0].segments[0].a);
    }

    #[test]
    fn travels_record_retraction() {
        let g = "G90\nM83\n;LAYER_CHANGE\n;Z:0.2\n;TYPE:Outer wall\nG1 X0 Y0 Z0.2\nG1 X5 Y0 E0.3\nG1 X15 Y0\nG1 X20 Y0 E0.3\n\
                 G1 E-0.8\nG1 X30 Y0\nG1 E0.8\nG1 X35 Y0 E0.3\nG1 X35.5 Y0\nG1 X36 Y0 E0.1\n";
        let t = read(g);
        let tr = &t.layers[0].travels;
        assert_eq!(tr.len(), 2, "{tr:?}");
        assert_eq!((tr[0].a, tr[0].b, tr[0].retracted), ([5.0, 0.0], [15.0, 0.0], false));
        assert_eq!((tr[1].a, tr[1].b, tr[1].retracted), ([20.0, 0.0], [30.0, 0.0], true));
        // Travels are not material: the bounds end at the extrusions.
        assert!((t.bounds.max[0] - 36.0).abs() < 1.0);
    }

    #[test]
    fn extrusion_before_first_layer_is_ignored() {
        let g = "G90\nM83\nG1 X0 Y0 Z0.2\nG1 X50 E5\n;LAYER_CHANGE\n;Z:0.2\n;TYPE:Perimeter\nG1 X60 E0.3\n";
        let p = read(g);
        assert_eq!(p.segment_count(), 1);
    }

    #[test]
    fn arcs_are_tessellated() {
        let g = ";LAYER_CHANGE\n;Z:0.2\n;TYPE:Perimeter\nG90\nM83\nG1 X10 Y0 Z0.2\nG3 X-10 Y0 I-10 J0 E2\n";
        let p = read(g);
        let segs = &p.layers[0].segments;
        assert!(segs.len() > 10);
        let len: f32 = segs.iter().map(|s| s.length()).sum();
        assert!((len - std::f32::consts::PI * 10.0).abs() < 0.05, "len {len}");
        // CCW from (10,0) to (-10,0) passes through y > 0
        assert!(segs.iter().any(|s| s.b[1] > 9.0));
    }

    #[test]
    fn relative_and_absolute_e() {
        let g = ";LAYER_CHANGE\n;Z:0.2\n;TYPE:Perimeter\nG90\nM82\nG92 E0\nG1 X0 Y0 Z0.2\nG1 X10 E1\nG1 X20 E2\nG92 E0\nG1 X30 E1\n";
        let p = read(g);
        assert_eq!(p.segment_count(), 3);
    }

    #[test]
    fn tools_and_custom() {
        let g = "; filament_colour = #FF0000;#00FF00\n;LAYER_CHANGE\n;Z:0.2\nG90\nM83\nT1\n; FEATURE: Custom\nG1 X5 E3\n; FEATURE: Sparse infill\nG1 X10 Y0 Z0.2 E0.3\nT1000\nG1 X20 E0.3\n";
        let p = read(g);
        assert_eq!(p.segment_count(), 2);
        assert!(p.layers[0].segments.iter().all(|s| s.filament == 1));
        assert_eq!(p.tools.len(), 2);
        assert_eq!(p.tools[1].color, Some([0, 255, 0]));
    }

    #[test]
    fn width_comment_outlives_the_feature() {
        // Bambu writes `; LINE_WIDTH:` only when the width changes, not after every `; FEATURE:`.
        let g = "; CHANGE_LAYER\n; Z_HEIGHT: 0.2\n; LAYER_HEIGHT: 0.2\n; FEATURE: Inner wall\n; LINE_WIDTH: 0.45\n\
                 G90\nM83\nG1 X0 Y0 Z0.2 F1200\nG1 X10 Y0 E0.5\n; FEATURE: Outer wall\nG1 X10 Y10 E0.75\n\
                 ; CHANGE_LAYER\n; Z_HEIGHT: 0.4\n; LAYER_HEIGHT: 0.2\n; FEATURE: Outer wall\n; LINE_WIDTH: 0.45\n\
                 G1 Z0.4\nG1 X20 Y0 E0.75\n";
        let p = read(g);
        assert_eq!(p.segment_count(), 3);
        for l in &p.layers {
            for s in &l.segments {
                // The middle move would guess 0.90 mm from E; the comment from the layer start must hold.
                assert!((s.width - 0.45).abs() < 1e-6, "width {}", s.width);
            }
        }
        assert_eq!(p.report.estimated_widths, 0);
    }

    #[test]
    fn sublayers_keep_their_own_z_and_height() {
        // One 0.2 mm layer printed as two thin passes with different filaments, plus infill and a wipe tower line.
        let g = "; nozzle_diameter = 0.4\nG90\nM83\n\
                 ;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\n;TYPE:External perimeter\n\
                 G1 X0 Y0 Z0.2 F1200\nG1 X10 Y0 E0.5\n\
                 ;LAYER_CHANGE\n;Z:0.4\n;HEIGHT:0.2\n;TYPE:External perimeter\n\
                 ;LAYER_HEIGHT:0.102\nT0\nG1 X0 Y0 Z0.302\nG1 X10 Y0 E0.3\n\
                 ;LAYER_HEIGHT:0.098\nT1\nG1 X10 Y10 Z0.4\nG1 X0 Y10 E0.3\n\
                 ;LAYER_HEIGHT:0.2\n;TYPE:Internal infill\nG1 X5 Y5 Z0.4\nG1 X5 Y15 E0.3\n\
                 ;LAYER_HEIGHT:0.4\n;TYPE:Wipe tower\nG1 X50 Y50 Z0.4\nG1 X55 Y50 E0.3\n";
        let p = read(g);
        assert_eq!(p.layers.len(), 2, "the sublayers stay inside their layer");
        let l = &p.layers[1];
        assert_eq!(l.segments.len(), 4);
        let (t0, t1, infill, wipe) = (&l.segments[0], &l.segments[1], &l.segments[2], &l.segments[3]);
        // The two wall passes keep their own height and Z.
        assert!((t0.height - 0.102).abs() < 1e-4 && (t0.z_top - 0.302).abs() < 1e-4, "{t0:?}");
        assert!((t1.height - 0.098).abs() < 1e-4 && (t1.z_top - 0.4).abs() < 1e-4, "{t1:?}");
        // Together they fill the layer, the lower one's top meeting the upper one's bottom.
        assert!((t0.height + t1.height - 0.2).abs() < 1e-3);
        assert!((t0.z_top - (t1.z_top - t1.height)).abs() < 1e-3);
        // Infill and wipe tower take the layer's Z exactly.
        assert_eq!((infill.z_top, infill.height), (l.z_top, l.height));
        assert_eq!((wipe.z_top, wipe.height), (l.z_top, l.height));
    }

    #[test]
    fn labelled_objects_get_their_boxes() {
        let g = "G90\nM83\n; CHANGE_LAYER\n; Z_HEIGHT: 0.2\n; LAYER_HEIGHT: 0.2\n; LINE_WIDTH: 0.4\n\
                 ; OBJECT_ID: 7\n; FEATURE: Outer wall\nG1 X10 Y10 Z0.2\nG1 X20 Y10 E0.5\n\
                 ; FEATURE: Prime tower\nG1 X90 Y90\nG1 X95 Y90 E0.5\n\
                 ; OBJECT_ID: 5\n; FEATURE: Outer wall\nG1 X40 Y40\nG1 X40 Y50 E0.5\n\
                 ; CHANGE_LAYER\n; Z_HEIGHT: 0.4\n; LAYER_HEIGHT: 0.2\n\
                 ; OBJECT_ID: 7\n; FEATURE: Outer wall\nG1 X10 Y10 Z0.4\nG1 X10 Y30 E0.5\n";
        let p = read(g);
        assert_eq!(p.objects.iter().map(|o| o.id).collect::<Vec<_>>(), [7, 5]);
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4);
        let (one, two) = (p.objects[0].bounds, p.objects[1].bounds);
        assert!(near(one.min, [9.8, 9.8, 0.0]) && near(one.max, [20.2, 30.2, 0.4]), "{one:?}");
        assert!(near(two.min, [39.8, 39.8, 0.0]) && near(two.max, [40.2, 50.2, 0.2]), "{two:?}");
    }

    #[test]
    fn toolchange_loading_deposits_nothing() {
        // PrusaSlicer's block: ramming, retraction, cooling moves, loading, then purging on the tower.
        let g = "G90\nM83\n;LAYER_CHANGE\n;Z:0.2\n;TYPE:Wipe tower\nG1 X0 Y0 Z0.2\n; CP TOOLCHANGE START\n\
                 ; CP TOOLCHANGE UNLOAD\nG1 X10 E0.5\nG1 E-15\nG1 X0 E5\nG1 X10 E-5\nT1\nG1 E10\n\
                 ; CP TOOLCHANGE LOAD\nG1 X0 E63\n; CP TOOLCHANGE WIPE\nG1 X10 E0.5\n; CP TOOLCHANGE END\n";
        let p = read(g);
        assert_eq!(p.segment_count(), 2, "ramming and purge only");
        let area = std::f64::consts::PI * 0.875f64.powi(2);
        assert!((p.report.deposited_mm3 - area).abs() < 1e-6, "{}", p.report.deposited_mm3);
    }

    #[test]
    fn no_extrusion_is_an_error() {
        assert!(read_bytes(b"G1 X10\n", &Options::default(), &(), &Cancel::new()).is_err());
    }
}
