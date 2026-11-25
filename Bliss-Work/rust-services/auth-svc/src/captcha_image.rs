//! CAPTCHA rendering pipeline: a plaintext value in, distorted PNG bytes out (port of `routes/captcha_image.py`).
//!
//! WHAT MAKES IT HARD FOR A MACHINE (unchanged from legacy): the image is a randomized pipeline, not one fixed look. One
//! of eight background/interference STYLES is chosen per call and, inside it, line counts and angles, curve amplitude, dot
//! density, grid spacing, the background split, per-character rotation / baseline offset / spacing / colour / width /
//! slant / ripple and the global ripple are all re-randomized independently.
//!
//! WHAT STAYS EASY FOR A PERSON (unchanged from legacy): one legible font (DejaVu Sans Bold, bundled UNMODIFIED in
//! `assets/fonts`, licence beside it) at one size per image, one shared baseline, NO per-character height change (the answer
//! is case-sensitive: "c or C" is read from size next to neighbours; descenders hang below the baseline), glyphs laid out by
//! real ink width with a guaranteed gap, rotation within +-8 degrees, a 1-2 px global ripple, interference drawn BEHIND the
//! glyphs, and two connector curves behind the word so "cut at the empty columns" finds one blob, not six pieces.
//!
//! COSMETIC vs SECURITY-RELEVANT: every random draw in this module is cosmetic (which style, where a line goes, how a glyph
//! is rotated). The ANSWER is chosen by [`crate::captcha::generate_value`] from the OS CSPRNG before `render` is called;
//! this module never sees a seed that decides a character. A predictable [`Rng`] here would make the picture predictable,
//! never the answer. The plaintext is never logged or returned.
//!
//! DIFFERENCES FROM THE PILLOW ORIGINAL (pixels cannot be identical: every draw is random): bilinear instead of bicubic
//! resampling, a square "pen" for 1-3 px lines instead of Pillow's, and FreeType-via-`ab_glyph` coverage anti-aliasing. The
//! contract that matters to clients is unchanged: a 300x90 RGB PNG, rendered at that aspect ratio.
//!
//! STATUS: compiled and unit-tested (PNG validity, determinism per seed, variation across seeds, legibility sanity). Not
//! yet compared against a human reader or an OCR baseline; that review is part of the release checklist.

use std::f32::consts::TAU;
use std::io::Write as _;

use ab_glyph::{Font, FontRef, PxScale, point};

pub const WIDTH: usize = 300;
pub const HEIGHT: usize = 90;
const MARGIN: i32 = 14;
const FONT_SIZE: i32 = 44;
const MIN_FONT_SIZE: i32 = 34;
const GAP_RANGE: (i32, i32) = (9, 14);
const MAX_ROTATION: f32 = 8.0;
const BASELINE_Y: i32 = 62;
const BASELINE_JITTER: i32 = 2;
const GLYPH_PAD: i32 = 14;
const WIDTH_SCALE: (f32, f32) = (0.9, 1.1);
const SHEAR: (f32, f32) = (-0.18, 0.18);
const GLYPH_RIPPLE: (f32, f32) = (1.0, 2.5);

static FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/DejaVuSans-Bold.ttf");

type Rgb = [u8; 3];

// ── Cosmetic randomness ───────────────────────────────────────────────────────────────────────────────────────────────

/// SplitMix64. Cosmetic only (see the module docs); seedable so tests are deterministic.
pub struct Rng(u64);

impl Rng {
    pub fn seeded(seed: u64) -> Self {
        Self(seed)
    }

    /// Seeded from the OS, with a clock fallback (the picture, not the answer, depends on this).
    pub fn from_os() -> Self {
        let seed = crate::tokens::random_bytes::<8>()
            .map(u64::from_le_bytes)
            .unwrap_or_else(|_| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0x9E37_79B9_7F4A_7C15, |d| d.as_nanos() as u64)
            });
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `[0, 1)`.
    fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// `random.uniform(lo, hi)`.
    fn uniform(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }

    /// `random.randint(lo, hi)`, inclusive.
    fn int(&mut self, lo: i32, hi: i32) -> i32 {
        if hi <= lo {
            return lo;
        }
        lo + (self.next_u64() % (hi - lo + 1) as u64) as i32
    }

    fn chance(&mut self, p: f32) -> bool {
        self.unit() < p
    }

    fn rgb(&mut self, lo: i32, hi: i32) -> Rgb {
        [
            self.int(lo, hi) as u8,
            self.int(lo, hi) as u8,
            self.int(lo, hi) as u8,
        ]
    }
}

