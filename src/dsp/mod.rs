//! DSP blocks. 48 kHz mono, allocation-free once constructed.

pub mod biquad;
pub mod eq;
pub mod gate;
pub mod limiter;
pub mod nr;
pub mod resample;

/// Internal processing rate.
pub const RATE: u32 = 48_000;

/// Noise reduction / gate frame: 10 ms at 48 kHz.
pub const FRAME: usize = 480;

/// Volume slider 0-100 -> linear gain, 100 = unity.
#[inline]
pub fn slider_gain(v: f32) -> f32 {
    v.clamp(0.0, 100.0) / 100.0
}

#[inline]
pub fn db_to_lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

#[inline]
pub fn lin_to_db(x: f32) -> f32 {
    20.0 * x.max(1e-9).log10()
}
