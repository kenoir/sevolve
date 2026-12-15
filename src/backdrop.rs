//! A soft, slowly drifting background: a dark gradient, a few large muted glows and faint
//! specks of dust, under a vignette. Everything is low contrast so the tree stays in front.

use macroquad::prelude::*;

use crate::util::with_alpha;

pub struct Backdrop {
    glow: Texture2D,
    vignette: Texture2D,
    gradient: Texture2D,
    /// Fine static grain: dithers the dark gradients so video encoding doesn't band them.
    grain: Texture2D,
    dust: Vec<(Vec2, f32, f32)>, // position (0..1), size, twinkle phase
}

/// Large muted glows: colour, base position (fractions of the view), size (of view width),
/// drift period in seconds, opacity.
const GLOWS: &[(Color, Vec2, f32, f32, f32)] = &[
    (Color::new(0.20, 0.30, 0.65, 1.0), Vec2::new(0.25, 0.30), 1.1, 140.0, 0.13),
    (Color::new(0.45, 0.25, 0.60, 1.0), Vec2::new(0.78, 0.65), 1.0, 170.0, 0.10),
    (Color::new(0.15, 0.50, 0.55, 1.0), Vec2::new(0.60, 0.20), 0.8, 110.0, 0.07),
    (Color::new(0.30, 0.20, 0.45, 1.0), Vec2::new(0.15, 0.85), 0.9, 200.0, 0.09),
    (Color::new(0.55, 0.45, 0.70, 1.0), Vec2::new(0.50, 0.55), 0.6, 90.0, 0.04),
];

impl Backdrop {
    pub fn new() -> Self {
        // A radial falloff with a long, smooth tail.
        const N: u16 = 128;
        let mut glow = Image::gen_image_color(N, N, BLANK);
        let mut vignette = Image::gen_image_color(N, N, BLANK);
        for y in 0..N {
            for x in 0..N {
                let p = (vec2(x as f32, y as f32) + 0.5) / N as f32 * 2.0 - 1.0;
                let d = p.length();
                let a = (1.0 - d.min(1.0)).powf(2.2);
                glow.set_pixel(x as u32, y as u32, Color::new(1.0, 1.0, 1.0, a));
                // Darken towards the edges and corners.
                let v = ((d - 0.55) / 0.9).clamp(0.0, 1.0);
                vignette.set_pixel(x as u32, y as u32, Color::new(0.0, 0.0, 0.0, v * v * 0.75));
            }
        }
        let mut gradient = Image::gen_image_color(1, 64, BLANK);
        for y in 0..64 {
            let t = y as f32 / 63.0;
            let top = Color::new(0.055, 0.065, 0.11, 1.0);
            let bottom = Color::new(0.03, 0.035, 0.06, 1.0);
            let c = Color::new(
                top.r + (bottom.r - top.r) * t,
                top.g + (bottom.g - top.g) * t,
                top.b + (bottom.b - top.b) * t,
                1.0,
            );
            gradient.set_pixel(0, y, c);
        }
        let texture = |img: &Image| {
            let t = Texture2D::from_image(img);
            t.set_filter(FilterMode::Linear);
            t
        };
        // Deterministic dust, so recordings are reproducible.
        let mut seed = 0x9e37_79b9u32;
        let mut rand = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed % 10_000) as f32 / 10_000.0
        };
        const G: u16 = 256;
        let mut grain = Image::gen_image_color(G, G, BLANK);
        for y in 0..G as u32 {
            for x in 0..G as u32 {
                let v = rand();
                grain.set_pixel(x, y, Color::new(v, v, v, 1.0));
            }
        }
        let grain = {
            let t = Texture2D::from_image(&grain);
            t.set_filter(FilterMode::Nearest);
            t
        };
        let dust = (0..90).map(|_| (vec2(rand(), rand()), 0.6 + rand() * 1.2, rand() * std::f32::consts::TAU)).collect();
        Backdrop { glow: texture(&glow), vignette: texture(&vignette), gradient: texture(&gradient), grain, dust }
    }

    /// Draw the background for a view of `size`; `drift` is a slow parallax offset in pixels
    /// (from the camera), `now` the animation clock.
    /// `pulse` (0 to 1) brightens the glows on the beat.
    pub fn draw(&self, size: Vec2, now: f32, drift: Vec2, pulse: f32) {
        let full = |t: &Texture2D, color: Color| {
            draw_texture_ex(t, 0.0, 0.0, color, DrawTextureParams { dest_size: Some(size), ..Default::default() });
        };
        full(&self.gradient, WHITE);
        for (i, &(color, base, scale, period, alpha)) in GLOWS.iter().enumerate() {
            let phase = now / period * std::f32::consts::TAU + i as f32 * 1.7;
            let wander = vec2(phase.cos(), (phase * 0.8).sin()) * 0.06;
            let breathe = 1.0 + 0.08 * (phase * 1.3).sin();
            let d = size.x * scale * breathe;
            let centre = (base + wander) * size + drift * (0.3 + 0.15 * i as f32);
            draw_texture_ex(
                &self.glow,
                centre.x - d * 0.5,
                centre.y - d * 0.5,
                with_alpha(color, alpha * (1.0 + 0.9 * pulse)),
                DrawTextureParams { dest_size: Some(vec2(d, d)), ..Default::default() },
            );
        }
        for &(p, r, phase) in &self.dust {
            let twinkle = 0.5 + 0.5 * (now * 0.4 + phase).sin();
            let q = (p * size + drift * 0.8).rem_euclid(size);
            draw_circle(q.x, q.y, r, Color::new(0.75, 0.8, 1.0, 0.05 + 0.08 * twinkle));
        }
        full(&self.vignette, WHITE);
        let g = self.grain.width();
        let mut y = 0.0;
        while y < size.y {
            let mut x = 0.0;
            while x < size.x {
                draw_texture(&self.grain, x, y, Color::new(1.0, 1.0, 1.0, 0.035));
                x += g;
            }
            y += g;
        }
    }
}
