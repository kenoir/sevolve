//! Small DSP building blocks: noise, filters and the effects the mix needs.

use std::f32::consts::{PI, TAU};

pub const SR: f32 = 44_100.0;

pub type Stereo = Vec<[f32; 2]>;

pub fn samples(seconds: f32) -> usize {
    (seconds.max(0.0) * SR) as usize
}

pub fn db(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

pub fn hz(midi: f32) -> f32 {
    440.0 * 2f32.powf((midi - 69.0) / 12.0)
}

pub fn smoothstep(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Deterministic random numbers (SplitMix64), so a history always gets the same music.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in [0, 1).
    pub fn uniform(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Standard normal.
    pub fn normal(&mut self) -> f32 {
        let u = self.uniform().max(1e-7);
        (-2.0 * u.ln()).sqrt() * (TAU * self.uniform()).cos()
    }

    pub fn noise(&mut self, n: usize) -> Vec<f32> {
        (0..n).map(|_| self.normal()).collect()
    }
}

/// A two-pole filter (RBJ cookbook), transposed direct form II. Coefficients can change
/// between samples while the state carries over, for sweeps.
#[derive(Clone, Copy, Default)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn design(fc: f32, q: f32, kind: u8) -> Self {
        let w = TAU * fc.clamp(10.0, SR * 0.45) / SR;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * q);
        let (b0, b1, b2) = match kind {
            0 => ((1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0),
            1 => ((1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0),
            _ => (alpha, 0.0, -alpha),
        };
        let a0 = 1.0 + alpha;
        Biquad { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: -2.0 * cos / a0, a2: (1.0 - alpha) / a0, z1: 0.0, z2: 0.0 }
    }

    pub fn lowpass(fc: f32) -> Self {
        Self::design(fc, std::f32::consts::FRAC_1_SQRT_2, 0)
    }

    pub fn highpass(fc: f32) -> Self {
        Self::design(fc, std::f32::consts::FRAC_1_SQRT_2, 1)
    }

    /// Band-pass between `lo` and `hi`, unity gain at the centre.
    pub fn bandpass(lo: f32, hi: f32) -> Self {
        let centre = (lo * hi).sqrt();
        Self::design(centre, centre / (hi - lo), 2)
    }

    /// Take another filter's coefficients, keeping this one's state.
    pub fn retune(&mut self, other: Biquad) {
        *self = Biquad { z1: self.z1, z2: self.z2, ..other };
    }

    pub fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

pub fn filter(x: &[f32], mut f: Biquad) -> Vec<f32> {
    x.iter().map(|&v| f.process(v)).collect()
}

pub fn filter_stereo(x: &mut [[f32; 2]], f: Biquad) {
    let mut fs = [f, f];
    for s in x.iter_mut() {
        for c in 0..2 {
            s[c] = fs[c].process(s[c]);
        }
    }
}

/// Feed-forward compressor on the louder channel, with attack and release smoothing.
pub fn compress(x: &mut [[f32; 2]], threshold_db: f32, ratio: f32, attack_ms: f32, release_ms: f32) {
    let threshold = db(threshold_db);
    let attack = (-1.0 / (attack_ms * 0.001 * SR)).exp();
    let release = (-1.0 / (release_ms * 0.001 * SR)).exp();
    let mut env = 0.0f32;
    for s in x.iter_mut() {
        let peak = s[0].abs().max(s[1].abs());
        let k = if peak > env { attack } else { release };
        env = k * env + (1.0 - k) * peak;
        if env > threshold {
            let g = (env / threshold).powf(1.0 / ratio - 1.0);
            s[0] *= g;
            s[1] *= g;
        }
    }
}

/// Brick-wall limiter that looks ahead, so the gain is already down when a peak arrives.
pub fn limit(x: &mut [[f32; 2]], ceiling_db: f32, lookahead_ms: f32, release_ms: f32) {
    let ceiling = db(ceiling_db);
    let ahead = samples(lookahead_ms * 0.001).max(1);
    let need: Vec<f32> = x.iter().map(|s| (ceiling / s[0].abs().max(s[1].abs()).max(1e-9)).min(1.0)).collect();
    // The smallest gain needed over samples i..=i+ahead, by a sliding-window minimum.
    let n = need.len();
    let mut lowest = vec![1.0f32; n];
    let mut window: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
    for k in 0..n + ahead {
        if k < n {
            while window.back().is_some_and(|&b| need[b] >= need[k]) {
                window.pop_back();
            }
            window.push_back(k);
        }
        if k >= ahead {
            let i = k - ahead;
            while window.front().is_some_and(|&f| f < i) {
                window.pop_front();
            }
            lowest[i] = window.front().map_or(1.0, |&f| need[f]);
        }
    }
    let release = (-1.0 / (release_ms * 0.001 * SR)).exp();
    let mut gain = 1.0f32;
    for (s, &target) in x.iter_mut().zip(&lowest) {
        gain = if target < gain { target } else { target + (gain - target) * release };
        s[0] *= gain;
        s[1] *= gain;
    }
}

pub fn saturate(x: &mut [[f32; 2]], drive_db: f32) {
    let g = db(drive_db);
    for s in x.iter_mut() {
        s[0] = (s[0] * g).tanh();
        s[1] = (s[1] * g).tanh();
    }
}

/// A feedback delay per channel.
pub fn delay(x: &mut [[f32; 2]], seconds: f32, feedback: f32, mix: f32) {
    let n = samples(seconds).max(1);
    let mut lines = [vec![0.0f32; n], vec![0.0f32; n]];
    let mut i = 0;
    for s in x.iter_mut() {
        for c in 0..2 {
            let d = lines[c][i];
            lines[c][i] = s[c] + d * feedback;
            s[c] = s[c] * (1.0 - mix) + d * mix;
        }
        i = (i + 1) % n;
    }
}

/// A slow chorus: each channel mixed with a copy whose delay wanders, in opposite phase.
pub fn chorus(x: &mut [[f32; 2]], rate_hz: f32, depth: f32, mix: f32) {
    let base = 0.012 * SR;
    let swing = depth * 0.008 * SR;
    let src: Vec<[f32; 2]> = x.to_vec();
    for (i, s) in x.iter_mut().enumerate() {
        let phase = TAU * rate_hz * i as f32 / SR;
        for c in 0..2 {
            let d = base + swing * (phase + c as f32 * PI).sin();
            let pos = i as f32 - d;
            if pos < 0.0 {
                continue;
            }
            let j = pos as usize;
            let frac = pos - j as f32;
            let v = src[j][c] * (1.0 - frac) + src[(j + 1).min(src.len() - 1)][c] * frac;
            s[c] = s[c] * (1.0 - mix) + v * mix;
        }
    }
}

struct Comb {
    buf: Vec<f32>,
    i: usize,
    store: f32,
}

impl Comb {
    fn process(&mut self, x: f32, feedback: f32, damp: f32) -> f32 {
        let out = self.buf[self.i];
        self.store = out * (1.0 - damp) + self.store * damp;
        self.buf[self.i] = x + self.store * feedback;
        self.i = (self.i + 1) % self.buf.len();
        out
    }
}

struct Allpass {
    buf: Vec<f32>,
    i: usize,
}

impl Allpass {
    fn process(&mut self, x: f32) -> f32 {
        let b = self.buf[self.i];
        self.buf[self.i] = x + b * 0.5;
        self.i = (self.i + 1) % self.buf.len();
        b - x
    }
}

/// Freeverb, with the same parameter scaling as JUCE's reverb.
pub fn reverb(x: &mut [[f32; 2]], room: f32, damping: f32, wet: f32, dry: f32, width: f32) {
    const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
    const ALLPASSES: [usize; 4] = [556, 441, 341, 225];
    const SPREAD: usize = 23;
    let feedback = room * 0.28 + 0.7;
    let damp = damping * 0.4;
    let wet = wet * 3.0;
    let (wet1, wet2) = (0.5 * wet * (1.0 + width), 0.5 * wet * (1.0 - width));
    let dry = dry * 2.0;
    let mut combs: Vec<[Comb; 2]> = COMBS
        .iter()
        .map(|&n| [0, SPREAD].map(|s| Comb { buf: vec![0.0; n + s], i: 0, store: 0.0 }))
        .collect();
    let mut alls: Vec<[Allpass; 2]> =
        ALLPASSES.iter().map(|&n| [0, SPREAD].map(|s| Allpass { buf: vec![0.0; n + s], i: 0 })).collect();
    for s in x.iter_mut() {
        let input = (s[0] + s[1]) * 0.015;
        let mut out = [0.0f32; 2];
        for c in 0..2 {
            for comb in combs.iter_mut() {
                out[c] += comb[c].process(input, feedback, damp);
            }
            for a in alls.iter_mut() {
                out[c] = a[c].process(out[c]);
            }
        }
        let (l, r) = (s[0], s[1]);
        s[0] = out[0] * wet1 + out[1] * wet2 + l * dry;
        s[1] = out[1] * wet1 + out[0] * wet2 + r * dry;
    }
}
