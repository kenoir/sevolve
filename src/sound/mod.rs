//! A soundtrack composed from the history as it plays, so what you hear follows what you see.
//!
//! With a tempo, commits are shown loosely at first and then on 16th notes (after Max Cooper's
//! "Order from Chaos"). Every commit makes a small sound when it appears, activity drives the
//! arrangement, and large commits land with an impact. Kicks and impacts are returned as
//! pulses for the picture to flash on.

mod dsp;
mod voices;

use std::collections::HashMap;
use std::f32::consts::{PI, SQRT_2};
use std::io::Write;
use std::path::Path;

use dsp::{Biquad, Rng, SR, Stereo, compress, filter, filter_stereo, samples, smoothstep};
use voices::{bell, clap, grain, hat, impact, kick, pluck, sub_note, supersaw_chord, swell};

use crate::scene::{Played, Pulse};

/// D dorian, one chord per 4-bar phrase: Dm9, Fmaj7#11, Am9, G6/9.
const CHORDS: [[i32; 5]; 4] = [[50, 53, 57, 60, 64], [53, 57, 59, 60, 64], [45, 52, 55, 59, 60], [43, 50, 57, 60, 64]];
/// Peak level of the music, with headroom for AAC encoding, which overshoots by about 2 dB.
const CEILING_DB: f32 = -2.5;
const BASS_ROOTS: [i32; 4] = [38, 41, 33, 31];
/// Walk through chord tones; the busiest area of the codebase at each step shifts it.
const ARP_PATTERN: [usize; 16] = [0, 2, 4, 1, 3, 5, 2, 4, 6, 4, 2, 5, 3, 1, 4, 2];
/// Accent per 16th once commits are on the grid.
const GROOVE: [f32; 16] = [1.0, 0.45, 0.7, 0.5, 0.9, 0.45, 0.7, 0.55, 1.0, 0.45, 0.7, 0.5, 0.9, 0.5, 0.75, 0.6];

/// When things happen in the video (animation seconds), from a timing pass of the scene.
pub struct Marks {
    pub bpm: f64,
    pub intro_end: f32,
    pub ramp_start: f32,
    pub ramp_end: f32,
    pub history_end: f32,
    pub stop: f32,
}

pub struct Soundtrack {
    pub audio: Stereo,
    pub pulses: Vec<Pulse>,
    /// One line describing the arrangement, for the terminal.
    pub summary: String,
}

/// A stereo buffer that sounds are mixed into at absolute times.
struct Bus(Stereo);

impl Bus {
    fn new(seconds: f32) -> Self {
        Bus(vec![[0.0; 2]; samples(seconds) + 1])
    }

    fn add(&mut self, t: f32, sig: &[f32], gain: f32, pan: f32) {
        let a = (pan + 1.0) * PI / 4.0;
        let (l, r) = (a.cos() * SQRT_2 * gain, a.sin() * SQRT_2 * gain);
        let start = (t * SR).round() as i64;
        for (k, &v) in sig.iter().enumerate() {
            let j = start + k as i64;
            if j < 0 {
                continue;
            }
            let Some(s) = self.0.get_mut(j as usize) else { break };
            s[0] += v * l;
            s[1] += v * r;
        }
    }

    fn add_stereo(&mut self, t: f32, sig: &[[f32; 2]], gain: f32) {
        let start = (t * SR).round() as i64;
        for (k, v) in sig.iter().enumerate() {
            let j = start + k as i64;
            if j < 0 {
                continue;
            }
            let Some(s) = self.0.get_mut(j as usize) else { break };
            s[0] += v[0] * gain;
            s[1] += v[1] * gain;
        }
    }
}

fn hash(s: &str) -> u32 {
    s.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193))
}

