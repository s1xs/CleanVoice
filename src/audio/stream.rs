//! cpal stream construction for any sample format, plus the per-callback
//! processors between device buffers and the 48 kHz mono pipeline.

use std::sync::{Arc, atomic::Ordering::Relaxed};

use cpal::{
    FromSample, I24, Sample, SampleFormat, SizedSample, StreamConfig, U24,
    traits::DeviceTrait,
};
use ringbuf::{
    HeapCons, HeapProd,
    traits::{Consumer, Observer, Producer},
};

use super::{dsp::resample::LinearResampler, params::Shared, pipeline::Pipeline};

/// Ring capacity in 48 kHz samples (1 s; latency is bounded separately).
pub const RING_CAPACITY: usize = super::dsp::RATE as usize;

// ── Input side ──────────────────────────────────────────────────────────────

pub struct InputProc {
    channels: usize,
    resampler: LinearResampler,
    mono: Vec<f32>,
    at48k: Vec<f32>,
    pipeline: Pipeline,
    cable: HeapProd<f32>,
    monitor: Option<HeapProd<f32>>,
    shared: Arc<Shared>,
    downmix: Downmix,
    loop_guard: LoopGuard,
}

impl InputProc {
    pub fn new(
        channels: u16,
        rate: u32,
        pipeline: Pipeline,
        cable: HeapProd<f32>,
        monitor: Option<HeapProd<f32>>,
        shared: Arc<Shared>,
    ) -> Self {
        let channels = usize::from(channels.max(1));
        Self {
            channels,
            resampler: LinearResampler::new(rate, super::dsp::RATE),
            mono: Vec::with_capacity(16_384),
            at48k: Vec::with_capacity(32_768),
            pipeline,
            cable,
            monitor,
            shared,
            downmix: Downmix::new(channels, rate),
            loop_guard: LoopGuard::default(),
        }
    }

    /// Adopt a different device format (exclusive mode decides it late).
    pub(crate) fn reconfigure(&mut self, channels: u16, rate: u32) {
        self.channels = usize::from(channels.max(1));
        self.resampler = LinearResampler::new(rate, super::dsp::RATE);
        self.downmix = Downmix::new(self.channels, rate);
    }

    pub(crate) fn process<T>(&mut self, data: &[T])
    where
        T: Sample,
        f32: FromSample<T>,
    {
        self.mono.clear();
        let peak = self.downmix.run(data, self.channels, &mut self.mono);
        self.shared.in_peak.raise(peak);

        self.at48k.clear();
        self.resampler.process(&self.mono, &mut self.at48k);
        self.pipeline.process(&mut self.at48k);

        // A stalled consumer just means we drop the newest samples.
        self.cable.push_slice(&self.at48k);
        let hear = self.shared.hear_myself.load(Relaxed);
        if hear
            && self.shared.avoid_loops.load(Relaxed)
            && self.monitor.is_some()
            && self.loop_guard.feed(&self.at48k)
        {
            self.shared.hear_myself.store(false, Relaxed);
            self.shared.loop_tripped.store(true, Relaxed);
            return;
        }
        if !hear {
            self.loop_guard.reset();
        }
        if let Some(monitor) = &mut self.monitor
            && hear
        {
            monitor.push_slice(&self.at48k);
        }
    }
}

/// Multi-channel mic -> mono.
///
/// Plain averaging is right for most stereo mics, but two common cases break
/// it: a mic that only fills one channel (-6 dB, gate may never open) and
/// laptop array mics whose second channel is phase-inverted, which
/// averages to near silence. Track each channel's energy and the energy of
/// the average; when the average is clearly weaker than the loudest channel,
/// use that channel alone. Switches crossfade over 10 ms.
struct Downmix {
    energy: Vec<f32>,
    mix_energy: f32,
    smooth: f32,
    /// 0 = average, 1 = loudest channel only.
    weight: f32,
    weight_step: f32,
    loudest: usize,
}

