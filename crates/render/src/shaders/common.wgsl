// Shared declarations: parameters, random numbers, colour helpers.
// Constants shared with Rust (attribute layout, flags) are prepended at load time from the Rust constants.

struct Params {
    vol0: vec4<f32>,      // origin.x, origin.y, r, nozzle
    vol1: vec4<u32>,      // nx, ny, layers, attribute chunk (u32 elements per attribute buffer)
    vol2: vec4<u32>,      // bricks x, y, z, filament count
    cam_pos: vec4<f32>,   // eye, lens radius (mm)
    cam_fwd: vec4<f32>,   // forward, focus distance (mm)
    cam_right: vec4<f32>, // right, focal length (trace pixels)
    cam_up: vec4<f32>,    // up, pixel angle (radians per trace pixel)
    screen: vec4<f32>,    // trace width, height, principal point x, y (trace pixels)
    light_dir: vec4<f32>, // direction to the key light, angular radius
    key: vec4<f32>,       // key radiance / flat
    horizon: vec4<f32>,   // sky horizon / flat
    zenith: vec4<f32>,    // sky zenith / flat
    ground: vec4<f32>,    // below the horizon / flat
    center: vec4<f32>,    // print bbox centre xyz, print top z
    size: vec4<f32>,      // print size xyz, optical cap (mm)
    setting: vec4<u32>,   // parts of an assembly (0: a single print), plate, flags, hidden feature mask
    frame: vec4<u32>,     // samples already accumulated, samples in this dispatch, seed, max layer
    misc: vec4<f32>,      // vignette strength, backlight radiance, max spp, layer time max
    under: vec4<f32>,     // linear colour under the print (rest surface)
    backdrop: vec4<f32>,  // linear colour of the backdrop / missed rays
    out_size: vec4<f32>,  // output width, height, tile offset x, y (output pixels)
    full_size: vec4<f32>, // full image width, height (for the vignette), tile offset x, y
    lens: vec4<f32>,      // radial distortion k1, half image diagonal (trace pixels), row slices, this slice
    light_c: vec4<f32>,   // area light centre, 1 = area light (0 = the infinitely distant cone)
    light_u: vec4<f32>,   // half-extent along the width, radiance normalisation
    light_v: vec4<f32>,   // half-extent along the height, strength of the lines on tops
    light_n: vec4<f32>,   // emitting normal, shadow ray reach (mm)
    imp0: vec4<f32>,      // imperfections (R5): banding, strings, support scars, layer colour
    imp1: vec4<f32>,      // dust, fingerprints, overhang bloom, string count (0 = none)
    adapt: vec4<f32>,     // adaptive sampling: minimum samples per tile, relative tolerance, luminance floor, max pixels over tolerance
    section: vec4<f32>,   // the print is cut open beyond dot(xyz, p) = w (F_SECTION)
}

const F_DOF: u32 = 1u;
const F_VIGNETTE: u32 = 2u;
const F_BACKLIT: u32 = 4u;
const F_QUICK: u32 = 8u;
const F_BY_FEATURE: u32 = 16u;
const F_BY_TIME: u32 = 32u;
const F_CUT: u32 = 64u;
const F_DENOISE: u32 = 128u;
const F_LINEAR_OUT: u32 = 256u;
const F_GLOSS: u32 = 512u;
const F_BY_FINDING: u32 = 1024u;
const F_SECTION: u32 = 2048u;


const PI: f32 = 3.14159265359;
const BIG: f32 = 1e9;

fn hash_u(x: u32) -> u32 {
    var v = x * 747796405u + 2891336453u;
    let w = ((v >> ((v >> 28u) + 4u)) ^ v) * 277803737u;
    return (w >> 22u) ^ w;
}

