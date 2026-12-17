//! Peak limiter: fast attack, 100 ms release, hard ceiling.

use super::db_to_lin;

const THRESHOLD_DB: f32 = -1.0;
const CEILING_DB: f32 = -0.3;
const ATTACK_MS: f32 = 0.5;
const RELEASE_MS: f32 = 100.0;

#[derive(Debug, Clone)]
pub struct Limiter {
    env: f32,
    gain: f32,
    attack: f32,
    release: f32,
    threshold: f32,
    ceiling: f32,
}

impl Default for Limiter {
    fn default() -> Self {
        let rate = super::RATE as f32;
        Self {
            env: 0.0,
            gain: 1.0,
            attack: 1.0 - (-1.0 / (ATTACK_MS / 1000.0 * rate)).exp(),
            release: 1.0 - (-1.0 / (RELEASE_MS / 1000.0 * rate)).exp(),
            threshold: db_to_lin(THRESHOLD_DB),
            ceiling: db_to_lin(CEILING_DB),
        }
    }
}

impl Limiter {
    #[inline]
    pub fn process(&mut self, x: f32, enabled: bool) -> f32 {
        if !enabled {
            return x.clamp(-self.ceiling, self.ceiling);
        }
        let a = x.abs();
        self.env = if a > self.env {
            a
        } else {
            a + (self.env - a) * (1.0 - self.release)
        };

        let target = if self.env > self.threshold {
            self.threshold / self.env
        } else {
            1.0
        };
        self.gain = if target < self.gain {
            self.gain + (target - self.gain) * self.attack
        } else {
            self.gain + (target - self.gain) * self.release
        };
        (x * self.gain).clamp(-self.ceiling, self.ceiling)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_exceeds_ceiling() {
        let mut l = Limiter::default();
        let loud: Vec<f32> = (0..48_000)
            .map(|i| 4.0 * (i as f32 * 0.05).sin())
            .collect();
        for x in loud {
            let y = l.process(x, true);
            assert!(y.abs() <= l.ceiling + 1e-6, "y = {y}");
        }
    }

    #[test]
    fn quiet_signal_untouched() {
        let mut l = Limiter::default();
        let x = 0.1f32;
        for _ in 0..1_000 {
            assert!((l.process(x, true) - x).abs() < 1e-6);
        }
    }
}
