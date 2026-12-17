#![windows_subsystem = "windows"]

//! CleanVoice — mic processor.
//!
//! mic -> noise reduction -> gate -> 3-band EQ -> mix -> volume -> cable
//! with an optional zero-extra-latency Hear Myself monitor, a tray icon and
//! global hotkeys.

mod appicon;
mod audio;
mod config;
mod control;
mod dsp;
mod keybinds;
mod ui;
mod winsys;

use std::io::Write;
use std::sync::{Arc, Mutex, mpsc};

use audio::{Snapshot, devices, params::Shared};
use config::{Config, Preset};
use control::{Action, Event};
use dsp::lin_to_db;

const HELP: &str = "\
options
  --console                    run in the terminal instead of the window
  --list                       list audio endpoints
  --mic|--out|--monitor <name> pick endpoints (index, exact name or substring)
  --preset <name>              clean | flat | warm | broadcast
  --bass|--middle|--treble <0-100>
  --mix|--voice|--master <0-100>
  --nr <0-100>                 noise reduction amount
  --gate <dB>                  gate threshold (-60..-20)
  --mute                       start muted
  --hear                       start with Hear Myself on
  --large-buffer               bigger audio buffers (slower, safer)
  --exclusive                  open the mic in WASAPI exclusive mode
  --settings                   open the window on the Settings tab
  --no-tray                    no tray icon (closing the window quits)
  --no-hotkeys                 do not grab the global hotkeys
  --no-save                    do not write config.json on exit

console commands
  bass|middle|treble <0-100>   3-band EQ amount (0 = flat, 100 = +12 dB)
  mix <0-100>                  dry <-> EQ'd voice
  voice <0-100>                voice volume (pre-master)
  master <0-100>               master volume
  mute on|off|toggle           silence the cable
  nr on|off|<0-100>            noise reduction on/off or amount
  gate on|off|<dB>             noise gate on/off or threshold (-60..-20)
  hear on|off|toggle           Hear Myself monitor
  limiter on|off               output limiter
  preset <name>                clean | flat | warm | broadcast
  status                       levels, gate, stream info
  save                         write config.json
  devices                      list endpoints again
  help                         this text
  quit                         exit

hotkeys
  Ctrl+Shift+M  mute        Ctrl+Shift+H  hear myself
  Ctrl+Shift+N  noise reduction            Ctrl+Shift+P  cycle preset";

#[derive(Debug, Default)]
struct Args {
    list: bool,
    help: bool,
    mic: Option<String>,
    out: Option<String>,
    monitor: Option<String>,
    preset: Option<String>,
    large_buffer: bool,
    no_save: bool,
    no_tray: bool,
    no_hotkeys: bool,
    console: bool,
    autostart: bool,
    exclusive: bool,
    settings: bool,
    mute: bool,
    hear: bool,
    set: Vec<(String, f32)>,
}

impl Args {
    fn parse<I: Iterator<Item = String>>(mut it: I) -> Result<Self, String> {
        let mut a = Self::default();
        let next = |it: &mut I| it.next().ok_or("missing value");
        while let Some(arg) = it.next() {
            match arg.as_str() {
                "--list" | "-l" => a.list = true,
                "--help" | "-h" => a.help = true,
                "--large-buffer" => a.large_buffer = true,
                "--no-save" => a.no_save = true,
                "--no-tray" => a.no_tray = true,
                "--no-hotkeys" => a.no_hotkeys = true,
                "--console" => a.console = true,
                "--exclusive" => a.exclusive = true,
                "--settings" => a.settings = true,
                winsys::AUTOSTART_FLAG => a.autostart = true,
                "--mute" => a.mute = true,
                "--hear" => a.hear = true,
                "--mic" => a.mic = Some(next(&mut it)?),
                "--out" | "--cable" => a.out = Some(next(&mut it)?),
                "--monitor" | "--headphones" => a.monitor = Some(next(&mut it)?),
                "--preset" => a.preset = Some(next(&mut it)?),
                "--bass" => a.set.push(("bass".into(), parse_num(&next(&mut it)?)?)),
                "--middle" => a.set.push(("middle".into(), parse_num(&next(&mut it)?)?)),
                "--treble" => a.set.push(("treble".into(), parse_num(&next(&mut it)?)?)),
                "--mix" => a.set.push(("mix".into(), parse_num(&next(&mut it)?)?)),
                "--voice" => a.set.push(("voice".into(), parse_num(&next(&mut it)?)?)),
                "--master" => a.set.push(("master".into(), parse_num(&next(&mut it)?)?)),
                "--nr" => a.set.push(("nr".into(), parse_num(&next(&mut it)?)?)),
                "--gate" => a.set.push(("gate".into(), parse_num(&next(&mut it)?)?)),
                other => return Err(format!("unknown argument '{other}' (try --help)")),
            }
        }
        Ok(a)
    }
}