// ── Opaque RGB canvas ─────────────────────────────────────────────────────────────────────────────────────────────────

struct Canvas {
    px: Vec<Rgb>,
}

impl Canvas {
    fn filled(color: Rgb) -> Self {
        Self {
            px: vec![color; WIDTH * HEIGHT],
        }
    }

    fn set(&mut self, x: i32, y: i32, c: Rgb) {
        if (0..WIDTH as i32).contains(&x) && (0..HEIGHT as i32).contains(&y) {
            self.px[y as usize * WIDTH + x as usize] = c;
        }
    }

    fn rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: Rgb) {
        for y in y0.max(0)..=y1.min(HEIGHT as i32 - 1) {
            for x in x0.max(0)..=x1.min(WIDTH as i32 - 1) {
                self.set(x, y, c);
            }
        }
    }

    /// A square pen `width` px across, centred on `(x, y)`.
    fn stamp(&mut self, x: f32, y: f32, width: i32, c: Rgb) {
        let (cx, cy) = (x.round() as i32, y.round() as i32);
        let lo = -((width - 1) / 2);
        let hi = width / 2;
        for dy in lo..=hi {
            for dx in lo..=hi {
                self.set(cx + dx, cy + dy, c);
            }
        }
    }

    fn line(&mut self, a: (f32, f32), b: (f32, f32), width: i32, c: Rgb) {
        let steps = (b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil().max(1.0) as i32;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            self.stamp(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, width, c);
        }
    }

    fn polyline(&mut self, points: &[(f32, f32)], width: i32, c: Rgb) {
        for pair in points.windows(2) {
            self.line(pair[0], pair[1], width, c);
        }
    }
}

// ── Styles and background-layer interference ──────────────────────────────────────────────────────────────────────────

const STYLES: [&str; 8] = [
    "NOISE",
    "LINES",
    "CURVES",
    "GRID",
    "DOTS",
    "WAVE",
    "DISTORTION",
    "MIXED",
];

fn light_color(rng: &mut Rng) -> Rgb {
    rng.rgb(215, 248)
}

fn background(style: &str, rng: &mut Rng) -> Canvas {
    let mut canvas = Canvas::filled(light_color(rng));
    // A split (two-tone) background on about a third of renders, always for MIXED.
    if style == "MIXED" || rng.chance(0.35) {
        let color2 = light_color(rng);
        if rng.chance(0.5) {
            let split = rng.int(WIDTH as i32 / 3, WIDTH as i32 * 2 / 3);
            canvas.rect(split, 0, WIDTH as i32, HEIGHT as i32, color2);
        } else {
            let split = rng.int(HEIGHT as i32 / 3, HEIGHT as i32 * 2 / 3);
            canvas.rect(0, split, WIDTH as i32, HEIGHT as i32, color2);
        }
    }
    canvas
}

fn noise_dots(c: &mut Canvas, rng: &mut Rng, density: (i32, i32)) {
    for _ in 0..rng.int(density.0, density.1) {
        let (x, y) = (rng.int(0, WIDTH as i32 - 1), rng.int(0, HEIGHT as i32 - 1));
        let color = rng.rgb(165, 210);
        c.set(x, y, color);
    }
}

fn straight_lines(c: &mut Canvas, rng: &mut Rng, count: (i32, i32)) {
    for _ in 0..rng.int(count.0, count.1) {
        let a = (
            rng.int(0, WIDTH as i32) as f32,
            rng.int(0, HEIGHT as i32) as f32,
        );
        let b = (
            rng.int(0, WIDTH as i32) as f32,
            rng.int(0, HEIGHT as i32) as f32,
        );
        let (color, width) = (rng.rgb(135, 195), rng.int(1, 2));
        c.line(a, b, width, color);
    }
}