impl Downmix {
    fn new(channels: usize, rate: u32) -> Self {
        let rate = rate.max(1) as f32;
        Self {
            energy: vec![0.0; channels],
            mix_energy: 0.0,
            // ~300 ms energy smoothing.
            smooth: 1.0 / (0.3 * rate),
            weight: 0.0,
            weight_step: 1.0 / (0.01 * rate),
            loudest: 0,
        }
    }

    fn run<T>(&mut self, data: &[T], ch: usize, out: &mut Vec<f32>) -> f32
    where
        T: Sample,
        f32: FromSample<T>,
    {
        let mut peak = 0.0f32;
        if ch == 1 {
            for x in data {
                let s = x.to_sample::<f32>();
                peak = peak.max(s.abs());
                out.push(s);
            }
            return peak;
        }
        let scale = 1.0 / ch as f32;
        let k = self.smooth;
        for frame in data.chunks_exact(ch) {
            let mut sum = 0.0;
            for (c, x) in frame.iter().enumerate() {
                let v = x.to_sample::<f32>();
                sum += v;
                self.energy[c] += k * (v * v - self.energy[c]);
            }
            let avg = sum * scale;
            self.mix_energy += k * (avg * avg - self.mix_energy);
            let single = frame[self.loudest].to_sample::<f32>();
            let s = avg + (single - avg) * self.weight;
            peak = peak.max(s.abs());
            out.push(s);
        }

        // Decide once per callback.
        let (loudest, max_e) = self
            .energy
            .iter()
            .copied()
            .enumerate()
            .fold((0, 0.0f32), |a, (i, e)| if e > a.1 { (i, e) } else { a });
        let use_single = max_e > 1e-9 && self.mix_energy < 0.5 * max_e;
        if use_single && self.weight == 0.0 {
            self.loudest = loudest;
        }
        let target = if use_single { 1.0 } else { 0.0 };
        let frames = (data.len() / ch) as f32;
        let step = self.weight_step * frames;
        self.weight = if target > self.weight {
            (self.weight + step).min(1.0)
        } else {
            (self.weight - step).max(0.0)
        };
        peak
    }
}

/// Feedback (howl) detector for Hear Myself.
///
/// A loop between headphones/speakers and the mic settles into a loud,
/// near-sinusoidal tone. Speech is spiky (crest factor 10-20 dB) and pauses
/// every few hundred ms; howl has a crest factor near 3 dB and never stops.
/// Trip after ~1.5 s of loud, low-crest audio with no break.
#[derive(Debug, Default)]
pub(crate) struct LoopGuard {
    sum_sq: f32,
    peak: f32,
    n: usize,
    howl_windows: u32,
}

impl LoopGuard {
    const WINDOW: usize = super::dsp::RATE as usize / 10; // 100 ms
    const MIN_RMS: f32 = 0.063; // -24 dBFS
    const MAX_CREST: f32 = 2.0; // 6 dB (a sine is 1.41)
    const TRIP_WINDOWS: u32 = 15; // 1.5 s

    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Returns true when a loop is detected.
    pub(crate) fn feed(&mut self, buf: &[f32]) -> bool {
        for &x in buf {
            self.sum_sq += x * x;
            self.peak = self.peak.max(x.abs());
            self.n += 1;
            if self.n == Self::WINDOW {
                let rms = (self.sum_sq / self.n as f32).sqrt();
                let howl = rms > Self::MIN_RMS && self.peak < Self::MAX_CREST * rms;
                self.howl_windows = if howl { self.howl_windows + 1 } else { 0 };
                self.sum_sq = 0.0;
                self.peak = 0.0;
                self.n = 0;
                if self.howl_windows >= Self::TRIP_WINDOWS {
                    self.howl_windows = 0;
                    return true;
                }
            }
        }
        false
    }
}

// ── Output side ─────────────────────────────────────────────────────────────

