//! State shared between the control thread and the audio callbacks.
//! Atomics only: no callback ever takes a lock.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

#[derive(Debug, Default)]
pub struct AtomicF32(AtomicU32);

impl AtomicF32 {
    pub fn new(v: f32) -> Self {
        Self(AtomicU32::new(v.to_bits()))
    }
    #[inline]
    pub fn load(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }
    #[inline]
    pub fn store(&self, v: f32) {
        self.0.store(v.to_bits(), Relaxed);
    }
    #[inline]
    pub fn raise(&self, v: f32) {
        if v > self.load() {
            self.store(v);
        }
    }
    #[inline]
    pub fn take(&self) -> f32 {
        f32::from_bits(self.0.swap(0, Relaxed))
    }
}

#[derive(Debug, Default)]
pub struct Shared {
    // meters: audio -> control
    pub in_peak: AtomicF32,
    pub out_peak: AtomicF32,
    pub gate_in_peak: AtomicF32,
    pub gate_open: AtomicBool,
    /// Peak of what each output stream actually wrote to its device.
    pub cable_played_peak: AtomicF32,
    pub monitor_played_peak: AtomicF32,
    pub cable_xruns: AtomicU32,
    pub monitor_xruns: AtomicU32,
    pub input_error: AtomicBool,
    pub output_error: AtomicBool,
    pub monitor_error: AtomicBool,
    /// Set by the audio thread when Avoid audio loops turned Hear Myself off.
    pub loop_tripped: AtomicBool,

    // controls: control -> audio
    pub bass: AtomicF32,
    pub middle: AtomicF32,
    pub treble: AtomicF32,
    pub mix: AtomicF32,
    pub voice_volume: AtomicF32,
    pub master_volume: AtomicF32,
    pub muted: AtomicBool,
    pub nr_on: AtomicBool,
    pub nr_level: AtomicF32,
    pub gate_on: AtomicBool,
    pub gate_threshold_db: AtomicF32,
    pub hear_myself: AtomicBool,
    pub limiter_on: AtomicBool,
    pub avoid_loops: AtomicBool,
}

impl Shared {
    pub fn new() -> Self {
        Self {
            bass: AtomicF32::new(50.0),
            middle: AtomicF32::new(50.0),
            treble: AtomicF32::new(50.0),
            mix: AtomicF32::new(50.0),
            voice_volume: AtomicF32::new(50.0),
            master_volume: AtomicF32::new(50.0),
            muted: AtomicBool::new(false),
            nr_on: AtomicBool::new(true),
            nr_level: AtomicF32::new(50.0),
            gate_on: AtomicBool::new(true),
            gate_threshold_db: AtomicF32::new(-40.0),
            hear_myself: AtomicBool::new(false),
            limiter_on: AtomicBool::new(true),
            avoid_loops: AtomicBool::new(true),
            ..Self::default()
        }
    }
}
