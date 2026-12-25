// Printing extruded beads: the 8-wide BVH of crates/beads traced in the shader, with the bead shape maths ported
// from crates/beads/src/shape.rs and the traversal from crates/beads/src/trace.rs.

// The BVH, 20 words per node; the beads in leaf order, 10 words each.
@group(0) @binding(9) var<storage, read> bnodes: array<u32>;
@group(0) @binding(10) var<storage, read> beads: array<u32>;

// Bead length below which the direction is undefined.
const FLAT: f32 = 1e-6;
// Newton steps, the distance that counts as "on the surface", and the one that still does after the last step.
const BEAD_STEPS: u32 = 12u;
const BEAD_EPS: f32 = 2e-4;
const BEAD_EPS_LAST: f32 = 1e-3;
// bead_hit on a miss (t is never negative here).
const BEAD_MISS: f32 = -1.0;

// The bead reduced to its frame: x along the centre line from a, y across it, z up.
struct Frame {
    a: vec3<f32>,
    u: vec2<f32>,  // unit direction of the centre line in XY
    n: vec2<f32>,  // u turned 90° counter-clockwise
    len: f32,      // centre line length in XY
    z0: f32,
    z1: f32,
    w0: f32,
    w1: f32,
    h0: f32,
    h1: f32,
}

// A point in the bead's frame, with the sizes interpolated at it.
struct Local {
    past: f32,   // x minus the clamped position along the line: how far past the ends
    across: f32,
    zc: f32,     // centre line height here
    w: f32,
    h: f32,
    pz: f32,     // world z of the point
}

// The frame of bead i (10 words: a, b, width pair, height pair, packed meta, packed joints and high layer bits).
fn frame_of(i: u32) -> Frame {
    let k = i * 10u;
    var f: Frame;
    f.a = vec3<f32>(bitcast<f32>(beads[k]), bitcast<f32>(beads[k + 1u]), bitcast<f32>(beads[k + 2u]));
    let b = vec3<f32>(bitcast<f32>(beads[k + 3u]), bitcast<f32>(beads[k + 4u]), bitcast<f32>(beads[k + 5u]));
    let d = b.xy - f.a.xy;
    let len = sqrt(d.x * d.x + d.y * d.y);
    f.u = select(vec2<f32>(1.0, 0.0), d / len, len >= FLAT);
    f.len = select(0.0, len, len >= FLAT);
    f.n = vec2<f32>(-f.u.y, f.u.x);
    f.z0 = f.a.z;
    f.z1 = b.z;
    let ws = beads[k + 6u];
    let hs = beads[k + 7u];
    f.w0 = f32(ws & 65535u) / 8192.0;
    f.w1 = f32(ws >> 16u) / 8192.0;
    f.h0 = f32(hs & 65535u) / 8192.0;
    f.h1 = f32(hs >> 16u) / 8192.0;
    return f;
}

// The point in this frame.
fn frame_at(f: Frame, p: vec3<f32>) -> Local {
    var l: Local;
    let d = p.xy - f.a.xy;
    let x = dot(d, f.u);
    l.across = dot(d, f.n);
    let s = select(0.0, clamp(x / f.len, 0.0, 1.0), f.len >= FLAT);
    l.past = x - s * f.len;
    l.zc = f.z0 + s * (f.z1 - f.z0);
    l.w = f.w0 + s * (f.w1 - f.w0);
    l.h = f.h0 + s * (f.h1 - f.h0);
    l.pz = p.z;
    return l;
}

// Half the smaller of the two sizes here: the round part of the cross-section.
fn local_radius(l: Local) -> f32 {
    return min(l.w, l.h) * 0.5;
}

// The two edge distances: out of the plan stadium, and out of the height. One of them is 0 inside a corner strip,
// so the length of the pair is the distance to the round edge.
fn local_edges(l: Local) -> vec2<f32> {
    let r = local_radius(l);
    let d2 = sqrt(l.past * l.past + l.across * l.across);
    return vec2<f32>(max(d2 - (l.w * 0.5 - r), 0.0), max(abs(l.pz - l.zc) - (l.h * 0.5 - r), 0.0));
}

