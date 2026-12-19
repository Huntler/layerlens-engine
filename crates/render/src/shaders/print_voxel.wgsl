// Printing the voxel volume: the print path of the path tracer. `trace_volume` in volume.wgsl does the work.

fn print_trace(ro: vec3<f32>, rd: vec3<f32>, tmax: f32, lod: bool, mode: u32, rng: ptr<function, Rng>) -> Hit {
    return trace_volume(ro, rd, tmax, lod, mode, rng);
}

fn print_shade(h: Hit, p: vec3<f32>, rd: vec3<f32>, bounce: u32, rng: ptr<function, Rng>) -> Surf {
    return print_surface(h, p, rd, bounce, rng);
}