fn curved_lines(c: &mut Canvas, rng: &mut Rng, count: (i32, i32)) {
    for _ in 0..rng.int(count.0, count.1) {
        let (x1, y1) = (
            rng.int(0, WIDTH as i32 / 4) as f32,
            rng.int(0, HEIGHT as i32) as f32,
        );
        let (x2, y2) = (
            rng.int(WIDTH as i32 * 3 / 4, WIDTH as i32) as f32,
            rng.int(0, HEIGHT as i32) as f32,
        );
        let (amp, freq, phase) = (
            rng.uniform(5.0, 18.0),
            rng.uniform(1.0, 3.0),
            rng.uniform(0.0, TAU),
        );
        let steps = 24;
        let points: Vec<(f32, f32)> = (0..=steps)
            .map(|i| {
                let t = i as f32 / steps as f32;
                (
                    x1 + (x2 - x1) * t,
                    y1 + (y2 - y1) * t + amp * (freq * t * TAU + phase).sin(),
                )
            })
            .collect();
        let (color, width) = (rng.rgb(135, 195), rng.int(1, 2));
        c.polyline(&points, width, color);
    }
}

fn grid(c: &mut Canvas, rng: &mut Rng) {
    let spacing = rng.int(18, 30);
    let color = rng.rgb(190, 225);
    let mut x = rng.int(0, spacing);
    while x < WIDTH as i32 {
        c.line((x as f32, 0.0), (x as f32, HEIGHT as f32), 1, color);
        x += spacing;
    }
    let mut y = rng.int(0, spacing);
    while y < HEIGHT as i32 {
        c.line((0.0, y as f32), (WIDTH as f32, y as f32), 1, color);
        y += spacing;
    }
}

fn dotted_pattern(c: &mut Canvas, rng: &mut Rng) {
    let spacing = rng.int(8, 14);
    let color = rng.rgb(170, 210);
    let mut x = 0;
    while x < WIDTH as i32 {
        let mut y = 0;
        while y < HEIGHT as i32 {
            if rng.chance(0.5) {
                c.stamp(x as f32, y as f32, 3, color);
            }
            y += spacing;
        }
        x += spacing;
    }
}

fn wave_lines(c: &mut Canvas, rng: &mut Rng, count: (i32, i32)) {
    for _ in 0..rng.int(count.0, count.1) {
        let (amp, freq, phase) = (
            rng.uniform(6.0, 16.0),
            rng.uniform(1.5, 4.0),
            rng.uniform(0.0, TAU),
        );
        let y0 = rng.int(10, HEIGHT as i32 - 10) as f32;
        let points: Vec<(f32, f32)> = (0..WIDTH as i32)
            .step_by(4)
            .map(|x| {
                (
                    x as f32,
                    y0 + amp * (freq * (x as f32 / WIDTH as f32) * TAU + phase).sin(),
                )
            })
            .collect();
        let color = rng.rgb(135, 195);
        c.polyline(&points, 1, color);
    }
}

fn arcs(c: &mut Canvas, rng: &mut Rng, count: (i32, i32)) {
    for _ in 0..rng.int(count.0, count.1) {
        let (x0, y0) = (
            rng.int(-40, WIDTH as i32 - 40) as f32,
            rng.int(-40, HEIGHT as i32 - 20) as f32,
        );
        let (w, h) = (rng.int(60, 140) as f32, rng.int(40, 100) as f32);
        let start = rng.int(0, 360) as f32;
        let sweep = rng.int(60, 180) as f32;
        let (color, width) = (rng.rgb(135, 195), rng.int(1, 2));
        let steps = 40;
        let points: Vec<(f32, f32)> = (0..=steps)
            .map(|i| {
                let angle = (start + sweep * i as f32 / steps as f32).to_radians();
                (
                    x0 + w / 2.0 + w / 2.0 * angle.cos(),
                    y0 + h / 2.0 + h / 2.0 * angle.sin(),
                )
            })
            .collect();
        c.polyline(&points, width, color);
    }
}

/// One of the seven techniques by index, with its default ranges (what MIXED samples from).
fn technique(c: &mut Canvas, rng: &mut Rng, index: usize) {
    match index {
        0 => noise_dots(c, rng, (60, 140)),
        1 => straight_lines(c, rng, (3, 7)),
        2 => curved_lines(c, rng, (2, 5)),
        3 => grid(c, rng),
        4 => dotted_pattern(c, rng),
        5 => wave_lines(c, rng, (2, 4)),
        _ => arcs(c, rng, (1, 3)),
    }
}