// Signed distance from the bead's surface at p, mm, negative inside, and its slope when p moves along rd.
fn frame_sdf_slope(f: Frame, p: vec3<f32>, rd: vec3<f32>) -> vec2<f32> {
    let l = frame_at(f, p);
    let e = local_edges(l);
    let len = length(e);
    let ru = dot(rd.xy, f.u);
    // Between the ends the sizes change with the position along the line.
    let ds = select(0.0, ru / max(f.len, FLAT), l.past == 0.0 && f.len >= FLAT);
    let w = 0.5 * ds * (f.w1 - f.w0);
    let h = 0.5 * ds * (f.h1 - f.h0);
    let zc = ds * (f.z1 - f.z0);
    let r = select(h, w, l.w < l.h);
    let d2 = max(sqrt(l.past * l.past + l.across * l.across), 1e-12);
    let ex = (l.past * ru + l.across * dot(rd.xy, f.n)) / d2 - (w - r);
    let ez = select(zc - rd.z, rd.z - zc, l.pz >= l.zc) - (h - r);
    return vec2<f32>(len - local_radius(l), (e.x * ex + e.y * ez) / max(len, 1e-12) - r);
}

// Outward unit normal at p; a point on the centre line gets the direction across it.
fn frame_normal(f: Frame, p: vec3<f32>) -> vec3<f32> {
    let l = frame_at(f, p);
    let e = local_edges(l);
    let d2 = sqrt(l.past * l.past + l.across * l.across);
    let across = select(vec2<f32>(f.n), (f.u * l.past + f.n * l.across) / d2, d2 > 1e-12);
    let dz = select(-e.y, e.y, l.pz >= l.zc);
    let v = vec3<f32>(across * e.x, dz);
    let len = length(v);
    return select(vec3<f32>(f.n, 0.0), v / len, len > 1e-12);
}

// Ray against the bead's bounding box in the local frame: (entry, exit) through `out`, false on a miss.
fn frame_slab(f: Frame, ro: vec3<f32>, rd: vec3<f32>, out: ptr<function, vec2<f32>>) -> bool {
    let d = ro - f.a;
    let o = vec3<f32>(dot(d.xy, f.u), dot(d.xy, f.n), d.z);
    let r = vec3<f32>(dot(rd.xy, f.u), dot(rd.xy, f.n), rd.z);
    let w = max(f.w0, f.w1) * 0.5;
    let h = max(f.h0, f.h1) * 0.5;
    let blo = vec3<f32>(-w, -w, min(f.z1 - f.z0, 0.0) - h);
    let bhi = vec3<f32>(f.len + w, w, max(f.z1 - f.z0, 0.0) + h);
    // A parallel axis only constrains when the origin is outside the slab.
    let par = abs(r) < vec3<f32>(1e-20);
    if any(par & ((o < blo) | (o > bhi))) { return false; }
    // WGSL promises nothing about infinities, so a parallel axis gets a huge finite slope instead.
    let inv = vec3<f32>(1.0) / select(r, vec3<f32>(1e-20), par);
    let l4 = (blo - o) * inv;
    let h4 = (bhi - o) * inv;
    let lo = min(l4, h4);
    let hi = max(l4, h4);
    // Sentinels below f32::MIN's reach, so any real slab plane moves them.
    var enter = -3.0e38;
    var exit = 3.0e38;
    enter = max(max(enter, lo.x), max(lo.y, lo.z));
    exit = min(min(exit, hi.x), min(hi.y, hi.z));
    (*out) = vec2<f32>(enter, exit);
    return enter <= exit;
}