fn parse_num(s: &str) -> Result<f32, String> {
    s.parse().map_err(|_| format!("'{s}' is not a number"))
}

fn list_devices() {
    let host = cpal::default_host();
    let ins = devices::inputs(&host);
    let outs = devices::outputs(&host);
    println!("inputs");
    for (i, d) in ins.iter().enumerate() {
        println!("  [{i}] {}", d.name);
    }
    println!("outputs");
    for (i, d) in outs.iter().enumerate() {
        let tag = if devices::is_cable(&d.name) {
            "  <- cable"
        } else if devices::is_virtual_output(&d.name) {
            "  <- virtual"
        } else {
            ""
        };
        println!("  [{i}] {}{tag}", d.name);
    }
    if let Some(c) = devices::auto_pick_cable(&devices::cable_candidates(&outs)) {
        println!("auto cable: {}", c.name);
    }
    let hear = devices::monitor_candidates(&outs);
    if !hear.is_empty() {
        println!("hear myself candidates");
        for d in &hear {
            println!("  {}", d.name);
        }
    }
}

fn db_label(peak: f32) -> String {
    if peak < 1e-6 {
        "-inf".to_owned()
    } else {
        format!("{:+.1}", lin_to_db(peak))
    }
}

fn status(engine: &audio::Engine, cfg: &Config) {
    let s: Snapshot = engine.snapshot();
    println!("in  {}", db_label(s.in_peak));
    println!("out {}", db_label(s.out_peak));
    println!(
        "gate {}  nr {}  {}",
        if s.gate_open { "open" } else { "closed" },
        if cfg.nr_on { "on" } else { "off" },
        if cfg.muted { "MUTED" } else { "live" }
    );
    println!(
        "eq bass {:.0} mid {:.0} treble {:.0}  mix {:.0}  voice {:.0}  master {:.0}",
        cfg.bass, cfg.middle, cfg.treble, cfg.mix, cfg.voice_volume, cfg.master_volume
    );
    println!(
        "cable xruns {}  monitor xruns {}",
        s.cable_xruns, s.monitor_xruns
    );
    let sh = engine.shared();
    println!(
        "played: cable {}  hear myself {}",
        db_label(sh.cable_played_peak.take()),
        db_label(sh.monitor_played_peak.take())
    );
    if s.input_error || s.output_error || s.monitor_error {
        println!(
            "errors: input {} output {} monitor {}",
            s.input_error, s.output_error, s.monitor_error
        );
    }
}

pub(crate) fn set_control(cfg: &mut Config, shared: &Shared, key: &str, value: &str) -> Result<(), String> {
    let toggle = |v: &str| -> Result<bool, String> {
        match v {
            "on" | "1" | "true" => Ok(true),
            "off" | "0" | "false" => Ok(false),
            "toggle" => Ok(false),
            other => Err(format!("expected on/off, got '{other}'")),
        }
    };
    match key {
        "bass" | "b" => cfg.bass = parse_num(value)?.clamp(0.0, 100.0),
        "middle" | "mid" | "m" => cfg.middle = parse_num(value)?.clamp(0.0, 100.0),
        "treble" | "tre" | "t" => cfg.treble = parse_num(value)?.clamp(0.0, 100.0),
        "mix" => cfg.mix = parse_num(value)?.clamp(0.0, 100.0),
        "voice" | "voice_volume" => cfg.voice_volume = parse_num(value)?.clamp(0.0, 100.0),
        "master" | "master_volume" => cfg.master_volume = parse_num(value)?.clamp(0.0, 100.0),
        "mute" => {
            cfg.muted = if value == "toggle" {
                !cfg.muted
            } else {
                toggle(value)?
            }
        }
        "hear" | "monitor" => {
            cfg.hear_myself = if value == "toggle" {
                !cfg.hear_myself
            } else {
                toggle(value)?
            }
        }
        "limiter" => {
            cfg.limiter_on = if value == "toggle" {
                !cfg.limiter_on
            } else {
                toggle(value)?
            }
        }
        "gate" => {
            if let Ok(on) = toggle(value) {
                cfg.gate_on = on;
            } else {
                let db = parse_num(value)?.clamp(-60.0, -20.0);
                cfg.gate_threshold_db = db;
                cfg.gate_on = true;
            }
        }
        "nr" => {
            if let Ok(on) = toggle(value) {
                cfg.nr_on = on;
            } else {
                cfg.nr_level = parse_num(value)?.clamp(0.0, 100.0);
                cfg.nr_on = cfg.nr_level > 0.0;
            }
        }
        "preset" => {
            let p = Preset::parse(value).ok_or_else(|| {
                format!(
                    "unknown preset '{value}' (try {})",
                    Preset::NAMES.join(", ")
                )
            })?;
            cfg.apply_preset(p);
        }
        other => return Err(format!("unknown control '{other}'")),
    }
    cfg.push_to(shared);
    Ok(())
}