/// Fill thresholds, in 48 kHz samples.
#[derive(Debug, Clone, Copy)]
pub struct Latency {
    /// Start (or restart after underrun) once this much is buffered.
    pub prefill: usize,
    /// Drift control steers the buffer towards this level.
    pub target: usize,
    /// Safety valve: drop down to `target` above this.
    pub max: usize,
}

impl Latency {
    const fn ms(ms: usize) -> usize {
        super::dsp::RATE as usize * ms / 1000
    }
    pub const NORMAL: Self = Self {
        prefill: Self::ms(20),
        target: Self::ms(30),
        max: Self::ms(120),
    };
    pub const LARGE: Self = Self {
        prefill: Self::ms(40),
        target: Self::ms(60),
        max: Self::ms(200),
    };
    /// Hear Myself: as little delay as the 10 ms processing blocks allow.
    pub const MONITOR: Self = Self {
        prefill: Self::ms(12),
        target: Self::ms(20),
        max: Self::ms(80),
    };
}

const MAX_DRIFT: f64 = 0.005;
const FILL_SMOOTHING: f32 = 0.02;
const FADE_SECONDS: f32 = 0.005;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputKind {
    Cable,
    Monitor,
}

pub struct OutputProc {
    channels: usize,
    resampler: LinearResampler,
    ring: HeapCons<f32>,
    latency: Latency,
    primed: bool,
    fill_avg: f32,
    gain: f32,
    fade_step: f32,
    last: f32,
    shared: Arc<Shared>,
    kind: OutputKind,
}

impl OutputProc {
    pub fn new(
        channels: u16,
        rate: u32,
        ring: HeapCons<f32>,
        latency: Latency,
        shared: Arc<Shared>,
        kind: OutputKind,
    ) -> Self {
        Self {
            channels: usize::from(channels.max(1)),
            resampler: LinearResampler::new(super::dsp::RATE, rate),
            ring,
            latency,
            primed: false,
            fill_avg: 0.0,
            gain: 0.0,
            fade_step: 1.0 / (rate.max(1) as f32 * FADE_SECONDS),
            last: 0.0,
            shared,
            kind,
        }
    }

    fn glitch(&self) {
        let counter = match self.kind {
            OutputKind::Cable => &self.shared.cable_xruns,
            OutputKind::Monitor => &self.shared.monitor_xruns,
        };
        counter.fetch_add(1, Relaxed);
    }

    fn fill<T>(&mut self, data: &mut [T])
    where
        T: Sample + FromSample<f32>,
    {
        let mut available = self.ring.occupied_len();
        if available > self.latency.max {
            self.ring.skip(available - self.latency.target);
            available = self.latency.target;
            self.fill_avg = available as f32;
            self.glitch();
        }

        if !self.primed {
            if available < self.latency.prefill {
                for frame in data.chunks_exact_mut(self.channels) {
                    self.gain = (self.gain - self.fade_step).max(0.0);
                    frame.fill(T::from_sample(self.last * self.gain));
                }
                return;
            }
            self.primed = true;
            self.fill_avg = available as f32;
        }

        // Clock-drift correction: play a hair faster when the buffer runs high,
        // slower when it runs low, so it neither drains nor overflows.
        self.fill_avg += FILL_SMOOTHING * (available as f32 - self.fill_avg);
        let target = self.latency.target as f32;
        let err = f64::from((self.fill_avg - target) / target);
        self.resampler
            .set_speed(1.0 + (MAX_DRIFT * err).clamp(-MAX_DRIFT, MAX_DRIFT));

        let mut dry = false;
        let mut played = 0.0f32;
        let ring = &mut self.ring;
        let last = &mut self.last;
        for frame in data.chunks_exact_mut(self.channels) {
            let y = self.resampler.pull(|| match ring.try_pop() {
                Some(v) if !dry => {
                    *last = v;
                    v
                }
                _ => {
                    dry = true;
                    *last
                }
            });
            self.gain = if dry {
                (self.gain - self.fade_step).max(0.0)
            } else {
                (self.gain + self.fade_step).min(1.0)
            };
            let v = (y * self.gain).clamp(-1.0, 1.0);
            played = played.max(v.abs());
            frame.fill(T::from_sample(v));
        }
        match self.kind {
            OutputKind::Cable => self.shared.cable_played_peak.raise(played),
            OutputKind::Monitor => self.shared.monitor_played_peak.raise(played),
        }
        if dry {
            self.primed = false;
            self.glitch();
        }
    }
}