// Low-discrepancy sampling (PERFORMANCE.md item 1): a Kronecker sequence per dimension. Every random event in
// the path has a fixed dimension (the DIM_ constants in trace.wgsl), so one dimension always plays the same
// role on every pixel and sample. The value is a random offset per pixel and dimension plus the sample index
// times a constant, wrapped into [0, 1). The random offsets keep it unbiased. Dimensions 0 to 15 are the R2
// sequence (generalised golden ratios); dimensions 16 to 31 were added greedily so that the worst-case 2-D
// discrepancy against all earlier dimensions stays low, no two constants sit close together, and every constant
// keeps at least 0.15 from 0 and 1 (constants near 0 or 1 pair samples too closely at 2 and 3 samples).
// One-off search, see PERFORMANCE.md.
var<private> QMC_A: array<f32, 32> = array<f32, 32>(
    0.7548776662f, 0.5698402910f, 0.8285787868f, 0.6296793742f,
    0.3906954637f, 0.7178764344f, 0.9859366557f, 0.3189462379f,
    0.4963671157f, 0.8876718244f, 0.3655754123f, 0.6020094440f,
    0.2869872164f, 0.9353139987f, 0.1625827979f, 0.4474278761f,
    0.4842867280f, 0.6558229488f, 0.2381841757f, 0.7378289110f,
    0.4681244123f, 0.6739995260f, 0.6984579114f, 0.3404681596f,
    0.2131571996f, 0.4151744434f, 0.5818510001f, 0.7937404611f,
    0.8422063302f, 0.5185897734f, 0.1864761741f, 0.6140878976f,
);

struct Rng {
    s: u32, // hash state for the independent draws, reseeded per sample
    q: u32, // per-pixel seed of the low-discrepancy offsets, fixed for a render
    n: u32, // global sample index
    d: u32, // next secondary dimension of the pool below, reset per sample
}

fn rng_next(r: ptr<function, Rng>) -> f32 {
    (*r).s = hash_u((*r).s);
    return f32((*r).s >> 8u) / 16777216.0;
}

fn qmc(r: ptr<function, Rng>, dim: u32) -> f32 {
    let o = f32(hash_u((*r).q ^ (dim * 2654435761u + 0x9e3779b9u)) >> 8u) / 16777216.0;
    return fract(o + f32((*r).n) * QMC_A[dim]);
}

// Draws without a fixed dimension — the coverage coins in the volume walk, the translucency march and Russian
// roulette — take the next dimension of a pool, reset per sample, and fall back to the hash after it. Which
// event lands on which dimension depends on the path taken; that is the price of stratifying them at all.
const QMC_POOL: u32 = 22u;
const QMC_POOL_END: u32 = 32u;

fn qmc_next(r: ptr<function, Rng>) -> f32 {
    if (*r).d < QMC_POOL_END {
        let v = qmc(r, (*r).d);
        (*r).d += 1u;
        return v;
    }
    return rng_next(r);
}

fn hash2f(p: vec2<f32>) -> f32 {
    let q = vec2<u32>(bitcast<u32>(p.x * 1.0), bitcast<u32>(p.y * 1.0));
    return f32(hash_u(q.x ^ hash_u(q.y)) >> 8u) / 16777216.0;
}

fn hash21(p: vec2<i32>) -> f32 {
    return f32(hash_u(u32(p.x) * 1973u ^ hash_u(u32(p.y) * 9277u + 26699u)) >> 8u) / 16777216.0;
}

fn hash11(i: i32) -> f32 {
    return f32(hash_u(u32(i) * 2654435761u + 1013904223u) >> 8u) / 16777216.0;
}

fn vnoise(p: vec2<f32>) -> f32 {
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash21(i);
    let b = hash21(i + vec2<i32>(1, 0));
    let c = hash21(i + vec2<i32>(0, 1));
    let d = hash21(i + vec2<i32>(1, 1));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn fbm(p: vec2<f32>) -> f32 {
    var s = 0.0;
    var a = 0.5;
    var q = p;
    for (var i = 0; i < 4; i++) {
        s += a * vnoise(q);
        q = q * 2.03 + vec2<f32>(17.1, 9.7);
        a *= 0.5;
    }
    return s;
}

fn srgb_to_lin(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

fn lin_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055, x * 12.92, x <= vec3<f32>(0.0031308));
}

fn rgb8(r: f32, g: f32, b: f32) -> vec3<f32> {
    return srgb_to_lin(vec3<f32>(r, g, b) / 255.0);
}

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}