pub(crate) fn engine_options(cfg: &Config) -> audio::EngineOptions {
    audio::EngineOptions {
        large_buffer: cfg.large_buffer,
        exclusive: cfg.exclusive_mode,
    }
}

fn open_engine(
    mic: &devices::DeviceEntry,
    out: &devices::DeviceEntry,
    monitor: Option<&devices::DeviceEntry>,
    cfg: &Config,
    shared: &Arc<Shared>,
) -> Result<audio::Engine, String> {
    audio::Engine::start(mic, out, monitor, engine_options(cfg), shared.clone())
}

fn print_streams(engine: &audio::Engine) {
    println!(
        "  mic   {}  [{}]",
        engine.input_info.name, engine.input_info.format
    );
    println!(
        "  cable {}  [{}]",
        engine.cable_info.name, engine.cable_info.format
    );
    match &engine.monitor_info {
        Some(m) => println!("  hear  {}  [{}]", m.name, m.format),
        None => println!("  hear  off"),
    }
}

fn action_label(a: Action, cfg: &Config) -> String {
    match a {
        Action::Mute => format!("mute {}", if cfg.muted { "on" } else { "off" }),
        Action::Hear => format!("hear {}", if cfg.hear_myself { "on" } else { "off" }),
        Action::Nr => format!("noise reduction {}", if cfg.nr_on { "on" } else { "off" }),
        Action::Preset(_) => format!(
            "preset bass {:.0} mid {:.0} treble {:.0} nr {:.0} gate {:.0} dB",
            cfg.bass, cfg.middle, cfg.treble, cfg.nr_level, cfg.gate_threshold_db
        ),
        Action::Show => "show".to_owned(),
        Action::Quit => "quit".to_owned(),
    }
}