// Where the ray enters the bead, between a point outside and one inside (each its t and distance).
fn enter_between(f: Frame, p0: vec3<f32>, rd: vec3<f32>, from_out: vec2<f32>, from_in: vec2<f32>) -> f32 {
    var a = from_out;
    var b = from_in;
    for (var k = 0u; k < BEAD_STEPS; k++) {
        let t = a.x + (b.x - a.x) * a.y / (a.y - b.y);
        let d = frame_sdf_slope(f, p0 + rd * t, rd).x;
        if abs(d) < BEAD_EPS { return t; }
        if d > 0.0 { a = vec2<f32>(t, d); } else { b = vec2<f32>(t, d); }
    }
    return a.x;
}

// First hit of the ray ro + rd · t (rd unit) on bead i within [0, tmax], its distance from ro, or BEAD_MISS. The
// search starts at the slab entry so f32 keeps precision when the ray comes from far away.
fn bead_hit(i: u32, ro: vec3<f32>, rd: vec3<f32>, tmax: f32) -> f32 {
    let f = frame_of(i);
    var se: vec2<f32>;
    if !frame_slab(f, ro, rd, &se) { return BEAD_MISS; }
    let enter = se.x;
    let exit = min(se.y, tmax);
    let t0 = max(enter, 0.0);
    if t0 > exit { return BEAD_MISS; }
    var t = t0 - enter;
    let tend = exit - enter;
    let p0 = ro + rd * enter;
    // Where the bead is convex, so is the distance along the ray: Newton steps from outside never pass the surface,
    // and once the distance grows there is nothing more to hit. Where it tapers, a step can end inside. A hit there
    // would lie in its own shadow, so the surface is then searched between that point and the last one outside.
    var d = 1e9;
    var outside = vec2<f32>(0.0, 0.0);
    for (var k = 0u; k < BEAD_STEPS; k++) {
        let ds = frame_sdf_slope(f, p0 + rd * t, rd);
        d = ds.x;
        if d < BEAD_EPS {
            if d < -BEAD_EPS && k > 0u { t = enter_between(f, p0, rd, outside, vec2<f32>(t, d)); }
            return enter + t;
        }
        outside = vec2<f32>(t, d);
        if ds.y > -1e-5 { return BEAD_MISS; }
        t -= d / ds.y;
        if t > tend { return BEAD_MISS; }
    }
    return select(BEAD_MISS, enter + t, d < BEAD_EPS_LAST);
}

// The slots of the node whose box the ray meets before tmax: a mask, one bit per slot. The eight child box tests
// come from the packed bytes with vec4 arithmetic, two slot halves at a time.
fn hit_slots(node: u32, ro: vec3<f32>, inv: vec3<f32>, tmin: f32, tmax: f32) -> u32 {
    let k = node * 20u;
    let o = vec3<f32>(bitcast<f32>(bnodes[k]), bitcast<f32>(bnodes[k + 1u]), bitcast<f32>(bnodes[k + 2u])) - ro;
    let e = unpack4xU8(bnodes[k + 3u]);
    let w3 = bnodes[k + 3u];
    // The biased exponent byte back to 2^(e − 128).
    let step = bitcast<f32>((e - vec4<u32>(1u)) << vec4<u32>(23u));
    var mask = 0u;
    for (var half = 0u; half < 2u; half++) {
        let xl = (o.x + vec4<f32>(unpack4xU8(bnodes[k + 8u + half])) * step.x) * inv.x;
        let yl = (o.y + vec4<f32>(unpack4xU8(bnodes[k + 10u + half])) * step.y) * inv.y;
        let zl = (o.z + vec4<f32>(unpack4xU8(bnodes[k + 12u + half])) * step.z) * inv.z;
        let xh = (o.x + vec4<f32>(unpack4xU8(bnodes[k + 14u + half])) * step.x) * inv.x;
        let yh = (o.y + vec4<f32>(unpack4xU8(bnodes[k + 16u + half])) * step.y) * inv.y;
        let zh = (o.z + vec4<f32>(unpack4xU8(bnodes[k + 18u + half])) * step.z) * inv.z;
        let a = max(max(min(xl, xh), min(yl, yh)), max(min(zl, zh), vec4<f32>(tmin)));
        let b = min(min(max(xl, xh), max(yl, yh)), min(max(zl, zh), vec4<f32>(tmax)));
        // An empty slot has its low side above its high side, which min/max would turn around: skip it by its meta.
        let inner = (vec4<u32>(w3 >> (24u + half * 4u)) & vec4<u32>(1u, 2u, 4u, 8u)) != vec4<u32>(0u);
        let used = inner | (unpack4xU8(bnodes[k + 6u + half]) != vec4<u32>(0u));
        let bits = select(vec4<u32>(0u), vec4<u32>(1u, 2u, 4u, 8u), used & (a <= b * (1.0 + 4e-7)));
        mask |= (bits.x | bits.y | bits.z | bits.w) << (half * 4u);
    }
    return mask;
}