fn background_interference(c: &mut Canvas, rng: &mut Rng, style: &str) {
    match style {
        "MIXED" => {
            // `random.sample(techniques, k=2)`: two distinct techniques.
            let first = rng.int(0, 6) as usize;
            let mut second = rng.int(0, 5) as usize;
            if second >= first {
                second += 1;
            }
            technique(c, rng, first);
            technique(c, rng, second);
        }
        "NOISE" => noise_dots(c, rng, (80, 140)),
        "LINES" => straight_lines(c, rng, (3, 5)),
        "CURVES" => {
            curved_lines(c, rng, (2, 3));
            arcs(c, rng, (1, 1));
        }
        "GRID" => grid(c, rng),
        "DOTS" => dotted_pattern(c, rng),
        "WAVE" => wave_lines(c, rng, (2, 3)),
        _ => {
            // DISTORTION
            noise_dots(c, rng, (30, 70));
            straight_lines(c, rng, (2, 3));
        }
    }
    // A light dusting of dots regardless of style.
    noise_dots(c, rng, (15, 35));
}

// ── Characters ────────────────────────────────────────────────────────────────────────────────────────────────────────

/// Independently randomized per character: mostly dark grey, occasionally one tinted channel; never light.
fn readable_dark_color(rng: &mut Rng) -> Rgb {
    if rng.chance(0.25) {
        let mut base = [
            rng.int(15, 70) as u8,
            rng.int(15, 70) as u8,
            rng.int(15, 70) as u8,
        ];
        let channel = rng.int(0, 2) as usize;
        base[channel] = rng.int(70, 130) as u8;
        return base;
    }
    let v = rng.int(15, 75) as u8;
    [v, v, v]
}

struct Layout {
    sizes: Vec<i32>,
    scales: Vec<f32>,
    gaps: Vec<i32>,
    /// Unscaled ink box `(left, right)` per character, baseline origin.
    ink: Vec<(i32, i32)>,
    total: i32,
}

fn font() -> Option<FontRef<'static>> {
    FontRef::try_from_slice(FONT_BYTES).ok()
}

/// `(left, right)` of the glyph's ink at `size`, relative to its origin, like `getbbox(ch, anchor="ls")`.
fn ink_extent(font: &FontRef<'_>, ch: char, size: i32) -> (i32, i32) {
    let scale = font
        .pt_to_px_scale(size as f32)
        .unwrap_or(PxScale::from(size as f32));
    let glyph = font
        .glyph_id(ch)
        .with_scale_and_position(scale, point(0.0, 0.0));
    font.outline_glyph(glyph).map_or((0, 0), |g| {
        let b = g.px_bounds();
        (b.min.x.floor() as i32, b.max.x.ceil() as i32)
    })
}

fn fit_layout(font: &FontRef<'_>, value: &[char], rng: &mut Rng) -> Layout {
    let mut gaps: Vec<i32> = value
        .iter()
        .skip(1)
        .map(|_| rng.int(GAP_RANGE.0, GAP_RANGE.1))
        .collect();
    let scales: Vec<f32> = value
        .iter()
        .map(|_| rng.uniform(WIDTH_SCALE.0, WIDTH_SCALE.1))
        .collect();
    // +-1 px of size: not enough to blur the case cue.
    let jitter: Vec<i32> = value.iter().map(|_| rng.int(-1, 1)).collect();
    let mut base = FONT_SIZE;
    loop {
        let sizes: Vec<i32> = jitter.iter().map(|j| base + j).collect();
        let ink: Vec<(i32, i32)> = value
            .iter()
            .zip(&sizes)
            .map(|(ch, sz)| ink_extent(font, *ch, *sz))
            .collect();
        let width: f32 = ink
            .iter()
            .zip(&scales)
            .map(|((l, r), sx)| (r - l) as f32 * sx)
            .sum();
        let total = (width + gaps.iter().sum::<i32>() as f32).round() as i32;
        if total <= WIDTH as i32 - 2 * MARGIN {
            return Layout {
                sizes,
                scales,
                gaps,
                ink,
                total,
            };
        }
        if base <= MIN_FONT_SIZE {
            // Smallest type and still too wide: spend the random slack in the gaps.
            gaps = vec![GAP_RANGE.0; gaps.len()];
            let total = (width + gaps.iter().sum::<i32>() as f32).round() as i32;
            return Layout {
                sizes,
                scales,
                gaps,
                ink,
                total,
            };
        }
        base -= 2;
    }
}

