//! The instruments, each rendered to a buffer once and mixed in wherever it plays.

use std::f32::consts::{PI, TAU};

use super::dsp::{Biquad, Rng, SR, Stereo, filter, hz, samples};

fn times(seconds: f32) -> impl Iterator<Item = f32> {
    (0..samples(seconds)).map(|i| i as f32 / SR)
}

/// A sine whose frequency follows `f(t)`, integrating the phase.
fn swept_sine(seconds: f32, f: impl Fn(f32) -> f32) -> Vec<f32> {
    let mut phase = 0.0f32;
    times(seconds)
        .map(|t| {
            phase += TAU * f(t) / SR;
            phase.sin()
        })
        .collect()
}

pub fn kick(rng: &mut Rng) -> Vec<f32> {
    let body = swept_sine(0.45, |t| 45.0 + 110.0 * (-t / 0.035).exp());
    let click = filter(&rng.noise(body.len()), Biquad::lowpass(4000.0));
    times(0.45)
        .enumerate()
        .map(|(i, t)| (1.8 * (body[i] * (-t / 0.28).exp() + click[i] * (-t / 0.004).exp() * 0.4)).tanh() * 0.9)
        .collect()
}

pub fn clap(rng: &mut Rng) -> Vec<f32> {
    let n = samples(0.4);
    let mut env = vec![0.0f32; n];
    for (k, offset) in [0.0, 0.011, 0.023].into_iter().enumerate() {
        let start = samples(offset);
        for (i, e) in env[start..].iter_mut().enumerate() {
            *e += (-(i as f32 / SR) / 0.006).exp() * if k < 2 { 0.7 } else { 1.0 };
        }
    }
    for (i, e) in env.iter_mut().enumerate() {
        let t = i as f32 / SR;
        if t > 0.023 {
            *e += (-t / 0.15).exp() * 0.45;
        }
    }
    let noise = filter(&rng.noise(n), Biquad::bandpass(900.0, 2800.0));
    noise.iter().zip(&env).map(|(x, e)| x * e * 1.6).collect()
}

pub fn hat(rng: &mut Rng, decay: f32) -> Vec<f32> {
    let noise = filter(&rng.noise(samples(decay * 6.0)), Biquad::highpass(7500.0));
    noise.iter().enumerate().map(|(i, x)| x * (-(i as f32 / SR) / decay).exp()).collect()
}

/// The tiny sounds commits make: ticks for additions, clicks for edits, thuds for deletions.
pub fn grain(kind: usize, variant: usize, rng: &mut Rng) -> Vec<f32> {
    let v = variant as f32;
    match kind {
        0 => {
            let f = 2400.0 + 450.0 * v;
            times(0.05).map(|t| (TAU * f * t).sin() * (-t / 0.010).exp()).collect()
        }
        1 => {
            let lo = 1200.0 + 500.0 * v;
            let noise = filter(&rng.noise(samples(0.04)), Biquad::bandpass(lo, lo * 3.0));
            noise.iter().enumerate().map(|(i, x)| x * (-(i as f32 / SR) / 0.007).exp() * 2.5).collect()
        }
        _ => {
            let f = 65.0 + 12.0 * v;
            let tone = swept_sine(0.2, |t| f * (1.0 + (-t / 0.02).exp()));
            let dust = filter(&rng.noise(tone.len()), Biquad::lowpass(900.0));
            times(0.2)
                .enumerate()
                .map(|(i, t)| tone[i] * (-t / 0.06).exp() + dust[i] * (-t / 0.03).exp() * 0.5)
                .collect()
        }
    }
}

/// Additive pluck: upper harmonics die faster, like a closing filter. Alias-free.
pub fn pluck(midi: i32, dur: f32, bright: f32) -> Vec<f32> {
    let n = samples(dur);
    let mut out = vec![0.0f32; n];
    for detune in [-0.06, 0.06] {
        let f = hz(midi as f32 + detune);
        let harmonics = (15_000.0 / f).min(48.0) as usize;
        for k in 1..=harmonics {
            let kf = k as f32;
            // A decaying phasor: one complex multiply per sample instead of sin and exp.
            let w = (TAU * f * kf / SR) as f64;
            let decay = (-(kf * 9.0 / bright / SR) as f64).exp();
            let (rot_re, rot_im) = (w.cos() * decay, w.sin() * decay);
            let (mut re, mut im) = ((kf as f64).cos() / kf as f64, (kf as f64).sin() / kf as f64);
            for o in out.iter_mut() {
                *o += im as f32;
                (re, im) = (re * rot_re - im * rot_im, re * rot_im + im * rot_re);
            }
        }
    }
    for (i, o) in out.iter_mut().enumerate() {
        let t = i as f32 / SR;
        *o *= (-t / (dur * 0.45)).exp() * (t / 0.002).min(1.0) * ((dur - t) / 0.01).min(1.0) * 0.35;
    }
    out
}

/// FM bell with a glassy, slightly inharmonic partial.
pub fn bell(midi: i32) -> Vec<f32> {
    let f = hz(midi as f32);
    times(2.2)
        .map(|t| {
            let index = 3.0 * (-t / 0.25).exp();
            (TAU * f * t + index * (TAU * f * 3.01 * t).sin()).sin() * (-t / 0.7).exp() * (t / 0.003).min(1.0) * 0.5
        })
        .collect()
}

pub fn sub_note(midi: i32, dur: f32) -> Vec<f32> {
    let f = hz(midi as f32);
    times(dur).map(|t| (TAU * f * t).sin() * (t / 0.004).min(1.0) * ((dur - t) / 0.03).min(1.0)).collect()
}

pub fn impact(rng: &mut Rng) -> Vec<f32> {
    let boom = swept_sine(2.5, |t| 34.0 + 60.0 * (-t / 0.08).exp());
    let air = filter(&rng.noise(boom.len()), Biquad::lowpass(1800.0));
    times(2.5)
        .enumerate()
        .map(|(i, t)| (1.3 * (boom[i] * (-t / 0.9).exp() + air[i] * (-t / 0.6).exp() * 0.35)).tanh())
        .collect()
}

/// Filtered noise that rises into a downbeat.
pub fn swell(rng: &mut Rng, seconds: f32) -> Vec<f32> {
    let noise = filter(&rng.noise(samples(seconds)), Biquad::bandpass(400.0, 6000.0));
    noise.iter().enumerate().map(|(i, x)| x * (i as f32 / SR / seconds).powi(3) * 0.5).collect()
}

/// Detuned saws per note, spread across the stereo field, with a slow swell in and out.
pub fn supersaw_chord(notes: &[i32], seconds: f32, rng: &mut Rng) -> Stereo {
    let n = samples(seconds);
    let mut out = vec![[0.0f32; 2]; n];
    for &note in notes {
        for (detune, pan) in [(-0.12, -0.6), (0.0, 0.0), (0.12, 0.6)] {
            let step = hz(note as f32 + detune) / SR;
            let mut phase = rng.uniform();
            let a = (pan + 1.0) * PI / 4.0;
            let (l, r) = (a.cos(), a.sin());
            for s in out.iter_mut() {
                let saw = 2.0 * phase - 1.0;
                s[0] += saw * l;
                s[1] += saw * r;
                phase = (phase + step).fract();
            }
        }
    }
    let (attack, release) = (1.4, 1.8);
    for (i, s) in out.iter_mut().enumerate() {
        let t = i as f32 / SR;
        let env = (t / attack).min(1.0) * ((seconds - t) / release).clamp(0.0, 1.0) * 0.06;
        s[0] *= env;
        s[1] *= env;
    }
    out
}
