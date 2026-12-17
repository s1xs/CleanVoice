//! Noise gate with a voice-band sidechain.
//!
//! - Opens in ~1 ms when the detector crosses the threshold.
//! - Holds 150 ms so pauses inside a sentence aren't chopped.
//! - Closes with an ~80 ms fade, never a hard cut.
//! - 4 dB hysteresis keeps it from chattering at the threshold.
//! - The detector ignores everything below 150 Hz, so fan hum and desk
//!   rumble can't open it.

use super::{
    RATE,
    biquad::{Biquad, Coeffs},
    db_to_lin,
};

pub const SIDECHAIN_HZ: f32 = 150.0;

const ATTACK_MS: f32 = 1.0;
const HOLD_MS: f32 = 150.0;
const RELEASE_MS: f32 = 80.0;
const DETECTOR_RELEASE_MS: f32 = 30.0;
const HYSTERESIS_DB: f32 = 4.0;

fn per_sample(ms: f32) -> f32 {
    1.0 / (ms / 1000.0 * RATE as f32)
}

#[derive(Debug, Clone)]
pub struct NoiseGate {
    sidechain: Biquad,
    env: f32,
    env_release: f32,
    gain: f32,
    open_step: f32,
    close_step: f32,
    hold_samples: u32,
    hold_left: u32,
    open: bool,
}

impl Default for NoiseGate {
    fn default() -> Self {
        Self {
            sidechain: Biquad::new(Coeffs::high_pass(
                RATE as f32,
                SIDECHAIN_HZ,
                std::f32::consts::FRAC_1_SQRT_2,
            )),
            env: 0.0,
            env_release: (-1.0 / (DETECTOR_RELEASE_MS / 1000.0 * RATE as f32)).exp(),
            gain: 0.0,
            open_step: per_sample(ATTACK_MS),
            close_step: per_sample(RELEASE_MS),
            hold_samples: (HOLD_MS / 1000.0 * RATE as f32) as u32,
            hold_left: 0,
            open: false,
        }
    }
}

impl NoiseGate {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn level(&self) -> f32 {
        self.env
    }

    #[inline]
    pub fn process(&mut self, x: f32, threshold_db: f32, enabled: bool) -> f32 {
        let a = self.sidechain.process(x).abs();
        self.env = if a > self.env {
            a
        } else {
            a + (self.env - a) * self.env_release
        };

        let threshold = db_to_lin(threshold_db);
        if !enabled || self.env >= threshold {
            self.open = true;
            self.hold_left = self.hold_samples;
        } else if self.env < db_to_lin(threshold_db - HYSTERESIS_DB) {
            if self.hold_left > 0 {
                self.hold_left -= 1;
            } else {
                self.open = false;
            }
        }

        self.gain = if self.open {
            (self.gain + self.open_step).min(1.0)
        } else {
            (self.gain - self.close_step).max(0.0)
        };
        x * self.gain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: f32 = -45.0;

    fn tone_at(n: usize, amp: f32, hz: f32) -> Vec<f32> {
        (0..n)
            .map(|i| amp * (std::f32::consts::TAU * hz * i as f32 / RATE as f32).sin())
            .collect()
    }

    fn tone(n: usize, amp: f32) -> Vec<f32> {
        tone_at(n, amp, 1_000.0)
    }

    fn run(g: &mut NoiseGate, x: &[f32]) -> Vec<f32> {
        x.iter().map(|&s| g.process(s, T, true)).collect()
    }

    #[test]
    fn quiet_background_drops_to_zero() {
        let mut g = NoiseGate::default();
        let out = run(&mut g, &tone(48_000, db_to_lin(-60.0)));
        assert!(out[24_000..].iter().all(|&y| y == 0.0));
        assert!(!g.is_open());
    }

    #[test]
    fn speech_level_passes() {
        let mut g = NoiseGate::default();
        let x = tone(48_000, db_to_lin(-20.0));
        let out = run(&mut g, &x);
        assert!(out[480..].iter().zip(&x[480..]).all(|(y, s)| (y - s).abs() < 1e-6));
    }

    #[test]
    fn short_pause_held_open() {
        let mut g = NoiseGate::default();
        let mut x = tone(24_000, db_to_lin(-20.0));
        x.extend(vec![0.0; 4_800]);
        x.extend(tone(4_800, db_to_lin(-20.0)));
        run(&mut g, &x);
        assert!(g.gain > 0.999);
    }

    #[test]
    fn loud_rumble_does_not_open_it() {
        let mut g = NoiseGate::default();
        let out = run(&mut g, &tone_at(48_000, db_to_lin(-30.0), 50.0));
        assert!(!g.is_open());
        assert!(out[24_000..].iter().all(|&y| y == 0.0));
    }

    #[test]
    fn disabled_gate_passes_everything() {
        let mut g = NoiseGate::default();
        let x = tone(9_600, db_to_lin(-70.0));
        let out: Vec<f32> = x.iter().map(|&s| g.process(s, T, false)).collect();
        assert!(out[480..].iter().zip(&x[480..]).all(|(y, s)| (y - s).abs() < 1e-6));
    }
}
