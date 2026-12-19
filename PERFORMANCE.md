# Further speedups

Yes, more is possible. The big gain is needing **fewer samples for the same image**, not faster samples: two small changes
give about the quality of today's 64 samples with 16. Making a single sample faster has yielded 3 to 7 % at best so far.

State: commit `a67362b`, M3 Pro on wall power, Metal, 2026-12-19. Items 1, 2 and 3 are implemented in the working tree on
top of that commit and measured in this repository; "Measured" for the rest means a prototype outside this repository was
benchmarked. What was already tried and dropped is in `DECISIONS.md`.

## Where the time goes

Stills at 1080², 64 samples (`examples/profile.rs` with the `LAYERLENS_DEBUG` gates):

| Part | Benchy | Fox |
|---|---|---|
| Whole still, without denoising | 1434 ms | 2514 ms |
| Camera rays and their surface | 27 % | 33 % |
| Shadow rays | 19 % | 24 % |
| Bounces, shading and the rest | 54 % | 43 % |

Translucency and imperfections are 2 to 3 % each (included above), the filter runs once for about 10 ms, and CPU work and
readback between batches is under 1 %. So only fewer samples, fewer rays or cheaper rays can help.

## Recommended order

| # | Approach | Gain | Effort | Status |
|---|---|---|---|---|
| 1 | Low-discrepancy sampler | same error with about 40 % fewer samples | small | done |
| 2 | Trust the denoiser more in short stills | with 1: 16 samples instead of 64 | small, needs a quality decision | done |
| 3 | Solid mask per brick | 3 to 7 % in LayerLens, 2 % slower in ReliefMark | small | done |
| 4 | Adaptive sampling | up to 22 to 29 % fewer samples | medium | estimated from measured noise |
| 5 | 16-bit floats in the shader | unknown | medium | idea |
| 6 | Split the tracer into stages (wavefront) | unknown | large | idea |
| 7 | Hardware ray tracing | unknown | large, experimental API | idea |

Approaches 1, 2 and 4 save time only when fewer samples are traced. LayerLens defaults to 512 samples (minimum 64 in the
app) and ReliefMark uses 256; both apps now trace with adaptive sampling on (LayerLens: an ADAPTIVE toggle in OUTPUT and
`--no-adaptive` on the CLI, on by default; ReliefMark: always), so they keep their counts and get the time back. Lowering
the counts as well (item 2) remains an option.

### 1. Low-discrepancy sampler — done

`rng_next` returns independent random numbers. Numbers that cover each dimension evenly leave less noise for the same time.
Implemented as a Kronecker sequence: a random offset per pixel and dimension, plus the global sample index
(`P.frame.x + s`, so the sequence runs on across batches and frames) times a constant. Every event with a fixed place in
the path has its own dimension — pixel jitter (0–1), the lens sample (2–3), and per bounce a block of six: key light, the
metal and gloss coins, the lobe — so branches that take a different number of draws never shift what a dimension means.
Draws without a fixed place (coverage coins in the volume walk, the translucency march, Russian roulette) take the next
dimension of a pool (22–31) that resets per sample and falls back to the hash after it.

The constants: dimensions 0–15 are the R2 sequence (generalised golden ratios); 16–31 were added greedily so the
worst-case 2-D discrepancy against all earlier dimensions stays low, no two sit within 0.012 of each other, and each keeps
0.15 from 0 and 1. The first attempt scored constants by summed discrepancy and produced near-duplicate pairs — two
dimensions sharing a constant — which held the gain to 2–12 % instead of 15–34 %; the worst-case criterion and the
separation rule fix that.

Mean ΔE against 2048 samples, 720², denoised as today, measured in this repository (lower is better):

| Samples | Benchy today | Benchy new | Fox today | Fox new |
|---|---|---|---|---|
| 16 | 1.415 | 1.173 | 1.776 | 1.413 |
| 32 | 1.076 | 0.913 | 1.319 | 1.046 |
| 64 | 0.846 | 0.700 | 1.000 | 0.779 |
| 256 | 0.566 | 0.391 | 0.608 | 0.419 |
| 512 | 0.461 | 0.309 | 0.480 | 0.319 |

Today's 64 samples match about 36–39 new ones (1.6–1.8× fewer), today's 32 about 19–20 — a little short of the prototype's
"half" (its table: 1.126 / 0.833 / 0.639 for Benchy at 16 / 32 / 64, within 3–10 % of these). The time per sample is
unchanged within the bench's run-to-run spread: two runs of the five scenes at 64 samples and 1440² came out at or below
the baseline and within 3 % above it. The sampler is unbiased: 64-sample stills against the saved pre-change images shift
each channel by at most 0.095 of 255 levels, and A8 now checks the denoised-versus-raw bias at 16 and 64 samples as well
as 256 (ΔE 0.18 and 0.23 on block averages, limit 0.75).

- **Where:** `qmc`, `qmc_next` and `QMC_A` in `common.wgsl`; the dimension constants and the seed in `trace.wgsl`; the
  coverage coins and the translucency march in `volume.wgsl`.
