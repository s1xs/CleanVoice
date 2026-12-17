//! The 48 kHz mono chain that runs inside the mic callback:
//!
//! mic -> DC block -> 80 Hz rumble HPF -> noise reduction -> gate -> EQ
//!     -> mix (dry <-> EQ'd) x voice volume -> master volume x mute
//!     -> limiter -> outputs
//!
//! Controls are read once per 10 ms frame and ramped across it, so moving a
//! slider never clicks.

use std::sync::{Arc, atomic::Ordering::Relaxed};

use super::{
    dsp::{
        FRAME,
        biquad::{Biquad, Coeffs, DcBlocker},
        eq::{CleanVoiceEq, slider_to_db},
        gate::NoiseGate,
        limiter::Limiter,
        nr::NoiseReducer,
        slider_gain,
    },
    params::Shared,
};

const RUMBLE_HZ: f32 = 80.0;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Gains {
    mix: f32,
    voice: f32,
    master: f32,
}

impl Gains {
    fn lerp(a: Self, b: Self, t: f32) -> Self {
        let l = |x: f32, y: f32| x + (y - x) * t;
        Self {
            mix: l(a.mix, b.mix),
            voice: l(a.voice, b.voice),
            master: l(a.master, b.master),
        }
    }
}

pub struct Pipeline {
    shared: Arc<Shared>,
    dc: DcBlocker,
    rumble: Biquad,
    noise: NoiseReducer,
    gate: NoiseGate,
    eq: CleanVoiceEq,
    limiter: Limiter,
    gains: Gains,
    started: bool,
    scratch: Vec<f32>,
}

impl Pipeline {
    pub fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            dc: DcBlocker::new(super::dsp::RATE as f32),
            rumble: Biquad::new(Coeffs::high_pass(
                super::dsp::RATE as f32,
                RUMBLE_HZ,
                std::f32::consts::FRAC_1_SQRT_2,
            )),
            noise: NoiseReducer::default(),
            gate: NoiseGate::default(),
            eq: CleanVoiceEq::default(),
            limiter: Limiter::default(),
            gains: Gains::default(),
            started: false,
            scratch: Vec::with_capacity(32_768),
        }
    }

    fn targets(s: &Shared) -> Gains {
        let on = |b: &std::sync::atomic::AtomicBool| if b.load(Relaxed) { 1.0 } else { 0.0 };
        Gains {
            mix: s.mix.load().clamp(0.0, 100.0) / 100.0,
            voice: slider_gain(s.voice_volume.load()),
            master: slider_gain(s.master_volume.load()) * (1.0 - on(&s.muted)),
        }
    }

    /// Process `buf` in place. Noise reduction works in 10 ms frames, so the
    /// output lags the input by one frame (steady state: same length).
    pub fn process(&mut self, buf: &mut Vec<f32>) {
        std::mem::swap(buf, &mut self.scratch);
        buf.clear();

        let Self {
            shared,
            dc,
            rumble,
            noise,
            gate,
            eq,
            limiter,
            gains,
            started,
            scratch,
            ..
        } = self;

        let nr_target = if shared.nr_on.load(Relaxed) {
            shared.nr_level.load().clamp(0.0, 100.0) / 100.0
        } else {
            0.0
        };
        let gate_on = shared.gate_on.load(Relaxed);
        let threshold = shared.gate_threshold_db.load();
        let limiter_on = shared.limiter_on.load(Relaxed);
        let mut peak = 0.0f32;
        let mut gate_peak = 0.0f32;

        // Front end is sample-rate agnostic: run it before framing.
        for x in scratch.iter_mut() {
            *x = rumble.process(dc.process(*x));
        }

        noise.push(scratch, nr_target, |frame| {
            let target = Self::targets(shared);
            if !*started {
                *gains = target;
                *started = true;
            }
            eq.set_targets([
                slider_to_db(shared.bass.load()),
                slider_to_db(shared.middle.load()),
                slider_to_db(shared.treble.load()),
            ]);
            let from = *gains;
            for (i, &clean) in frame.iter().enumerate() {
                let g = Gains::lerp(from, target, (i + 1) as f32 / FRAME as f32);
                let x = gate.process(clean, threshold, gate_on);
                gate_peak = gate_peak.max(gate.level());
                let e = eq.process(x);
                let wet = (x + (e - x) * g.mix) * g.voice;
                let y = limiter.process(wet * g.master, limiter_on);
                peak = peak.max(y.abs());
                buf.push(y);
            }
            *gains = target;
        });

        shared.gate_in_peak.raise(gate_peak);
        shared.gate_open.store(gate.is_open(), Relaxed);
        shared.out_peak.raise(peak);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared() -> Arc<Shared> {
        Arc::new(Shared::new())
    }

    fn run(p: &mut Pipeline, input: &[f32]) -> Vec<f32> {
        let mut out = Vec::new();
        for block in input.chunks(480) {
            let mut b = block.to_vec();
            p.process(&mut b);
            out.extend_from_slice(&b);
        }
        out
    }

    fn tone() -> Vec<f32> {
        (0..9_600).map(|i| (i as f32 * 0.05).sin() * 0.5).collect()
    }

    #[test]
    fn mute_silences_output() {
        let s = shared();
        s.muted.store(true, Relaxed);
        let mut p = Pipeline::new(s);
        assert!(run(&mut p, &tone()).iter().all(|&y| y == 0.0));
    }

    #[test]
    fn neutral_chain_passes_audio() {
        let s = shared();
        s.nr_on.store(false, Relaxed);
        s.gate_on.store(false, Relaxed);
        s.bass.store(0.0);
        s.middle.store(0.0);
        s.treble.store(0.0);
        s.mix.store(100.0);
        s.voice_volume.store(100.0);
        s.master_volume.store(100.0);
        let mut p = Pipeline::new(s);
        let input: Vec<f32> = (0..48_000)
            .map(|i| (std::f32::consts::TAU * 1_000.0 * i as f32 / super::super::dsp::RATE as f32).sin() * 0.5)
            .collect();
        let out = run(&mut p, &input);
        assert_eq!(out.len(), input.len());
        let settle = FRAME * 8;
        let rms = |x: &[f32]| (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt();
        let before = rms(&input[settle..]);
        let after = rms(&out[settle..]);
        assert!(
            (after / before - 1.0).abs() < 0.02,
            "level changed: {before:.4} -> {after:.4}"
        );
    }

    #[test]
    fn gate_silences_quiet_background() {
        let s = shared();
        s.nr_on.store(false, Relaxed);
        let mut p = Pipeline::new(s.clone());
        let hum: Vec<f32> = (0..48_000)
            .map(|i| (i as f32 * 0.0131).sin() * 0.001)
            .collect();
        let out = run(&mut p, &hum);
        assert!(out[24_000..].iter().all(|&y| y == 0.0));
        assert!(!s.gate_open.load(Relaxed));
    }

    #[test]
    fn output_never_clips() {
        let s = shared();
        s.bass.store(100.0);
        s.middle.store(100.0);
        s.treble.store(100.0);
        s.voice_volume.store(100.0);
        s.master_volume.store(100.0);
        let mut p = Pipeline::new(s);
        let input: Vec<f32> = (0..9_600).map(|i| (i as f32 * 0.01).sin()).collect();
        assert!(run(&mut p, &input).iter().all(|y| y.abs() <= 1.0));
    }
}