// ── Stream builders ─────────────────────────────────────────────────────────

/// Only errors that mean the stream is dead are worth flagging; Windows also
/// reports harmless notices (e.g. an `Xrun` right after a stream opens).
pub fn is_fatal(kind: cpal::ErrorKind) -> bool {
    !matches!(
        kind,
        cpal::ErrorKind::Xrun | cpal::ErrorKind::DeviceChanged | cpal::ErrorKind::RealtimeDenied
    )
}

fn on_input_error(shared: Arc<Shared>) -> impl FnMut(cpal::Error) + Send + 'static {
    move |err| {
        if is_fatal(err.kind()) {
            shared.input_error.store(true, Relaxed);
        }
    }
}

fn on_output_error(
    shared: Arc<Shared>,
    kind: OutputKind,
) -> impl FnMut(cpal::Error) + Send + 'static {
    move |err| {
        if !is_fatal(err.kind()) {
            return;
        }
        match kind {
            OutputKind::Cable => shared.output_error.store(true, Relaxed),
            OutputKind::Monitor => shared.monitor_error.store(true, Relaxed),
        }
    }
}

fn build_in<T>(
    device: &cpal::Device,
    config: StreamConfig,
    mut proc: InputProc,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    device.build_input_stream::<T, _, _>(
        config,
        move |data: &[T], _| proc.process(data),
        on_input_error(shared),
        None,
    )
}