// The hit on bead i at t for a ray ro + rd · t, ready to shade.
fn bead_res(i: u32, t: f32, ro: vec3<f32>, rd: vec3<f32>) -> Hit {
    var h = miss();
    let w8 = beads[i * 10u + 8u];
    let w9 = beads[i * 10u + 9u];
    let layer = (w8 >> 22u) | ((w9 >> 20u) & 63u) << 10u;
    h.t = t;
    h.kind = 1u;
    h.mat = i;
    h.attr = (w8 & 15u) | ((w8 >> 4u & 15u) << FEATURE_SHIFT);
    h.cell = vec3<i32>(0, 0, i32(layer));
    h.n = frame_normal(frame_of(i), ro + rd * t);
    h.face = face_of(h.n);
    h.lod = 0u;
    return h;
}

// The nearest bead a ray met: its distance and index, NO_BEAD for none.
struct Near { t: f32, i: u32 }
const NO_BEAD: u32 = 0xFFFFFFFFu;

// First or closest hit of the ray on the beads of the tree at `root`, before tmax, as crates/beads/src/trace.rs: the node-group stack, slots in
// `slot ^ oct` order, nodes beyond the closest hit culled. shadow: the first accepted hit ends it.
fn tree_trace(root: u32, ro: vec3<f32>, rd: vec3<f32>, tmax: f32, shadow: bool) -> Near {
    let inv = vec3<f32>(safe_inv(rd.x), safe_inv(rd.y), safe_inv(rd.z));
    // Bit i of oct set when the ray runs towards −i: the visit order that goes front to back.
    let oct = u32(rd.x < 0.0) | (u32(rd.y < 0.0) << 1u) | (u32(rd.z < 0.0) << 2u);
    var far = tmax;
    var best = NO_BEAD;
    // Groups of siblings still to visit: (first child, hit slots | inner slots << 8).
    var stack: array<vec2<u32>, 24>;
    var sp = 0u;
    stack[sp] = vec2<u32>(root, 0x101u);
    sp += 1u;
    while (sp > 0u) {
        sp -= 1u;
        let base = stack[sp].x;
        let masks = stack[sp].y;
        // The next slot in the ray's order.
        var slot = 0u;
        for (var k = 0u; k < 8u; k++) {
            let s = k ^ oct;
            if ((masks >> s) & 1u) != 0u { slot = s; break; }
        }
        let left = masks & ~(1u << slot);
        if (left & 255u) != 0u && sp < 24u {
            stack[sp] = vec2<u32>(base, left);
            sp += 1u;
        }
        let inner = (masks >> 8u) & 255u;
        let node = base + countOneBits(inner & ((1u << slot) - 1u));
        let hits = hit_slots(node, ro, inv, 0.0, far);
        let k = node * 20u;
        let imask = bnodes[k + 3u] >> 24u;
        let leaves = hits & ~imask;
        for (var s = 0u; s < 8u; s++) {
            if ((leaves >> s) & 1u) == 0u { continue; }
            let leaf = (bnodes[k + 6u + s / 4u] >> (8u * (s % 4u))) & 255u;
            let first = bnodes[k + 5u] + (leaf & 31u);
            for (var i = first; i <= first + (leaf >> 5u & 3u); i++) {
                let w8 = beads[i * 10u + 8u];
                let w9 = beads[i * 10u + 9u];
                let layer = (w8 >> 22u) | ((w9 >> 20u) & 63u) << 10u;
                if layer > u32(max_layer()) { continue; }
                if ((P.setting.w >> ((w8 >> 4u) & 15u)) & 1u) != 0u { continue; }
                let t = bead_hit(i, ro, rd, far);
                if t != BEAD_MISS {
                    far = t;
                    best = i;
                    if shadow { return Near(t, i); }
                }
            }
        }
        if (hits & imask) != 0u && sp < 24u {
            stack[sp] = vec2<u32>(bnodes[k + 4u], (hits & imask) | (imask << 8u));
            sp += 1u;
        }
    }
    return Near(far, best);
}

