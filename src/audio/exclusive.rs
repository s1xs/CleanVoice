//! WASAPI exclusive-mode microphone capture (cpal only does shared mode).
//!
//! Runs an event-driven capture loop on its own thread and feeds the same
//! [`InputProc`] the shared-mode cpal stream would. If the device refuses
//! exclusive mode, the `InputProc` is handed back so the caller can fall back
//! to shared mode without rebuilding anything else.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc,
    },
    thread::{self, JoinHandle},
};

use wasapi::{Direction, SampleType, StreamMode, WaveFormat};

use super::{params::Shared, stream::InputProc};

pub struct ExclusiveCapture {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pub format: String,
}

impl Drop for ExclusiveCapture {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    I16,
    I24Packed,
    I32,
    F32,
}

impl Kind {
    fn bytes(self) -> usize {
        match self {
            Kind::I16 => 2,
            Kind::I24Packed => 3,
            Kind::I32 | Kind::F32 => 4,
        }
    }
}

fn convert(kind: Kind, bytes: &[u8], out: &mut Vec<f32>) {
    out.clear();
    match kind {
        Kind::I16 => out.extend(
            bytes
                .chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32_768.0),
        ),
        Kind::I24Packed => out.extend(bytes.chunks_exact(3).map(|b| {
            (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0
        })),
        // 24-in-32 is left-justified, so full-scale i32 scaling covers both.
        Kind::I32 => out.extend(
            bytes
                .chunks_exact(4)
                .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0),
        ),
        Kind::F32 => out.extend(
            bytes
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        ),
    }
}

/// Formats to try, best first: the device's own format, then common ones.
fn candidates(device_fmt: Option<&WaveFormat>) -> Vec<(WaveFormat, Kind)> {
    let mut rates = vec![48_000usize, 44_100, 96_000];
    let mut chans = vec![1usize, 2];
    if let Some(f) = device_fmt {
        let r = f.get_samplespersec() as usize;
        let c = f.get_nchannels() as usize;
        rates.retain(|&x| x != r);
        rates.insert(0, r);
        chans.retain(|&x| x != c);
        chans.insert(0, c);
    }
    let mut out = Vec::new();
    for &rate in &rates {
        for &ch in &chans {
            for (store, valid, ty, kind) in [
                (32, 24, SampleType::Int, Kind::I32),
                (24, 24, SampleType::Int, Kind::I24Packed),
                (16, 16, SampleType::Int, Kind::I16),
                (32, 32, SampleType::Int, Kind::I32),
                (32, 32, SampleType::Float, Kind::F32),
            ] {
                out.push((WaveFormat::new(store, valid, ty, rate, ch, None), kind));
            }
        }
    }
    out
}

type Ready = Result<String, (String, InputProc)>;

/// Open `endpoint` (WASAPI endpoint id) exclusively. On failure `proc` comes
/// back untouched for the shared-mode fallback.
pub fn start(
    endpoint: String,
    mut proc: InputProc,
    shared: Arc<Shared>,
) -> Result<ExclusiveCapture, (String, InputProc)> {
    let stop = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = mpsc::channel::<Ready>();
    let stop_t = stop.clone();
    let spawn = thread::Builder::new()
        .name("mic-exclusive".into())
        .spawn(move || {
            let fail = |msg: String, proc: InputProc| {
                let _ = ready_tx.send(Err((msg, proc)));
            };
            let _ = wasapi::initialize_mta();
            let setup = (|| -> Result<_, String> {
                let en = wasapi::DeviceEnumerator::new().map_err(|e| e.to_string())?;
                let device = en.get_device(&endpoint).map_err(|e| e.to_string())?;
                let mut client = device.get_iaudioclient().map_err(|e| e.to_string())?;
                let device_fmt = device.get_device_format().ok();
                let (fmt, kind) = candidates(device_fmt.as_ref())
                    .into_iter()
                    .find_map(|(f, k)| client.is_supported_exclusive_with_quirks(&f).ok().map(|f| (f, k)))
                    .ok_or("no exclusive-mode format accepted")?;
                let (_, min_period) = client.get_device_period().map_err(|e| e.to_string())?;
                let period = client
                    .calculate_aligned_period_near(min_period.max(30_000), Some(128), &fmt)
                    .unwrap_or(min_period.max(30_000));
                let mode = StreamMode::EventsExclusive { period_hns: period };
                if let Err(e) = client.initialize_client(&fmt, Direction::Capture, mode, None) {
                    // Unaligned buffer: retry once with the size Windows suggests.
                    let frames = client.get_buffer_size().map_err(|_| e.to_string())?;
                    let aligned = wasapi::calculate_period_100ns(
                        frames as i64,
                        fmt.get_samplespersec() as i64,
                    );
                    client = device.get_iaudioclient().map_err(|e| e.to_string())?;
                    client
                        .initialize_client(
                            &fmt,
                            Direction::Capture,
                            StreamMode::EventsExclusive { period_hns: aligned },
                            None,
                        )
                        .map_err(|e2| format!("{e} / {e2}"))?;
                }
                let event = client.set_get_eventhandle().map_err(|e| e.to_string())?;
                let capture = client.get_audiocaptureclient().map_err(|e| e.to_string())?;
                let frames = client.get_buffer_size().map_err(|e| e.to_string())? as usize;
                client.start_stream().map_err(|e| e.to_string())?;
                Ok((client, event, capture, fmt, kind, frames))
            })();

            let (client, event, capture, fmt, kind, frames) = match setup {
                Ok(v) => v,
                Err(e) => return fail(e, proc),
            };
            let ch = fmt.get_nchannels();
            let rate = fmt.get_samplespersec();
            proc.reconfigure(ch, rate);
            let block = fmt.get_blockalign() as usize;
            let _ = ready_tx.send(Ok(format!(
                "{rate} Hz · {ch} ch · {}-bit · exclusive",
                kind.bytes() * 8
            )));

            let mut raw = vec![0u8; frames.max(1) * block * 2];
            let mut samples = Vec::with_capacity(frames * ch as usize * 2);
            while !stop_t.load(Relaxed) {
                if event.wait_for_event(200).is_err() {
                    continue;
                }
                match capture.read_from_device(&mut raw) {
                    Ok((n, _)) if n > 0 => {
                        convert(kind, &raw[..n as usize * block], &mut samples);
                        proc.process::<f32>(&samples);
                    }
                    Ok(_) => {}
                    Err(_) => {
                        shared.input_error.store(true, Relaxed);
                        break;
                    }
                }
            }
            let _ = client.stop_stream();
        });

    let thread = spawn.expect("cannot start the capture thread");
    match ready_rx.recv() {
        Ok(Ok(format)) => Ok(ExclusiveCapture {
            stop,
            thread: Some(thread),
            format,
        }),
        Ok(Err((msg, proc))) => {
            let _ = thread.join();
            Err((msg, proc))
        }
        Err(_) => {
            let _ = thread.join();
            panic!("exclusive capture thread died during setup")
        }
    }
}
