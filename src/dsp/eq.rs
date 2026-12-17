//! 3-band EQ: Bass low shelf, Middle bell, Treble high shelf.
//! Sliders are 0-100: 0 = flat, 100 = +MAX_BOOST_DB.

use super::{
    RATE,
    biquad::{Biquad, Coeffs},
};

pub const MAX_BOOST_DB: f32 = 12.0;
pub const BASS_HZ: f32 = 150.0;
pub const MIDDLE_HZ: f32 = 1_000.0;
pub const MIDDLE_Q: f32 = 0.7;
pub const TREBLE_HZ: f32 = 4_000.0;

/// Gain glide per 10 ms frame, so dragging a slider never crackles.
const GLIDE: f32 = 0.2;

#[inline]
pub fn slider_to_db(v: f32) -> f32 {
    v.clamp(0.0, 100.0) / 100.0 * MAX_BOOST_DB
}

#[derive(Debug, Clone)]
pub struct CleanVoiceEq {
    bands: [Biquad; 3],
    gains: [f32; 3],
}

impl Default for CleanVoiceEq {
    fn default() -> Self {
        Self {
            bands: std::array::from_fn(|_| Biquad::new(Coeffs::IDENTITY)),
            gains: [f32::NAN; 3],
        }
    }
}

impl CleanVoiceEq {
    fn coeffs(band: usize, db: f32) -> Coeffs {
        let rate = RATE as f32;
        match band {
            0 => Coeffs::low_shelf(rate, BASS_HZ, db),
            1 => Coeffs::peaking(rate, MIDDLE_HZ, MIDDLE_Q, db),
            _ => Coeffs::high_shelf(rate, TREBLE_HZ, db),
        }
    }

    pub fn set_targets(&mut self, targets_db: [f32; 3]) {
        for (band, target) in targets_db.into_iter().enumerate() {
            let cur = self.gains[band];
            let next = if cur.is_nan() || (target - cur).abs() < 0.01 {
                target
            } else {
                cur + (target - cur) * GLIDE
            };
            if next != cur {
                self.gains[band] = next;
                self.bands[band].set(Self::coeffs(band, next));
            }
        }
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        self.bands.iter_mut().fold(x, |s, b| b.process(s))
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn gain_db(eq: &mut CleanVoiceEq, freq: f32) -> f32 {
        let n = RATE as usize;
        let mut peak_in = 0.0f32;
        let mut peak_out = 0.0f32;
        for i in 0..n {
            let x = (std::f32::consts::TAU * freq * i as f32 / RATE as f32).sin();
            let y = eq.process(x);
            if i > n / 2 {
                peak_in = peak_in.max(x.abs());
                peak_out = peak_out.max(y.abs());
            }
        }
        20.0 * (peak_out / peak_in).log10()
    }

    fn eq_with(bass: f32, middle: f32, treble: f32) -> CleanVoiceEq {
        let mut eq = CleanVoiceEq::default();
        eq.set_targets([
            slider_to_db(bass),
            slider_to_db(middle),
            slider_to_db(treble),
        ]);
        eq
    }

    #[test]
    fn flat_at_zero() {
        let mut eq = eq_with(0.0, 0.0, 0.0);
        let ir: Vec<f32> = (0..64)
            .map(|i| eq.process(if i == 0 { 1.0 } else { 0.0 }))
            .collect();
        assert!((ir[0] - 1.0).abs() < 1e-5);
        assert!(ir[1..].iter().all(|v| v.abs() < 1e-5));
    }

    #[test]
    fn each_band_boosts_its_own_range() {
        let mut bass = eq_with(100.0, 0.0, 0.0);
        assert!((gain_db(&mut bass, 40.0) - MAX_BOOST_DB).abs() < 1.0);
        assert!(gain_db(&mut bass, 8_000.0).abs() < 0.3);

        let mut mid = eq_with(0.0, 100.0, 0.0);
        assert!((gain_db(&mut mid, 1_000.0) - MAX_BOOST_DB).abs() < 0.2);
        assert!(gain_db(&mut mid, 50.0).abs() < 1.0);

        let mut tre = eq_with(0.0, 0.0, 100.0);
        assert!((gain_db(&mut tre, 12_000.0) - MAX_BOOST_DB).abs() < 1.0);
        assert!(gain_db(&mut tre, 100.0).abs() < 0.3);
    }

    #[test]
    fn half_slider_is_half_the_db() {
        let mut eq = eq_with(50.0, 0.0, 0.0);
        assert!((gain_db(&mut eq, 40.0) - MAX_BOOST_DB / 2.0).abs() < 0.7);
    }
}
