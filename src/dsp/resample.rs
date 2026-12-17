//! Streaming linear resampler with a speed trim for clock-drift correction.

#[derive(Debug, Clone)]
pub struct LinearResampler {
    base_step: f64,
    step: f64,
    pos: f64,
    prev: f32,
    cur: f32,
}

impl LinearResampler {
    pub fn new(in_rate: u32, out_rate: u32) -> Self {
        let step = f64::from(in_rate) / f64::from(out_rate);
        Self {
            base_step: step,
            step,
            pos: 0.0,
            prev: 0.0,
            cur: 0.0,
        }
    }

    pub fn set_speed(&mut self, speed: f64) {
        self.step = self.base_step * speed;
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        for &x in input {
            self.prev = self.cur;
            self.cur = x;
            while self.pos < 1.0 {
                out.push(self.interp());
                self.pos += self.step;
            }
            self.pos -= 1.0;
        }
    }

    pub fn pull(&mut self, mut src: impl FnMut() -> f32) -> f32 {
        while self.pos >= 1.0 {
            self.prev = self.cur;
            self.cur = src();
            self.pos -= 1.0;
        }
        let y = self.interp();
        self.pos += self.step;
        y
    }

    #[inline]
    fn interp(&self) -> f32 {
        self.prev + (self.cur - self.prev) * self.pos as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratio_44k1_to_48k() {
        let mut rs = LinearResampler::new(44_100, 48_000);
        let input = vec![0.0f32; 44_100];
        let mut out = Vec::new();
        for chunk in input.chunks(441) {
            rs.process(chunk, &mut out);
        }
        assert!((out.len() as i64 - 48_000).abs() <= 1, "got {}", out.len());
    }

    #[test]
    fn ratio_48k_to_44k1_pull() {
        let mut rs = LinearResampler::new(48_000, 44_100);
        let mut pulled = 0usize;
        for _ in 0..44_100 {
            rs.pull(|| {
                pulled += 1;
                0.0
            });
        }
        assert!((pulled as i64 - 48_000).abs() <= 2, "pulled {pulled}");
    }

    #[test]
    fn dc_stays_dc() {
        let mut rs = LinearResampler::new(16_000, 48_000);
        let mut out = Vec::new();
        rs.process(&[0.5; 64], &mut out);
        assert!(out[3..].iter().all(|&y| (y - 0.5).abs() < 1e-6));
    }
}
