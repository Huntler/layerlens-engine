// A print bed: the plate at z = 0 as far as it reaches, a dark room beyond.
const HALF: f32 = 20.0;

fn scene_trace(ro: vec3<f32>, rd: vec3<f32>, tmax: f32) -> SHit {
    var h = no_hit();
    let t = ray_plane_z(ro, rd, 0.0, tmax);
    if t < tmax && all(abs((ro + rd * t).xy - print_center().xy) < vec2<f32>(HALF)) {
        h.t = t;
        h.mat = 1u;
    }
    return h;
}

fn scene_surface(p: vec3<f32>, n: vec3<f32>, m: u32) -> Surf {
    return bed_plate(p, n, P.setting.y);
}

fn scene_background(rd: vec3<f32>) -> vec3<f32> {
    return P.backdrop.xyz;
}