// ── Premultiplied RGBA layer (one glyph, or the whole image for the warp) ────────────────────────────────────────────

struct Layer {
    w: usize,
    h: usize,
    /// Premultiplied, 0..255 colour and 0..1 alpha.
    px: Vec<[f32; 4]>,
}

impl Layer {
    fn transparent(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            px: vec![[0.0; 4]; w * h],
        }
    }

    fn get(&self, x: i32, y: i32) -> [f32; 4] {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            [0.0; 4]
        } else {
            self.px[y as usize * self.w + x as usize]
        }
    }

    /// Bilinear sample; integer coordinates are pixel centres; outside the layer is transparent.
    fn sample(&self, x: f32, y: f32) -> [f32; 4] {
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (ix, iy) = (x0 as i32, y0 as i32);
        let (a, b, c, d) = (
            self.get(ix, iy),
            self.get(ix + 1, iy),
            self.get(ix, iy + 1),
            self.get(ix + 1, iy + 1),
        );
        let mut out = [0.0; 4];
        for k in 0..4 {
            let top = a[k] * (1.0 - fx) + b[k] * fx;
            let bottom = c[k] * (1.0 - fx) + d[k] * fx;
            out[k] = top * (1.0 - fy) + bottom * fy;
        }
        out
    }

    /// Output pixel `(x, y)` is read from `map(x, y)` in this layer.
    fn remap(&self, map: impl Fn(f32, f32) -> (f32, f32)) -> Layer {
        let mut out = Layer::transparent(self.w, self.h);
        for y in 0..self.h {
            for x in 0..self.w {
                let (sx, sy) = map(x as f32, y as f32);
                out.px[y * self.w + x] = self.sample(sx, sy);
            }
        }
        out
    }

    /// A horizontal sine ripple: each row is shifted sideways by a row-dependent SUB-PIXEL amount (bilinear), so curves
    /// stay smooth. What the shift uncovers at the edges is transparent, never a stripe of the wrong colour.
    fn ripple(&self, amplitude: f32, period: f32, rng: &mut Rng) -> Layer {
        let phase = rng.uniform(0.0, TAU);
        self.remap(|x, y| (x - amplitude * (TAU * y / period + phase).sin(), y))
    }
}

fn draw_characters(
    canvas: &mut Canvas,
    font: &FontRef<'_>,
    value: &[char],
    layout: &Layout,
    x0: f32,
    rng: &mut Rng,
) {
    let mut x = x0;
    for (i, ch) in value.iter().enumerate() {
        let (left, right) = layout.ink[i];
        let sx = layout.scales[i];
        let ink_w = right - left;
        let layer_w = (ink_w as f32 * WIDTH_SCALE.1) as i32 + 2 * GLYPH_PAD;
        let mut glyph = Layer::transparent(layer_w as usize, HEIGHT);
        let color = readable_dark_color(rng);
        // Every glyph is drawn on the SAME baseline, whatever its height.
        let scale = font
            .pt_to_px_scale(layout.sizes[i] as f32)
            .unwrap_or(PxScale::from(layout.sizes[i] as f32));
        let origin = point(
            (layer_w - ink_w) as f32 / 2.0 - left as f32,
            BASELINE_Y as f32,
        );
        if let Some(outlined) =
            font.outline_glyph(font.glyph_id(*ch).with_scale_and_position(scale, origin))
        {
            let bounds = outlined.px_bounds();
            outlined.draw(|gx, gy, coverage| {
                let (px, py) = (
                    bounds.min.x as i32 + gx as i32,
                    bounds.min.y as i32 + gy as i32,
                );
                if px >= 0 && py >= 0 && px < layer_w && py < HEIGHT as i32 {
                    let a = coverage.clamp(0.0, 1.0);
                    glyph.px[py as usize * layer_w as usize + px as usize] = [
                        color[0] as f32 * a,
                        color[1] as f32 * a,
                        color[2] as f32 * a,
                        a,
                    ];
                }
            });
        }
        // Width scale about the glyph's centre plus a slant about the baseline (inverse map: output -> input).
        let (cx, shear) = (layer_w as f32 / 2.0, rng.uniform(SHEAR.0, SHEAR.1));
        let baseline = BASELINE_Y as f32;
        glyph = glyph.remap(|x, y| ((x - cx) / sx + cx + shear * (y - baseline), y));
        // Each letter gets its OWN ripple, so no two letters are bent alike.
        let (amplitude, period) = (
            rng.uniform(GLYPH_RIPPLE.0, GLYPH_RIPPLE.1),
            rng.uniform(24.0, 40.0),
        );
        glyph = glyph.ripple(amplitude, period, rng);
        // Rotation about the layer centre.
        let angle = rng.uniform(-MAX_ROTATION, MAX_ROTATION).to_radians();
        let (sin, cos) = angle.sin_cos();
        let (rx, ry) = (glyph.w as f32 / 2.0, glyph.h as f32 / 2.0);
        glyph = glyph.remap(|x, y| {
            let (dx, dy) = (x - rx, y - ry);
            (rx + dx * cos - dy * sin, ry + dx * sin + dy * cos)
        });
        let dy = rng.int(-BASELINE_JITTER, BASELINE_JITTER);
        let scaled_w = ink_w as f32 * sx;
        let ox = (x + scaled_w / 2.0 - layer_w as f32 / 2.0).round() as i32;
        composite_over(canvas, &glyph, ox, dy);
        x += scaled_w + layout.gaps.get(i).copied().unwrap_or(0) as f32;
    }
}