- **2 spp dip:** at 2 and 3 samples the image is worse than at 1 (benchy 3.59 against 2.66, fox 4.53 against 3.45):
  constants near 0 or 1 pair the two samples too closely, and R2's own 0.986, 0.935 and 0.888 contribute. Out of range for
  the apps (they trace at least 64); 4 and 8 samples are fine and monotonic from there (benchy 2.46, 1.60).
- **Open:** compare with Owen-scrambled Sobol. The apps still trace their default sample counts, so the gain is only
  realised once they lower them — with item 2.

### 2. Trust the denoiser more in short stills

`final_color` mixes the filtered image with the raw one by samples / `max_spp`. For stills, `render_tiles` sets `max_spp` to
1.5 × the requested samples, so every still ends up **74 % raw**, even with 4 samples. That protects against bias at high
sample counts but wastes the filter at low ones: 4 samples look hardly better than 1 (fox 3.36 against 3.46).

The prototype uses at least 384 for `max_spp`. Mean ΔE, with the largest single-pixel error in brackets:

| Samples | Benchy today | Benchy, 2 only | Benchy, 1 + 2 | Fox today | Fox, 2 only | Fox, 1 + 2 |
|---|---|---|---|---|---|---|
| 16 | 1.415 (27) | 0.757 (26) | 0.615 (20) | 1.776 (25) | 0.997 (32) | 0.862 (27) |
| 32 | 1.076 (17) | 0.678 (16) | 0.531 (16) | 1.319 (15) | 0.851 (25) | 0.701 (23) |
| 64 | 0.846 (12) | 0.619 (11) | 0.467 (11) | 1.000 (10) | 0.732 (23) | 0.573 (22) |

With both changes, 16 samples beat today's 64 in mean error, at about a quarter of the time (fox 326 ms against 1270 ms).

- **Catch:** single pixels can be further off (fox 27 against 10), probably fine detail that the filter smooths away. Nobody
  has looked at the images yet. Compare them by eye, close-ups of layer lines first.
- **Limit:** stills of 256 samples or more do not change with this value.
- **Where:** `max_spp` in `render_tiles`. Test A8 only checks bias at 256 samples; add one for 16 and 64.
- **Implemented:** `max_spp` in `render_tiles` is `max(1.5 × samples, 384)`; A8 already checks bias at 16 and 64 (passes,
  limit 0.75). Measured in this repository, 720² denoised against 2048 spp: Benchy 0.620 / 0.546 / 0.483 and Fox 0.859 /
  0.706 / 0.583 at 16 / 32 / 64 samples — the "1 + 2" column above. The eye check and the apps' sample counts stay open.

### 3. Solid mask per brick

Away from their origin, shadow and bounce rays only ask whether a voxel is solid, but read the mask, the offset and the
attribute to find out. The prototype stores a second 512-bit mask of solid voxels per brick (record 48 words instead of 32)
and reads the attribute only at a hit. Images are identical, byte for byte.

| Scene (1440², 64 samples) | Today | Prototype | Change |
|---|---|---|---|
| Benchy | 2524 ms | 2356 ms | −7 % |
| Fox | 4328 ms | 4158 ms | −4 % |
| Fox, close | 9765 ms | 9417 ms | −4 % |
| ReliefMark default | 586 ms | 597 ms | +2 % |
| ReliefMark close | 2981 ms | 3028 ms | +2 % |

- **Cost:** 64 bytes per brick. Add them to the memory estimate in `crates/voxel`.
- **Open:** find out why ReliefMark gets slower. Hidden features still need the old path.
- **Implemented:** `solid_masks` in the voxel crate (a test checks the bits against the attributes), 48-word records in
  `scene.rs`, and `solid_in` with a far-ray fast path in `volume.wgsl`. Images are byte for byte identical to the fast path
  disabled: all five bench scenes at 1440² and 64 samples match 100.00 % of pixels, mean ΔE 0.000. Timing in this
  repository, median of 5 runs, fast path on against off: fox 4384 against 4427 ms (−1 %), fox close −1 %, ReliefMark
  default unchanged, ReliefMark close 3180 against 3110 ms (+2 %) — the directions above, the speedups smaller than the
  prototype's. The estimate counts the extra 64 bytes per brick and the memory guard still downgrades under a tight budget.

### 4. Adaptive sampling — done

Some pixels are done long before others. 8 × 8 tiles — one workgroup — whose luminance has converged stop tracing while
noisy tiles keep going to the full sample count. Each pixel keeps its own sample count in the albedo buffer's fourth
component, so the filter's variance and the denoised/raw blend use the count each pixel really has; after a 16-sample
minimum a workgroup reduces the per-pixel luminance moments in shared memory and stops the tile when the standard error of
its mean luminance, `sqrt(variance / samples)`, is under `tol × max(mean, floor)` and at most a few pixels individually
exceed the tolerance. The low-discrepancy sequence runs on from each pixel's own position, so the prefix a stopped tile
traced stays equidistributed.

Mean ΔE against 2048 samples, 720², denoised as today, tolerance 0.03 (lower is better; GPU ms in brackets):