fn main() {
    let args = match Args::parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };

    if args.help {
        println!("{HELP}");
        return;
    }
    if args.list {
        list_devices();
        return;
    }
    // One CleanVoice at a time: a second launch (taskbar, shortcut, exe)
    // brings the running window up instead. A login autostart just exits.
    let show_signal = if args.console {
        None
    } else {
        match winsys::single_instance(!args.autostart) {
            winsys::Instance::First(h) => h,
            winsys::Instance::Running => return,
        }
    };
    if args.autostart && !args.console {
        // Started from the Windows Run key: no console window at login.
        winsys::detach_console();
    }

    let mut cfg = Config::load();
    if let Some(name) = &args.preset {
        match Preset::parse(name) {
            Some(p) => cfg.apply_preset(p),
            None => {
                eprintln!("unknown preset '{name}' (try {})", Preset::NAMES.join(", "));
                std::process::exit(2);
            }
        }
    }
    if let Some(v) = &args.mic {
        cfg.mic = Some(v.clone());
    }
    if let Some(v) = &args.out {
        cfg.out = Some(v.clone());
    }
    if let Some(v) = &args.monitor {
        cfg.monitor = Some(v.clone());
    }
    if args.large_buffer {
        cfg.large_buffer = true;
    }
    if args.exclusive {
        cfg.exclusive_mode = true;
    }
    if args.mute {
        cfg.muted = true;
    }
    if args.hear {
        cfg.hear_myself = true;
    }

    let shared = Arc::new(Shared::new());
    for (k, v) in &args.set {
        if let Err(e) = set_control(&mut cfg, &shared, k, &v.to_string()) {
            eprintln!("{e}");
            std::process::exit(2);
        }
    }
    cfg.push_to(&shared);

    let endpoints = match config::resolve_endpoints(&cfg) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{e}");
            eprintln!("run `cleanvoice --list` to see the endpoints");
            std::process::exit(1);
        }
    };

    for n in &endpoints.notes {
        eprintln!("{n}");
    }
    let config::Endpoints {
        mic,
        out,
        monitor,
        notes: mut startup_notes,
    } = endpoints;

    let engine = match open_engine(&mic, &out, monitor.as_ref(), &cfg, &shared) {
        Ok(e) => {
            for n in &e.notes {
                eprintln!("{n}");
            }
            Some(e)
        }
        Err(e) => {
            eprintln!("audio: {e}");
            std::process::exit(1);
        }
    };

    let (tx, rx) = mpsc::channel::<Event>();
    control::spawn_stdin(tx.clone());
    if let Some(event) = show_signal {
        let tx = tx.clone();
        winsys::on_show_request(event, move || {
            let _ = tx.send(Event::Action(control::Action::Show));
            control::wake_ui();
        });
    }
    let mut tray_up = false;
    if !args.no_tray || !args.no_hotkeys {
        match control::spawn(tx.clone(), shared.clone(), !args.no_hotkeys, !args.no_tray) {
            Ok(notes) => {
                tray_up = !args.no_tray;
                for n in notes {
                    eprintln!("{n}");
                }
            }
            Err(e) => eprintln!("tray/hotkeys: {e}"),
        }
    }
    if !args.no_hotkeys
        && let Err(e) = keybinds::spawn(tx.clone(), shared.clone(), cfg.hear_keybind, cfg.mute_keybind)
    {
        eprintln!("{e}");
        startup_notes.push(e);
    }
    let watched: control::Watched = Arc::new(Mutex::new(
        [Some(&mic), Some(&out), monitor.as_ref()]
            .into_iter()
            .flatten()
            .map(|d| d.id.clone())
            .collect(),
    ));
    control::spawn_endpoint_watcher(tx.clone(), watched.clone());

    if args.console {
        run_console(cfg, shared, engine, rx, mic, out, monitor, &args);
    } else {
        ui::run(ui::Launch {
            cfg,
            shared,
            engine,
            events: rx,
            mic,
            out,
            monitor,
            tray_up,
            save_enabled: !args.no_save,
            watched,
            notes: startup_notes,
            open_settings: args.settings,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn run_console(
    mut cfg: Config,
    shared: Arc<Shared>,
    mut engine: Option<audio::Engine>,
    rx: mpsc::Receiver<Event>,
    mic: devices::DeviceEntry,
    out: devices::DeviceEntry,
    monitor: Option<devices::DeviceEntry>,
    args: &Args,
) {
    println!("CleanVoice");
    if let Some(e) = &engine {
        print_streams(e);
    }
    println!(
        "  preset bass {:.0} mid {:.0} treble {:.0} · nr {:.0} · gate {:.0} dB",
        cfg.bass, cfg.middle, cfg.treble, cfg.nr_level, cfg.gate_threshold_db
    );
    if !args.no_hotkeys {
        println!("  hotkeys Ctrl+Shift+M mute · H hear · N noise reduction · P preset");
    }
    if !args.no_tray {
        println!("  tray icon created");
    }
    println!("type `help` for controls\n");

    for event in rx {
        match event {
            Event::Line(line) => {
                cfg.pull_from(&shared);
                let mut parts = line.split_whitespace();
                let Some(cmd) = parts.next() else { continue };
                let cmd = cmd.to_lowercase();
                let rest: Vec<&str> = parts.collect();
                let result = match cmd.as_str() {
                    "quit" | "exit" | "q" => break,
                    "help" | "?" => {
                        println!("{HELP}");
                        Ok(())
                    }
                    "status" | "s" => {
                        if let Some(e) = &engine {
                            status(e, &cfg);
                        } else {
                            println!("audio stopped (endpoint missing)");
                        }
                        Ok(())
                    }
                    "devices" | "list" => {
                        list_devices();
                        Ok(())
                    }
                    "save" => {
                        match cfg.save() {
                            Ok(()) => println!("saved {}", Config::path().display()),
                            Err(e) => eprintln!("save failed: {e}"),
                        }
                        Ok(())
                    }
                    other => match rest.first() {
                        Some(value) => set_control(&mut cfg, &shared, other, value),
                        None => Err(format!("'{other}' needs a value")),
                    },
                };
                if let Err(e) = result {
                    eprintln!("{e}");
                }
                let _ = std::io::stdout().flush();
            }
            Event::Action(action) => {
                if action == Action::Quit {
                    break;
                }
                cfg.pull_from(&shared);
                if action != Action::Show {
                    println!("{}", action_label(action, &cfg));
                }
            }
            Event::EndpointsLost => {
                if engine.take().is_some() {
                    println!("audio endpoint lost — waiting for it to come back");
                }
            }
            Event::EndpointsBack => {
                if engine.is_none() {
                    match open_engine(&mic, &out, monitor.as_ref(), &cfg, &shared) {
                        Ok(e) => {
                            print_streams(&e);
                            engine = Some(e);
                        }
                        Err(e) => eprintln!("rebuild failed: {e}"),
                    }
                }
            }
            Event::StdinClosed => {}
        }
    }

    if !args.no_save {
        cfg.pull_from(&shared);
        let _ = cfg.save();
    }
}