/// Alpha-composite a premultiplied layer onto the opaque canvas at `(ox, oy)`.
fn composite_over(canvas: &mut Canvas, layer: &Layer, ox: i32, oy: i32) {
    for ly in 0..layer.h as i32 {
        for lx in 0..layer.w as i32 {
            let p = layer.px[ly as usize * layer.w + lx as usize];
            if p[3] <= 0.0 {
                continue;
            }
            let (cx, cy) = (ox + lx, oy + ly);
            if cx < 0 || cy < 0 || cx >= WIDTH as i32 || cy >= HEIGHT as i32 {
                continue;
            }
            let dst = &mut canvas.px[cy as usize * WIDTH + cx as usize];
            for k in 0..3 {
                dst[k] = (p[k] + dst[k] as f32 * (1.0 - p[3]))
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
        }
    }
}

// ── Connector curves (drawn BEHIND the characters) ────────────────────────────────────────────────────────────────────

/// Two curves running the whole width of the word so it is one connected blob of ink: a dark 3 px one hugging the
/// baseline (an underline, hidden behind round letters) and a thin one in the text band. Never through the letters' middle.
fn connector_curves(canvas: &mut Canvas, rng: &mut Rng, left: f32, right: f32) {
    let span = (right - left).max(1.0);
    let thick_y = (BASELINE_Y - rng.int(2, 5)) as f32;
    let thin_y = rng.int(BASELINE_Y - 28, BASELINE_Y - 8) as f32;
    let curves = [
        (3, rng.int(60, 85), thick_y, rng.uniform(1.5, 3.5)),
        (
            rng.int(1, 2),
            rng.int(60, 105),
            thin_y,
            rng.uniform(3.0, 8.0),
        ),
    ];
    for (width, shade, y0, amp) in curves {
        let (freq, phase) = (rng.uniform(0.8, 1.8), rng.uniform(0.0, TAU));
        let points: Vec<(f32, f32)> = ((left as i32 - 6)..(right as i32 + 7))
            .step_by(2)
            .map(|x| {
                (
                    x as f32,
                    y0 + amp * (freq * ((x as f32 - left) / span) * TAU + phase).sin(),
                )
            })
            .collect();
        let shade = shade as u8;
        canvas.polyline(&points, width, [shade, shade, shade]);
    }
}

/// A gentle ripple across the whole composited image; uncovered edges take the top-left pixel's colour.
fn warp(canvas: &Canvas, rng: &mut Rng) -> Canvas {
    let fill = canvas.px[0];
    let mut layer = Layer::transparent(WIDTH, HEIGHT);
    for (dst, src) in layer.px.iter_mut().zip(&canvas.px) {
        *dst = [src[0] as f32, src[1] as f32, src[2] as f32, 1.0];
    }
    let (amplitude, period) = (rng.uniform(1.0, 2.0), rng.uniform(28.0, 48.0));
    let rippled = layer.ripple(amplitude, period, rng);
    let mut out = Canvas::filled(fill);
    composite_over(&mut out, &rippled, 0, 0);
    out
}

// ── PNG ───────────────────────────────────────────────────────────────────────────────────────────────────────────────

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = crc32fast::Hasher::new();
    crc.update(kind);
    crc.update(data);
    out.extend_from_slice(&crc.finalize().to_be_bytes());
}