pub fn compose(events: &[Played], marks: &Marks) -> Soundtrack {
    let mut rng = Rng::new(1);
    let beat = (60.0 / marks.bpm) as f32;
    let (step, bar) = (beat / 4.0, beat * 4.0);
    let (intro_end, hist_end, stop) = (marks.intro_end, marks.history_end, marks.stop);
    let (ramp_start, ramp_end) = (marks.ramp_start, marks.ramp_end);
    let n_bars = (stop / bar).ceil() as usize + 1;
    let n_steps = n_bars * 16;
    // Grid times can land a hair below the boundary in floating point.
    let step_of = |t: f32| ((t as f64 / step as f64 + 1e-3) as usize).min(n_steps - 1);
    let length = stop + 0.5;
    let [mut drums, mut grains, mut bass, mut pad, mut arp, mut bells, mut fx] = std::array::from_fn(|_| Bus::new(length));

    // Activity per step and per bar.
    let mut step_count = vec![0u32; n_steps];
    let mut step_area: Vec<HashMap<&str, u32>> = vec![HashMap::new(); n_steps];
    for e in events {
        let s = step_of(e.at);
        step_count[s] += 1;
        *step_area[s].entry(e.area.as_str()).or_default() += 1;
    }
    let bar_count: Vec<u32> = step_count.chunks(16).map(|c| c.iter().sum()).collect();
    // Rank, not raw counts: auto-skip keeps raw density fairly flat, and the arrangement
    // needs relative peaks and troughs.
    let first_bar = (intro_end / bar) as usize;
    let last_bar = ((hist_end / bar) as usize).min(n_bars - 1).max(first_bar);
    let mut order: Vec<usize> = (first_bar..=last_bar).collect();
    order.sort_by_key(|&b| bar_count[b]);
    let mut ranks = vec![0.0f32; n_bars];
    let span = (order.len().max(2) - 1) as f32;
    for (k, &b) in order.iter().enumerate() {
        ranks[b] = k as f32 / span;
    }
    let mut energy = vec![0.0f32; n_bars];
    for b in 0..n_bars {
        energy[b] = if b == 0 { ranks[0] } else { 0.7 * energy[b - 1] + 0.3 * ranks[b] };
    }

    let ranked = |key: fn(&Played) -> &str| {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for e in events {
            *counts.entry(key(e)).or_default() += 1;
        }
        let mut v: Vec<(&str, usize)> = counts.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        v.into_iter().enumerate().map(|(i, (k, _))| (k, i)).collect::<HashMap<&str, usize>>()
    };
    let area_rank = ranked(|e| e.area.as_str());
    let author_rank: HashMap<&str, usize> = ranked(|e| e.author.as_str()).into_iter().filter(|&(_, i)| i < 10).collect();

    // How firmly the scene pulls commits onto the grid at time t.
    let q_at = |t: f32| smoothstep((t - ramp_start) / (ramp_end - ramp_start).max(1e-6));
    let kick_bar = (ramp_end / bar / 4.0).ceil() as usize * 4;
    let hats_bar = ((ramp_start + 0.5 * (ramp_end - ramp_start)) / bar).ceil() as usize;
    let arp_bar = ((ramp_start + 0.4 * (ramp_end - ramp_start)) / bar).ceil() as usize;
    let end_bar = (hist_end / bar).ceil() as usize + 1; // drums stop at this bar
    let chord_at = |b: usize| if b >= end_bar { 0 } else { (b / 4) % 4 };

    // Arrangement level per 4-bar phrase: -1 before the kick, 0 breakdown, 1 to 3 busier,
    // -2 after history ends.
    let n_phrases = n_bars / 4 + 1;
    let mut levels = vec![0i32; n_phrases];
    for p in 0..n_phrases {
        let b0 = p * 4;
        levels[p] = if b0 < kick_bar {
            -1
        } else if b0 >= end_bar {
            -2
        } else {
            let phrase = &energy[b0..(b0 + 4).min(n_bars)];
            let e = phrase.iter().sum::<f32>() / phrase.len() as f32;
            let mut lvl = if e < 0.25 { 0 } else if e < 0.5 { 1 } else if e < 0.78 { 2 } else { 3 };
            if b0 < kick_bar + 8 {
                lvl = lvl.max(1);
            }
            // A breakdown longer than 8 bars loses the groove.
            if lvl == 0 && p >= 2 && levels[p - 1] == 0 && levels[p - 2] == 0 {
                lvl = 1;
            }
            lvl
        };
    }

    let k_snd = kick(&mut rng);
    let c_snd = clap(&mut rng);
    let (hat_c, hat_o) = (hat(&mut rng, 0.018), hat(&mut rng, 0.11));
    let heartbeat = filter(&k_snd, Biquad::lowpass(300.0));
    let mut kick_times = Vec::new();
    let mut pulses = Vec::new();
    let mut plucks: HashMap<(i32, u32, u32), Vec<f32>> = HashMap::new();
    let mut pluck_cached = |midi: i32, dur: f32, bright: f32| {
        let key = (midi, (dur * 1000.0).round() as u32, (bright * 10.0).round() as u32);
        plucks.entry(key).or_insert_with(|| pluck(midi, dur, key.2 as f32 / 10.0)).clone()
    };

    // The grid: drums, bass and the arpeggio.
    for b in 0..n_bars {
        let lvl = levels[b / 4];
        let chord = CHORDS[chord_at(b)];
        let mut tones: Vec<i32> = chord.iter().map(|n| n + 12).chain(chord[2..].iter().map(|n| n + 24)).collect();
        tones.sort();
        tones.dedup();
        for s in 0..16 {
            let t = b as f32 * bar + s as f32 * step;
            if t >= stop - 0.5 {
                break;
            }
            let si = b * 16 + s;
            if lvl == -1 && (s == 0 || s == 8) && t < ramp_end {
                drums.add(t, &heartbeat, 0.3, 0.0);
                pulses.push(Pulse { time: t, strength: 0.5, impact: false });
            }
            if lvl >= 1 {
                if s % 4 == 0 {
                    drums.add(t, &k_snd, 0.95, 0.0);
                    kick_times.push(t);
                    pulses.push(Pulse { time: t, strength: if s == 0 { 1.0 } else { 0.7 }, impact: false });
                }
                if lvl >= 2 && (s == 4 || s == 12) {
                    drums.add(t, &c_snd, 0.5, 0.05);
                }
            }
            let hats_on = (lvl == -1 && b >= hats_bar) || lvl >= 0;
            if hats_on && s % 4 == 2 {
                let (sound, gain) = if lvl == 3 { (&hat_o, 0.22) } else { (&hat_c, 0.3) };
                drums.add(t, sound, gain, 0.25);
            }
            if lvl >= 2 && s % 2 == 1 {
                drums.add(t, &hat_c, 0.08 + 0.1 * GROOVE[s], -0.3);
            }
            if lvl >= 1 && (matches!(s, 2 | 6 | 10 | 14) || (lvl >= 3 && matches!(s, 3 | 11))) {
                let root = BASS_ROOTS[chord_at(b)];
                let dur = step * 1.6;
                bass.add(t, &pluck_cached(root, dur, 1.2), 0.9, 0.0);
                bass.add(t, &sub_note(root, dur), 0.55, 0.0);
            }
            // Arpeggio: only on steps where work actually happened.
            if b >= arp_bar && step_count[si] > 0 && t < stop - 2.0 {
                let prob = match lvl {
                    -2 => 0.7 * (1.0 - (t - hist_end) / (stop - hist_end).max(1.0)) * if s % 2 == 0 { 1.0 } else { 0.0 },
                    0 => 0.85,
                    _ => 0.3 + 0.6 * energy[b],
                };
                if rng.uniform() < prob {
                    let area = step_area[si].iter().max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0))).map(|(a, _)| *a);
                    let offset = area.and_then(|a| area_rank.get(a)).copied().unwrap_or(0);
                    let midi = tones[(ARP_PATTERN[s] + offset) % tones.len()];
                    let vel = (0.35 + 0.18 * (step_count[si] as f32).ln_1p()).min(1.0);
                    let bright = 2.0 + 3.0 * energy[b];
                    arp.add(t, &pluck_cached(midi, step * 2.5, bright), 0.5 * vel, 0.35 * (si as f32 * 0.37).sin());
                }
            }
        }
    }

    // Order from chaos: every commit makes a sound the moment it appears.
    let grain_sounds: Vec<Vec<f32>> = (0..18).map(|i| grain(i / 6, i % 6, &mut rng)).collect();
    let mut same_time: HashMap<i64, u32> = HashMap::new();
    for e in events {
        *same_time.entry((e.at * 1e4).round() as i64).or_default() += 1;
    }
    for e in events {
        if e.at >= hist_end + bar {
            break;
        }
        let si = step_of(e.at);
        let on_grid = (e.at - si as f32 * step).abs() < 1e-3;
        let kind = if e.added > 0 && e.added >= e.modified.max(e.deleted) {
            0
        } else if e.deleted > e.modified {
            2
        } else {
            1
        };
        // Commits shown together sound together, so scale by how many share the moment.
        let stack = same_time[&((e.at * 1e4).round() as i64)] as f32;
        let accent = if on_grid { GROOVE[si % 16] } else { 1.0 };
        let size = (e.added + e.modified + e.deleted) as f32;
        let gain = 0.6 * (0.3 + 0.15 * size.ln_1p()).min(1.0) * accent / stack.sqrt();
        let pan = ((hash(&e.area) % 1000) as f32 / 500.0 - 1.0) * 0.7;
        grains.add(e.at, &grain_sounds[kind * 6 + hash(&e.ext) as usize % 6], gain, pan);
    }

    // Contributors: the ten busiest each have a bell.
    let mut last_bell: HashMap<&str, f32> = HashMap::new();
    let mut bell_sounds: HashMap<i32, Vec<f32>> = HashMap::new();
    for e in events {
        let Some(&r) = author_rank.get(e.author.as_str()) else { continue };
        if e.at - last_bell.get(e.author.as_str()).copied().unwrap_or(-1e9) < bar * 2.0 || e.at > stop - 2.0 {
            continue;
        }
        last_bell.insert(e.author.as_str(), e.at);
        let midi = CHORDS[chord_at((e.at / bar) as usize)][r % 5] + 24;
        let sound = bell_sounds.entry(midi).or_insert_with(|| bell(midi));
        bells.add(e.at, sound, 0.3, -0.8 + 1.6 * r as f32 / 9.0);
    }

    // Big moments: large commits land with an impact, on the commit itself so it arrives with
    // the burst of beams, as do re-entries after a breakdown and the end of history.
    let mut sizes: Vec<u32> = events.iter().map(|e| e.added + e.modified + e.deleted).collect();
    sizes.sort();
    let pos = 0.997 * (sizes.len() - 1) as f32;
    let (lo, hi) = (sizes[pos.floor() as usize] as f32, sizes[pos.ceil() as usize] as f32);
    let threshold = (lo + (hi - lo) * pos.fract()).max(150.0);
    let mut hits = Vec::new();
    let mut last_hit = f32::NEG_INFINITY;
    for e in events {
        let size = (e.added + e.modified + e.deleted) as f32;
        if size >= threshold && e.at > intro_end + bar && e.at - last_hit >= 8.0 * bar && e.at < stop - 3.0 {
            hits.push(e.at);
            last_hit = e.at;
        }
    }
    for p in 1..n_phrases {
        if levels[p] >= 1 && matches!(levels[p - 1], 0 | -1) {
            hits.push(p as f32 * 4.0 * bar);
        }
    }
    hits.push((hist_end / step).round() * step);
    hits.sort_by(f32::total_cmp);
    hits.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
    let imp = impact(&mut rng);
    for &t in &hits {
        fx.add(t, &imp, 0.55, 0.0);
        fx.add(t - bar, &swell(&mut rng, bar), 0.6, 0.0);
        pulses.push(Pulse { time: t, strength: 1.0, impact: true });
    }

    // Pad: one chord per phrase, brightness following activity.
    for p in 0..n_phrases {
        let t0 = p as f32 * 4.0 * bar;
        if t0 >= stop {
            break;
        }
        let seconds = (4.0 * bar + 1.8).min(length - t0);
        pad.add_stereo(t0, &supersaw_chord(&CHORDS[chord_at(p * 4)], seconds, &mut rng), 1.0);
    }
    let energy_at = |t: f32| {
        let x = (t / bar - 0.5).clamp(0.0, (n_bars - 1) as f32);
        let i = (x as usize).min(n_bars - 2);
        energy[i] + (energy[i + 1] - energy[i]) * (x - i as f32)
    };
    let cutoff = |t: f32| {
        if t < intro_end {
            250.0 + 150.0 * t / intro_end.max(1e-6)
        } else if t > hist_end {
            900.0 + 1800.0 * smoothstep((t - hist_end) / 4.0)
        } else {
            400.0 + 3800.0 * energy_at(t).powf(1.3) * (0.4 + 0.6 * q_at(t))
        }
    };
    let mut filters = [Biquad::default(); 2];
    for (k, block) in pad.0.chunks_mut(512).enumerate() {
        let lp = Biquad::lowpass(cutoff((k as f32 + 0.5) * 512.0 / SR));
        for f in filters.iter_mut() {
            f.retune(lp);
        }
        for s in block.iter_mut() {
            s[0] = filters[0].process(s[0]);
            s[1] = filters[1].process(s[1]);
        }
    }

    // Sidechain pump from the kick.
    let mut duck = vec![0.0f32; pad.0.len()];
    let tail: Vec<f32> = (0..samples(0.35)).map(|i| (-(i as f32 / SR) / 0.09).exp()).collect();
    for &t in &kick_times {
        let start = (t * SR) as usize;
        for (d, &v) in duck.iter_mut().skip(start).zip(&tail) {
            *d = d.max(v);
        }
    }
    for (bus, depth) in [(&mut pad, 0.65), (&mut bass, 0.5), (&mut arp, 0.3)] {
        for (s, d) in bus.0.iter_mut().zip(&duck) {
            let g = 1.0 - depth * d;
            s[0] *= g;
            s[1] *= g;
        }
    }

    // Effects per part, then the mix.
    compress(&mut drums.0, -14.0, 3.0, 5.0, 80.0);
    filter_stereo(&mut grains.0, Biquad::highpass(150.0));
    compress(&mut grains.0, -22.0, 3.0, 1.0, 100.0);
    dsp::reverb(&mut grains.0, 0.35, 0.5, 0.15, 0.9, 1.0);
    dsp::saturate(&mut bass.0, 6.0);
    filter_stereo(&mut bass.0, Biquad::lowpass(1400.0));
    dsp::chorus(&mut pad.0, 0.3, 0.25, 0.3);
    dsp::reverb(&mut pad.0, 0.92, 0.4, 0.45, 0.7, 1.0);
    dsp::delay(&mut arp.0, beat * 0.75, 0.38, 0.3);
    dsp::reverb(&mut arp.0, 0.75, 0.5, 0.28, 0.85, 1.0);
    dsp::delay(&mut bells.0, beat, 0.3, 0.25);
    dsp::reverb(&mut bells.0, 0.95, 0.3, 0.55, 0.6, 1.0);
    dsp::reverb(&mut fx.0, 0.9, 0.5, 0.4, 0.8, 1.0);
    let parts = [(&drums, 0.9), (&grains, 0.8), (&bass, 0.45), (&pad, 0.5), (&arp, 0.7), (&bells, 0.45), (&fx, 0.3)];
    let n = samples(stop);
    let mut out: Stereo = (0..n)
        .map(|i| {
            let mut s = [0.0f32; 2];
            for (bus, level) in &parts {
                s[0] += bus.0[i][0] * level;
                s[1] += bus.0[i][1] * level;
            }
            s
        })
        .collect();
    compress(&mut out, -12.0, 2.0, 15.0, 200.0);
    compress(&mut out, -10.0, 4.0, 2.0, 200.0);
    // Bring the mix up to a steady loudness and let the limiter take the peaks, so tracks
    // from different histories come out equally loud.
    let rms = (out.iter().map(|s| s[0] * s[0] + s[1] * s[1]).sum::<f32>() / (2 * out.len().max(1)) as f32).sqrt();
    let lift = (dsp::db(-11.0) / rms.max(1e-6)).min(dsp::db(15.0));
    for s in out.iter_mut() {
        s[0] *= lift;
        s[1] *= lift;
    }
    dsp::limit(&mut out, CEILING_DB, 5.0, 120.0);
    let mut peak = 0.0f32;
    for (i, s) in out.iter_mut().enumerate() {
        let t = i as f32 / SR;
        let fade = (t / 0.3).min(1.0) * ((stop - t) / 3.0).clamp(0.0, 1.0);
        s[0] *= fade;
        s[1] *= fade;
        peak = peak.max(s[0].abs()).max(s[1].abs());
    }
    if peak > 0.0 {
        let g = dsp::db(CEILING_DB) / peak;
        for s in out.iter_mut() {
            s[0] *= g;
            s[1] *= g;
        }
    }

    pulses.sort_by(|a, b| a.time.total_cmp(&b.time));
    let shape: String = levels
        .iter()
        .map(|l| match l {
            -1 => '.',
            -2 => '_',
            l => char::from(b'0' + *l as u8),
        })
        .collect();
    let summary = format!(
        "{} bars at {} BPM; kick from bar {kick_bar}, {} impacts (commits of {threshold:.0}+ files); phrases {shape}",
        (stop / bar).round(),
        marks.bpm,
        hits.len()
    );
    Soundtrack { audio: out, pulses, summary }
}

/// Write 16-bit stereo PCM, which every ffmpeg build reads.
pub fn write_wav(path: &Path, audio: &[[f32; 2]]) -> std::io::Result<()> {
    let data = (audio.len() * 4) as u32;
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + data).to_le_bytes())?;
    f.write_all(b"WAVEfmt ")?;
    let rate = SR as u32;
    for v in [16u32, 1 | 2 << 16, rate, rate * 4, 4 | 16 << 16] {
        f.write_all(&v.to_le_bytes())?;
    }
    f.write_all(b"data")?;
    f.write_all(&data.to_le_bytes())?;
    for s in audio {
        for c in s {
            f.write_all(&((c.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes())?;
        }
    }
    f.flush()
}