// The part table follows the 32 material entries: per part the three rows from the world to the part, then its box in the
// world as (min, root node) and (max, 0).
fn part_vec(part: u32, i: u32) -> vec4<f32> { return mats[32u + part * 5u + i]; }

// A world point in a part's coordinates, and a direction.
fn to_part(part: u32, p: vec3<f32>) -> vec3<f32> {
    let q = vec4<f32>(p, 1.0);
    return vec3<f32>(dot(part_vec(part, 0u), q), dot(part_vec(part, 1u), q), dot(part_vec(part, 2u), q));
}
fn turn_to_part(part: u32, d: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(part_vec(part, 0u).xyz, d), dot(part_vec(part, 1u).xyz, d), dot(part_vec(part, 2u).xyz, d));
}

// A direction of a part in the world: placements are rigid, so the way back is the transpose.
fn turn_to_world(part: u32, d: vec3<f32>) -> vec3<f32> {
    return part_vec(part, 0u).xyz * d.x + part_vec(part, 1u).xyz * d.y + part_vec(part, 2u).xyz * d.z;
}

// Parts put together: beads only have a shape with z up, so the ray goes into every part's own coordinates. A placement
// keeps lengths, so distances along the ray hold everywhere.
fn assembly_trace(ro: vec3<f32>, rd: vec3<f32>, tmax: f32, shadow: bool) -> Hit {
    let inv = vec3<f32>(safe_inv(rd.x), safe_inv(rd.y), safe_inv(rd.z));
    var near = Near(tmax, NO_BEAD);
    var part = 0u;
    for (var k = 0u; k < P.setting.x; k++) {
        let lo = part_vec(k, 3u);
        let a = (lo.xyz - ro) * inv;
        let b = (part_vec(k, 4u).xyz - ro) * inv;
        let tn = min(a, b);
        let tf = max(a, b);
        if max(max(tn.x, tn.y), max(tn.z, 0.0)) > min(min(tf.x, tf.y), min(tf.z, near.t)) { continue; }
        let n = tree_trace(bitcast<u32>(lo.w), to_part(k, ro), turn_to_part(k, rd), near.t, shadow);
        if n.i != NO_BEAD {
            near = n;
            part = k;
            if shadow { break; }
        }
    }
    if near.i == NO_BEAD { return miss(); }
    // The face stays the printed one: top and bottom as the part lay on the plate.
    var h = bead_res(near.i, near.t, to_part(part, ro), turn_to_part(part, rd));
    h.n = turn_to_world(part, h.n);
    h.cell.x = i32(part);
    return h;
}

// First or closest hit of the ray on the print. mode 1 = shadow: any hit will do.
fn print_trace(ro: vec3<f32>, rd: vec3<f32>, tmax: f32, lod: bool, mode: u32, rng: ptr<function, Rng>) -> Hit {
    if arrayLength(&bnodes) < 20u { return miss(); }
    if (P.setting.z & F_SECTION) == 0u { return whole_trace(ro, rd, tmax, mode); }
    // Cut open: only the part of the ray on the kept side counts.
    let above = dot(P.section.xyz, ro) - P.section.w;
    let rise = dot(P.section.xyz, rd);
    if above <= 0.0 {
        let end = select(tmax, min(tmax, -above / max(rise, 1e-12)), rise > 0.0);
        return whole_trace(ro, rd, end, mode);
    }
    if rise >= -1e-6 { return miss(); }
    let skip = above / -rise;
    if skip >= tmax { return miss(); }
    var h = whole_trace(ro + rd * skip, rd, tmax - skip, mode);
    if h.kind == 0u { return h; }
    if h.t < 1e-3 {
        // The ray starts inside a line: this is the cut face.
        h.n = P.section.xyz;
        h.face = 3u;
    }
    h.t += skip;
    return h;
}