/// 8-bit RGB, no interlace, filter 0. `None` only if the deflate stream cannot be written (it writes to memory).
pub fn encode_png(canvas_px: &[Rgb], width: usize, height: usize) -> Option<Vec<u8>> {
    let mut raw = Vec::with_capacity(height * (1 + width * 3));
    for row in canvas_px.chunks(width) {
        raw.push(0);
        for p in row {
            raw.extend_from_slice(p);
        }
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&raw).ok()?;
    let compressed = z.finish().ok()?;
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    png_chunk(&mut out, b"IHDR", &ihdr);
    png_chunk(&mut out, b"IDAT", &compressed);
    png_chunk(&mut out, b"IEND", &[]);
    Some(out)
}

/// PNG bytes for `value` in a randomly chosen style with independently randomized parameters. `None` only if the bundled
/// font cannot be parsed or the PNG cannot be written (both are bugs, not input errors).
pub fn render(value: &str, rng: &mut Rng) -> Option<Vec<u8>> {
    let font = font()?;
    let chars: Vec<char> = value.chars().collect();
    let style = STYLES[rng.int(0, STYLES.len() as i32 - 1) as usize];
    let mut canvas = background(style, rng);
    background_interference(&mut canvas, rng, style);
    let layout = fit_layout(&font, &chars, rng);
    let x0 = (WIDTH as i32 - layout.total) as f32 / 2.0 + rng.uniform(-4.0, 4.0);
    connector_curves(&mut canvas, rng, x0, x0 + layout.total as f32);
    draw_characters(&mut canvas, &font, &chars, &layout, x0, rng);
    let canvas = warp(&canvas, rng);
    encode_png(&canvas.px, WIDTH, HEIGHT)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Independent PNG reader: checks the signature, every chunk CRC, IHDR, and inflates the pixels.
    fn decode(png: &[u8]) -> (u32, u32, Vec<u8>) {
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        let (mut pos, mut idat, mut dims) = (8, Vec::new(), (0, 0));
        let mut kinds = Vec::new();
        while pos < png.len() {
            let len =
                u32::from_be_bytes([png[pos], png[pos + 1], png[pos + 2], png[pos + 3]]) as usize;
            let kind = &png[pos + 4..pos + 8];
            let data = &png[pos + 8..pos + 8 + len];
            let crc = u32::from_be_bytes([
                png[pos + 8 + len],
                png[pos + 9 + len],
                png[pos + 10 + len],
                png[pos + 11 + len],
            ]);
            let mut h = crc32fast::Hasher::new();
            h.update(kind);
            h.update(data);
            assert_eq!(
                h.finalize(),
                crc,
                "crc of {}",
                String::from_utf8_lossy(kind)
            );
            kinds.push(String::from_utf8_lossy(kind).into_owned());
            match kind {
                b"IHDR" => {
                    dims = (
                        u32::from_be_bytes([data[0], data[1], data[2], data[3]]),
                        u32::from_be_bytes([data[4], data[5], data[6], data[7]]),
                    );
                    assert_eq!(&data[8..], &[8, 2, 0, 0, 0], "8-bit RGB, no interlace");
                }
                b"IDAT" => idat.extend_from_slice(data),
                _ => {}
            }
            pos += 12 + len;
        }
        assert_eq!(kinds, ["IHDR", "IDAT", "IEND"]);
        let mut raw = Vec::new();
        std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(&idat[..]), &mut raw)
            .expect("valid zlib stream");
        (dims.0, dims.1, raw)
    }

    #[test]
    fn output_is_a_valid_300x90_rgb_png() {
        let png = render("Ab34dE", &mut Rng::seeded(1)).expect("renders");
        let (w, h, raw) = decode(&png);
        assert_eq!((w as usize, h as usize), (WIDTH, HEIGHT));
        assert_eq!(raw.len(), HEIGHT * (1 + WIDTH * 3));
        assert!(
            raw.chunks(1 + WIDTH * 3).all(|row| row[0] == 0),
            "filter type 0 on every row"
        );
    }

    #[test]
    fn same_seed_same_picture_different_seed_different_picture() {
        let a = render("Ab34dE", &mut Rng::seeded(7)).expect("a");
        let b = render("Ab34dE", &mut Rng::seeded(7)).expect("b");
        let c = render("Ab34dE", &mut Rng::seeded(8)).expect("c");
        assert_eq!(a, b);
        assert_ne!(a, c, "the pipeline is randomized per call");
    }

    #[test]
    fn every_style_is_reachable_and_renders() {
        let mut seen = std::collections::HashSet::new();
        for seed in 0..64 {
            let mut rng = Rng::seeded(seed);
            seen.insert(STYLES[rng.int(0, STYLES.len() as i32 - 1) as usize]);
            assert!(render("qPy349", &mut Rng::seeded(seed)).is_some());
        }
        assert_eq!(
            seen.len(),
            STYLES.len(),
            "all styles occur across seeds: {seen:?}"
        );
    }

    #[test]
    fn text_is_dark_and_present_not_a_blank_or_unreadable_image() {
        // The glyph colours are <= 130 per channel; the background is >= 215 and interference >= 135. So a legible word
        // leaves a real quantity of DARK pixels (< 100) in the text band, and almost none outside it.
        for seed in 0..16 {
            let png = render("MmGgBb", &mut Rng::seeded(seed)).expect("renders");
            let (_, _, raw) = decode(&png);
            let dark = |y: usize| -> usize {
                raw[y * (1 + WIDTH * 3) + 1..(y + 1) * (1 + WIDTH * 3)]
                    .chunks(3)
                    .filter(|p| p.iter().all(|c| *c < 100))
                    .count()
            };
            let band: usize = (30..70).map(dark).sum();
            let top: usize = (0..8).map(dark).sum();
            assert!(
                band > 1200,
                "seed {seed}: only {band} dark pixels in the text band"
            );
            assert!(
                top < 120,
                "seed {seed}: {top} dark pixels in the top margin (text must be centred)"
            );
        }
    }

    #[test]
    fn wide_strings_shrink_to_fit_without_leaving_the_canvas() {
        let font = font().expect("font parses");
        let value: Vec<char> = "MMMMMM".chars().collect();
        let layout = fit_layout(&font, &value, &mut Rng::seeded(3));
        assert!(
            layout.total <= WIDTH as i32 - 2 * MARGIN + 2,
            "total {}",
            layout.total
        );
        assert!(layout.sizes.iter().all(|s| *s >= MIN_FONT_SIZE - 1));
        assert!(render("MMMMMM", &mut Rng::seeded(3)).is_some());
    }

    #[test]
    fn the_bundled_font_has_every_alphabet_glyph() {
        let font = font().expect("font parses");
        for ch in crate::captcha::alphabet() {
            let (l, r) = ink_extent(&font, ch, FONT_SIZE);
            assert!(r > l, "{ch} has no ink");
        }
    }

    #[test]
    fn case_cue_is_preserved_lowercase_is_shorter_than_uppercase() {
        // The answer is case-sensitive; height is the cue and must never be randomized away.
        let font = font().expect("font parses");
        let height = |ch: char| {
            let scale = font.pt_to_px_scale(FONT_SIZE as f32).expect("scale");
            let g = font
                .outline_glyph(
                    font.glyph_id(ch)
                        .with_scale_and_position(scale, point(0.0, 0.0)),
                )
                .expect("glyph");
            let b = g.px_bounds();
            b.max.y - b.min.y
        };
        assert!(
            height('m') < height('M') * 0.85,
            "m {} vs M {}",
            height('m'),
            height('M')
        );
        assert!(height('n') < height('N') * 0.85);
    }

    /// Developer utility, not a check: `CAPTCHA_DUMP_DIR=/some/dir cargo test -p auth-svc dump_samples -- --ignored` writes a
    /// handful of sample images so a human can judge legibility (the release checklist asks for this review).
    #[test]
    #[ignore = "writes files; run by hand with CAPTCHA_DUMP_DIR set"]
    fn dump_samples() {
        let Ok(dir) = std::env::var("CAPTCHA_DUMP_DIR") else {
            return;
        };
        for (n, value) in ["Ab34dE", "MmGgBb", "qPy349", "UuYy8h", "Rt6Nf9", "pQ3dAe"]
            .iter()
            .enumerate()
        {
            let png = render(value, &mut Rng::seeded(100 + n as u64)).expect("renders");
            std::fs::write(format!("{dir}/sample-{n}-{value}.png"), png).expect("write");
        }
    }
}
