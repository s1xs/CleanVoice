//! Noise reduction: RNNoise (nnnoiseless) on 10 ms frames.
//!
//! The denoiser always runs so the timing never changes; `level` blends the
//! dry signal (delayed one frame to stay aligned) with the denoised one, so
//! turning reduction up or down can't click and can't shift latency.

use nnnoiseless::DenoiseState;

use super::FRAME;

const SCALE: f32 = 32_768.0;
const LEVEL_STEP: f32 = 0.1;

pub struct NoiseReducer {
    rnn: Box<DenoiseState<'static>>,
    pending: [f32; FRAME],
    pending_len: usize,
    raw_prev: [f32; FRAME],
    scaled_in: [f32; FRAME],
    scaled_out: [f32; FRAME],
    out: [f32; FRAME],
    level: f32,
}

impl Default for NoiseReducer {
    fn default() -> Self {
        Self {
            rnn: DenoiseState::new(),
            pending: [0.0; FRAME],
            pending_len: 0,
            raw_prev: [0.0; FRAME],
            scaled_in: [0.0; FRAME],
            scaled_out: [0.0; FRAME],
            out: [0.0; FRAME],
            level: f32::NAN,
        }
    }
}

impl NoiseReducer {
    /// Feed samples; `emit` receives each finished 10 ms frame.
    /// `target` is the effective amount 0..1 (0 when noise reduction is off).
    pub fn push(&mut self, input: &[f32], target: f32, mut emit: impl FnMut(&[f32; FRAME])) {
        for &x in input {
            self.pending[self.pending_len] = x;
            self.pending_len += 1;
            if self.pending_len == FRAME {
                self.pending_len = 0;
                self.frame(target.clamp(0.0, 1.0));
                emit(&self.out);
            }
        }
    }

    fn frame(&mut self, target: f32) {
        self.level = if self.level.is_nan() {
            target
        } else {
            self.level + (target - self.level).clamp(-LEVEL_STEP, LEVEL_STEP)
        };

        for (s, p) in self.scaled_in.iter_mut().zip(&self.pending) {
            *s = p * SCALE;
        }
        self.rnn.process_frame(&mut self.scaled_out, &self.scaled_in);

        let level = self.level;
        for ((o, raw), den) in self
            .out
            .iter_mut()
            .zip(&self.raw_prev)
            .zip(&self.scaled_out)
        {
            *o = raw + (den / SCALE - raw) * level;
        }
        self.raw_prev = self.pending;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_zero_is_dry_with_one_frame_delay() {
        let mut nr = NoiseReducer::default();
        let input: Vec<f32> = (0..FRAME * 4)
            .map(|i| (i as f32 * 0.03).sin() * 0.4)
            .collect();
        let mut out = Vec::new();
        nr.push(&input, 0.0, |f| out.extend_from_slice(f));
        assert!(out[..FRAME].iter().all(|&v| v == 0.0));
        for i in FRAME..out.len() {
            assert!((out[i] - input[i - FRAME]).abs() < 1e-6, "sample {i}");
        }
    }

    #[test]
    fn level_glides_instead_of_jumping() {
        let mut nr = NoiseReducer::default();
        nr.push(&[0.0; FRAME], 0.0, |_| {});
        nr.push(&[0.0; FRAME], 1.0, |_| {});
        assert!((nr.level - LEVEL_STEP).abs() < 1e-6);
    }

    #[test]
    fn odd_block_sizes_keep_frame_alignment() {
        let mut nr = NoiseReducer::default();
        let mut emitted = 0usize;
        let mut fed = 0usize;
        for block in [1usize, 479, 480, 481, 7, 1000, 32] {
            nr.push(&vec![0.0; block], 0.5, |_| emitted += FRAME);
            fed += block;
            assert_eq!(emitted, fed / FRAME * FRAME);
        }
    }
}