fn whole_trace(ro: vec3<f32>, rd: vec3<f32>, tmax: f32, mode: u32) -> Hit {
    if P.setting.x != 0u { return assembly_trace(ro, rd, tmax, mode == 1u); }
    let n = tree_trace(0u, ro, rd, tmax, mode == 1u);
    if n.i == NO_BEAD { return miss(); }
    return bead_res(n.i, n.t, ro, rd);
}

// The marks of an inspection: nothing, minor, moderate, severe.
fn finding_color(mark: u32) -> vec3<f32> {
    switch mark {
        case 1u: { return rgb8(255.0, 214.0, 70.0); }
        case 2u: { return rgb8(255.0, 130.0, 30.0); }
        case 3u: { return rgb8(235.0, 30.0, 40.0); }
        default: { return rgb8(176.0, 178.0, 184.0); }
    }
}

// Bead shading: the geometric normal (the grooves are real geometry now), colours by feature and layer time as in
// print_surface, no seam bumps, no imperfections, no normal maps.
fn print_shade(h: Hit, p: vec3<f32>, rd: vec3<f32>, bounce: u32, rng: ptr<function, Rng>) -> Surf {
    let a = h.attr;
    let fil = a & 15u;
    let feature = (a >> FEATURE_SHIFT) & 15u;
    var s: Surf;
    s.n = h.n;
    s.cavity = 1.0;
    s.rough = mat_rough(fil);
    let iz = clamp(h.cell.z, 0, nl() - 1);
    let flags = P.setting.z;

    if (flags & F_BY_FEATURE) != 0u {
        s.albedo = feature_color(feature);
    } else if (flags & F_BY_TIME) != 0u {
        s.albedo = time_ramp(layers[iz].z);
    } else if (flags & F_BY_FINDING) != 0u {
        s.albedo = finding_color((beads[h.mat * 10u + 8u] >> 12u) & 3u);
    } else if bounce == 0u && P.setting.x == 0u && h.face != 3u && !(fil == 15u && feature == 11u) {
        // (The nozzle of a growing print is no plastic: nothing shines through it.)
        let inward = -h.n;
        s.albedo = inward_color(p + inward * 0.004, inward, fil, rng);
    } else {
        s.albedo = mat_color(fil);
    }
    // The bottom face of the first layer copies the plate, as in print_surface.
    let on_plate = h.face == 2u && h.cell.z == 0;
    if on_plate {
        var at = p;
        if P.setting.x != 0u { at = to_part(u32(h.cell.x), p); }
        let bp = bed_plate(at, vec3<f32>(0.0, 0.0, -1.0), P.setting.y);
        s.n = vec3<f32>(bp.n.xy, -bp.n.z);
        if P.setting.x != 0u { s.n = turn_to_world(u32(h.cell.x), s.n); }
        s.rough = bp.rough;
    }
    if (flags & F_CUT) != 0u && iz == max_layer() && max_layer() < nl() - 1 && h.face == 1u {
        s.albedo = mix(s.albedo, vec3<f32>(0.26, 0.11, 0.92), 0.35);
    }
    // Gloss: 128 is the filament as it is, 255 half as rough, below that duller.
    let gloss = f32((beads[h.mat * 10u + 8u] >> 14u) & 255u) / 128.0;
    if !on_plate { s.rough /= max(gloss, 0.3); }
    s.rough = clamp(s.rough, 0.05, 1.0);
    return s;
}
