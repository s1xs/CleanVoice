//! Audio engine: one mic input, one cable output, optional monitor output.

pub mod devices;
pub mod exclusive;
pub mod params;
pub mod pipeline;
pub mod stream;

pub mod dsp {
    pub use crate::dsp::*;
}

use std::sync::{Arc, atomic::Ordering::Relaxed};

use cpal::traits::{DeviceTrait, StreamTrait};
use ringbuf::{
    HeapCons, HeapProd, HeapRb,
    traits::Split,
};

use self::{
    devices::DeviceEntry,
    params::Shared,
    pipeline::Pipeline,
    stream::{Latency, OutputKind, OutputProc},
};

#[derive(Debug, Clone)]
pub struct StreamInfo {
    pub name: String,
    pub format: String,
}

fn describe(cfg: &cpal::SupportedStreamConfig) -> String {
    format!(
        "{} Hz · {} ch · {}",
        cfg.sample_rate(),
        cfg.channels(),
        cfg.sample_format()
    )
}

fn new_ring() -> (HeapProd<f32>, HeapCons<f32>) {
    HeapRb::<f32>::new(stream::RING_CAPACITY).split()
}

/// How to open the streams.
#[derive(Debug, Clone, Copy, Default)]
pub struct EngineOptions {
    /// "Eliminate popping": bigger buffers on every output.
    pub large_buffer: bool,
    /// "Mic exclusive mode": WASAPI exclusive capture, shared as fallback.
    pub exclusive: bool,
}

/// Held only so dropping the engine stops capture.
#[allow(dead_code)]
enum Input {
    Shared(cpal::Stream),
    Exclusive(exclusive::ExclusiveCapture),
}

pub struct Engine {
    // Field order = drop order: mic first, then monitor, then cable.
    _input: Input,
    _monitor: Option<cpal::Stream>,
    _cable: cpal::Stream,
    pub input_info: StreamInfo,
    pub cable_info: StreamInfo,
    pub monitor_info: Option<StreamInfo>,
    /// Things the user should know (fallbacks taken while opening).
    pub notes: Vec<String>,
    pub exclusive_active: bool,
    shared: Arc<Shared>,
}

impl Engine {
    /// Open the cable, the optional monitor, then the mic. The cable comes
    /// first so a missing virtual device fails before any capture starts.
    pub fn start(
        mic: &DeviceEntry,
        cable: &DeviceEntry,
        monitor: Option<&DeviceEntry>,
        opts: EngineOptions,
        shared: Arc<Shared>,
    ) -> Result<Self, String> {
        let host = cpal::default_host();
        let mut notes = Vec::new();

        let open_output = |entry: &DeviceEntry,
                           consumer: HeapCons<f32>,
                           kind: OutputKind,
                           latency: Latency|
         -> Result<(cpal::Stream, StreamInfo), String> {
            let device = devices::find(&host, &entry.id).ok_or("output device not found")?;
            let cfg = device.default_output_config().map_err(|e| e.to_string())?;
            let stream = stream::output_stream(
                &device,
                cfg.sample_format(),
                cfg.config(),
                OutputProc::new(
                    cfg.channels(),
                    cfg.sample_rate(),
                    consumer,
                    latency,
                    shared.clone(),
                    kind,
                ),
                shared.clone(),
                kind,
            )?;
            stream.play().map_err(|e| e.to_string())?;
            Ok((
                stream,
                StreamInfo {
                    name: entry.name.clone(),
                    format: describe(&cfg),
                },
            ))
        };

        shared.output_error.store(false, Relaxed);
        let (cable_prod, cable_cons) = new_ring();
        let cable_latency = if opts.large_buffer {
            Latency::LARGE
        } else {
            Latency::NORMAL
        };
        let (cable_stream, cable_info) = open_output(cable, cable_cons, OutputKind::Cable, cable_latency)
            .map_err(|e| format!("virtual cable: {e}"))?;

        // Hear Myself always gets a stream when there is a device for it, so
        // the toggle works instantly; the mic only feeds it while it is on.
        // A monitor that fails to open must not take the mic down with it.
        shared.monitor_error.store(false, Relaxed);
        let monitor_latency = if opts.large_buffer {
            Latency::LARGE
        } else {
            Latency::MONITOR
        };
        let (monitor_stream, monitor_prod, monitor_info) = match monitor {
            Some(entry) => {
                let (prod, cons) = new_ring();
                match open_output(entry, cons, OutputKind::Monitor, monitor_latency) {
                    Ok((stream, info)) => (Some(stream), Some(prod), Some(info)),
                    Err(e) => {
                        notes.push(format!("Hear Myself can't use \"{}\": {e}", entry.name));
                        (None, None, None)
                    }
                }
            }
            None => {
                notes.push("Hear Myself: no headphones or speakers found".into());
                (None, None, None)
            }
        };

        let mic_device = devices::find(&host, &mic.id).ok_or("microphone not found")?;
        let mic_cfg = mic_device
            .default_input_config()
            .map_err(|e| format!("microphone: {e}"))?;
        shared.input_error.store(false, Relaxed);
        let mut proc = stream::InputProc::new(
            mic_cfg.channels(),
            mic_cfg.sample_rate(),
            Pipeline::new(shared.clone()),
            cable_prod,
            monitor_prod,
            shared.clone(),
        );

        if opts.exclusive {
            let endpoint = crate::winsys::endpoint_id(&mic.id).to_owned();
            match exclusive::start(endpoint, proc, shared.clone()) {
                Ok(capture) => {
                    let format = capture.format.clone();
                    return Ok(Self {
                        _input: Input::Exclusive(capture),
                        _monitor: monitor_stream,
                        _cable: cable_stream,
                        input_info: StreamInfo {
                            name: mic.name.clone(),
                            format,
                        },
                        cable_info,
                        monitor_info,
                        notes,
                        exclusive_active: true,
                        shared,
                    });
                }
                Err((why, back)) => {
                    notes.push(format!(
                        "\"{}\" won't open in exclusive mode ({why}), so it's running in shared mode.",
                        mic.name
                    ));
                    proc = back;
                }
            }
        }

        let input_stream = stream::input_stream(
            &mic_device,
            mic_cfg.sample_format(),
            mic_cfg.config(),
            proc,
            shared.clone(),
        )
        .map_err(|e| format!("microphone: {e}"))?;
        input_stream.play().map_err(|e| format!("microphone: {e}"))?;

        Ok(Self {
            _input: Input::Shared(input_stream),
            _monitor: monitor_stream,
            _cable: cable_stream,
            input_info: StreamInfo {
                name: mic.name.clone(),
                format: describe(&mic_cfg),
            },
            cable_info,
            monitor_info,
            notes,
            exclusive_active: false,
            shared,
        })
    }

    pub fn shared(&self) -> &Shared {
        &self.shared
    }

    /// Peak levels and health, for the status line.
    pub fn snapshot(&self) -> Snapshot {
        let s = &self.shared;
        Snapshot {
            in_peak: s.in_peak.take(),
            out_peak: s.out_peak.take(),
            gate_open: s.gate_open.load(Relaxed),
            cable_xruns: s.cable_xruns.load(Relaxed),
            monitor_xruns: s.monitor_xruns.load(Relaxed),
            input_error: s.input_error.load(Relaxed),
            output_error: s.output_error.load(Relaxed),
            monitor_error: s.monitor_error.load(Relaxed),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Snapshot {
    pub in_peak: f32,
    pub out_peak: f32,
    pub gate_open: bool,
    pub cable_xruns: u32,
    pub monitor_xruns: u32,
    pub input_error: bool,
    pub output_error: bool,
    pub monitor_error: bool,
}