| Samples | Benchy uniform | Benchy adaptive | Fox uniform | Fox adaptive |
|---|---|---|---|---|
| 16 | 0.620 (210) | 0.620 (206) | 0.859 (353) | 0.859 (359) |
| 32 | 0.546 (410) | 0.549 (408) | 0.706 (687) | 0.706 (692) |
| 64 | 0.483 (818) | 0.491 (748) | 0.583 (1383) | 0.587 (1331) |
| 128 | 0.417 (1614) | 0.425 (1426) | 0.474 (2761) | 0.481 (2587) |
| 256 | 0.391 (3270) | 0.373 (2638) | 0.419 (5529) | 0.413 (4868) |
| 512 | 0.309 (5763) | 0.322 (4443) | 0.319 (10123) | 0.336 (8205) |

1440² stills (`bench`, medians): at 256 samples Benchy 9985 → 8037 ms (−20 %), fox 17323 → 14953 (−14 %), fox close
38972 → 36578 (−6 %); at 64 samples Benchy −7 %, fox −5 %, ReliefMark default −6 %. Below about 64 samples there is
nothing to save (no tile stops before the minimum), and close-ups, where few tiles converge, pay the check: 2 to 5 %
slower at low spp.

Tolerance trade-off at 256 samples (720²): 0.015 saves 4 to 9 % with the ΔE unchanged; 0.03 (the default) saves 12 to 19 %
with the ΔE unchanged; 0.06 saves 34 to 36 % but fox's mean ΔE rises 0.419 → 0.460 and its worst pixel 7 → 22; 0.10 saves
about 64 % and the image is visibly noisier. 0.03 is the knee.

- **Bias:** the blend trusts the filter more at low counts, so stopped tiles end up about 98 % filtered while tiles that
  kept tracing are 74 % raw; fox's worst single pixel against the raw reference rises 5.7 → 19.8 at 512 samples, but the
  block-average bias stays inside the A8 limit (the GPU test checks adaptive at 32 and 64 samples, limit 0.75) and the
  images show no artefacts by eye. Uniform renders are unchanged except for about 50 pixels per image one level off —
  compiler float variation from the restructured shader, the same signature as the workbench change in `DECISIONS.md`.
- **Opt-in:** `Still.adaptive`, off by default in the engine; both apps turn it on (LayerLens: an ADAPTIVE toggle in the
  OUTPUT section and `--no-adaptive` on the CLI, stored in `.lens` files; ReliefMark: always), and the viewport uses it
  whenever a sample is not split into row slices. The apps can still lower their sample counts (item 2) on top. Knobs for
  a run: `LAYERLENS_ADAPT_MIN/TOL/FLOOR/BAD` (16 / 0.03 / 0.03 / 8).
- **Where:** the tile check, the per-pixel counts and the sequence position in `trace.wgsl`; the per-pixel count in
  `denoise.wgsl` (`npix`); `Job.adaptive` and the knobs in `viewport.rs`; the option in `lib.rs`.
- **Open:** an indirect dispatch of the unfinished tiles (finished ones still launch and reduce, about 1 % of a 64-sample
  still); the per-pixel tolerance guard never fired on the bench scenes — every pixel of a stopped tile was inside
  tolerance — it is kept for scenes where a few high-variance pixels hide in a quiet tile.

### 5. 16-bit floats in the shader

Register spills decided the last round of tuning. Colours, weights and roughness could be `f16`, which halves their
registers. wgpu 30 offers `SHADER_F16` on Metal. Positions and distances must stay `f32`. It is optional per device, so it
needs a second shader variant. Try it on `Surf` and the path weight first, and check the spills in Instruments.

### 6. Split the tracer into stages

Camera rays, shading, shadow rays and bounces would be separate passes with ray queues, so a traversal no longer carries the
shading state and similar work runs together. It costs memory traffic for the queues, and the two related attempts in
`DECISIONS.md` (surfaces in their own loop, starting the next sample early) did not help. Prototype shadow rays alone first.

### 7. Hardware ray tracing

wgpu 30 has `EXPERIMENTAL_RAY_QUERY` on Metal, and its Metal backend accepts bounding boxes, so bricks could be boxes in an
acceleration structure with the voxel walk inside. The M3 has the hardware. Against it: the API is experimental and the GPU
must call back into the shader for every brick. It may pay off more on NVIDIA, which is unmeasured.

## Loading

For the fox, parsing takes 213 ms, voxelising 846 ms and creating the scene 84 ms (one run each). Rasterising layers and
building slabs already run in parallel; joining the slabs into one volume in `build_at` does not. Profile before changing it.

## Not worth trying

- **Other workgroup widths** (measured): 4 × 8 makes no difference to stills, 16 × 8 is 2 to 5 % slower.
- **A faster filter:** it takes about 10 ms per still.
- **Overlapping batches:** for the fox, waiting and readback are about 20 ms of 4350 ms.

## Checking a change

`bench --save DIR` before, `bench --compare DIR` after, on wall power. For changes to sampling or filtering, use
`denoise_quality fox --ref 2048 --spp 16,32,64` as well, because `bench` cannot tell less noise from different noise.
`denoise_quality` prints denoised results only.