fn build_out<T>(
    device: &cpal::Device,
    config: StreamConfig,
    mut proc: OutputProc,
    shared: Arc<Shared>,
    kind: OutputKind,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
{
    device.build_output_stream::<T, _, _>(
        config,
        move |data: &mut [T], _| proc.fill(data),
        on_output_error(shared, kind),
        None,
    )
}

macro_rules! dispatch {
    ($fmt:expr, $f:ident, $($arg:expr),*) => {
        match $fmt {
            SampleFormat::F32 => $f::<f32>($($arg),*),
            SampleFormat::F64 => $f::<f64>($($arg),*),
            SampleFormat::I8 => $f::<i8>($($arg),*),
            SampleFormat::I16 => $f::<i16>($($arg),*),
            SampleFormat::I24 => $f::<I24>($($arg),*),
            SampleFormat::I32 => $f::<i32>($($arg),*),
            SampleFormat::I64 => $f::<i64>($($arg),*),
            SampleFormat::U8 => $f::<u8>($($arg),*),
            SampleFormat::U16 => $f::<u16>($($arg),*),
            SampleFormat::U24 => $f::<U24>($($arg),*),
            SampleFormat::U32 => $f::<u32>($($arg),*),
            SampleFormat::U64 => $f::<u64>($($arg),*),
            other => return Err(format!("unsupported sample format {other}")),
        }
        .map_err(|e| e.to_string())
    };
}

pub fn input_stream(
    device: &cpal::Device,
    format: SampleFormat,
    config: StreamConfig,
    proc: InputProc,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, String> {
    dispatch!(format, build_in, device, config, proc, shared)
}

pub fn output_stream(
    device: &cpal::Device,
    format: SampleFormat,
    config: StreamConfig,
    proc: OutputProc,
    shared: Arc<Shared>,
    kind: OutputKind,
) -> Result<cpal::Stream, String> {
    dispatch!(format, build_out, device, config, proc, shared, kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ringbuf::{HeapRb, traits::Split};

    fn proc_with_ring() -> (OutputProc, HeapProd<f32>) {
        let (prod, cons) = HeapRb::<f32>::new(RING_CAPACITY).split();
        let p = OutputProc::new(
            1,
            48_000,
            cons,
            Latency::NORMAL,
            Arc::new(Shared::new()),
            OutputKind::Monitor,
        );
        (p, prod)
    }

    fn sine(n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| 0.5 * (std::f32::consts::TAU * 200.0 * i as f32 / 48_000.0).sin())
            .collect()
    }

    #[test]
    fn no_clicks_on_start_or_underrun() {
        let (mut p, mut prod) = proc_with_ring();
        prod.push_slice(&sine(4_800));
        let mut out = Vec::new();
        let mut buf = [0.0f32; 480];
        for _ in 0..20 {
            p.fill(&mut buf);
            out.extend_from_slice(&buf);
        }
        let max_jump = out
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(max_jump < 0.02, "max jump {max_jump}");
        assert!(out.iter().skip(out.len() - 480).all(|&y| y == 0.0));
        assert!(p.shared.monitor_xruns.load(Relaxed) >= 1);
    }

    #[test]
    fn drift_correction_drains_excess_buffer() {
        let (mut p, mut prod) = proc_with_ring();
        let start = Latency::ms(90);
        prod.push_slice(&vec![0.1; start]);
        let mut buf = [0.0f32; 480];
        for _ in 0..1_000 {
            prod.push_slice(&[0.1; 480]);
            p.fill(&mut buf);
        }
        let level = p.ring.occupied_len();
        assert!(level < start - Latency::ms(20), "level {level} (start {start})");
        assert_eq!(p.shared.monitor_xruns.load(Relaxed), 0);
    }

    #[test]
    fn loop_guard_trips_on_howl_not_on_speech() {
        let mut g = LoopGuard::default();
        // 2 s of a loud 2 kHz tone: howl.
        let howl: Vec<f32> = (0..96_000)
            .map(|i| 0.5 * (std::f32::consts::TAU * 2_000.0 * i as f32 / 48_000.0).sin())
            .collect();
        assert!(g.feed(&howl));

        // 5 s of loud noise bursts with short pauses: speech-like.
        g.reset();
        let mut seed = 1u32;
        let speech: Vec<f32> = (0..240_000)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (seed >> 9) as f32 / (1u32 << 23) as f32 * 2.0 - 1.0;
                let talking = (i / 9_600) % 3 != 2;
                if talking { 0.5 * noise } else { 0.0 }
            })
            .collect();
        assert!(!g.feed(&speech));
    }

    #[test]
    fn downmix_survives_inverted_stereo_channel() {
        let mut d = Downmix::new(2, 48_000);
        let mut out = Vec::new();
        let tone = |i: usize| 0.5 * (i as f32 * 0.05).sin();
        let mut data = Vec::new();
        for i in 0..48_000 {
            data.push(tone(i));
            data.push(-tone(i));
        }
        for chunk in data.chunks(960) {
            out.clear();
            d.run(chunk, 2, &mut out);
        }
        let peak = out.iter().fold(0.0f32, |a, x| a.max(x.abs()));
        assert!(peak > 0.4, "inverted pair must not cancel, peak {peak}");

        // Ordinary correlated stereo stays averaged at full level.
        let mut d = Downmix::new(2, 48_000);
        let mut data = Vec::new();
        for i in 0..4_800 {
            data.push(tone(i));
            data.push(tone(i));
        }
        out.clear();
        d.run(&data, 2, &mut out);
        assert!(out.iter().zip(data.iter().step_by(2)).all(|(a, b)| (a - b).abs() < 1e-6));
    }

    #[test]
    fn harmless_notices_do_not_flag_errors() {
        use cpal::ErrorKind::*;
        for k in [Xrun, DeviceChanged, RealtimeDenied] {
            assert!(!is_fatal(k), "{k:?} must not flag the stream");
        }
        for k in [DeviceNotAvailable, StreamInvalidated, BackendError] {
            assert!(is_fatal(k), "{k:?} must flag the stream");
        }
    }
}
