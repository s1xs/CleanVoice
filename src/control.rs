//! Tray icon and global hotkeys, plus the endpoint watcher.
//!
//! The tray and the hotkeys live on their own thread with a message loop.
//! Hotkeys are registered with `RegisterHotKey`, so they never swallow input
//! and cost nothing while idle; the tray menu is a muda menu whose events
//! arrive through the same pump.

use std::{
    sync::{Arc, Mutex, OnceLock, mpsc},
    thread,
    time::Duration,
};

use std::sync::atomic::Ordering::Relaxed;

use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent,
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};
use windows::Win32::UI::{
    Input::KeyboardAndMouse::{
        MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey,
    },
    WindowsAndMessaging::{
        DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage, WM_HOTKEY,
    },
};

use crate::{audio::params::Shared, config::Preset};

/// Something the user asked for outside the console.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Show,
    Mute,
    Hear,
    Nr,
    Preset(Preset),
    Quit,
}

/// Everything the main loop reacts to.
#[derive(Debug)]
pub enum Event {
    /// A line typed into the console.
    Line(String),
    /// Tray or hotkey.
    Action(Action),
    /// A watched endpoint disappeared.
    EndpointsLost,
    /// Every watched endpoint is present again (sent repeatedly so a failed
    /// rebuild retries).
    EndpointsBack,
    /// Console input ended.
    StdinClosed,
}

const HK_MUTE: i32 = 1;
const HK_HEAR: i32 = 2;
const HK_NR: i32 = 3;
const HK_PRESET: i32 = 4;

const VK_M: u32 = 0x4D;
const VK_H: u32 = 0x48;
const VK_N: u32 = 0x4E;
const VK_P: u32 = 0x50;

/// The window's egui context, so other threads can wake it while hidden.
static UI_CTX: OnceLock<eframe::egui::Context> = OnceLock::new();

pub fn set_ui_context(ctx: eframe::egui::Context) {
    let _ = UI_CTX.set(ctx);
}

/// Make the window run its logic now (it may be hidden in the tray).
pub fn wake_ui() {
    if let Some(ctx) = UI_CTX.get() {
        ctx.request_repaint();
    }
}

/// Flip the atomics; the main loop only mirrors them into the config.
pub(crate) fn apply(action: Action, shared: &Shared) {
    match action {
        Action::Show => {}
        Action::Mute => {
            let v = !shared.muted.load(Relaxed);
            shared.muted.store(v, Relaxed);
        }
        Action::Hear => {
            let v = !shared.hear_myself.load(Relaxed);
            shared.hear_myself.store(v, Relaxed);
        }
        Action::Nr => {
            let v = !shared.nr_on.load(Relaxed);
            shared.nr_on.store(v, Relaxed);
        }
        Action::Preset(p) => p.apply_to(shared),
        Action::Quit => {}
    }
}

fn make_icon(muted: bool) -> Icon {
    if let Some((mut rgba, w, h)) = crate::appicon::rgba(32) {
        if muted {
            crate::appicon::add_muted_badge(&mut rgba, w, h);
        }
        if let Ok(icon) = Icon::from_rgba(rgba, w, h) {
            return icon;
        }
    }
    const W: u32 = 16;
    let (r, g, b) = if muted {
        (224, 90, 90)
    } else {
        (88, 205, 150)
    };
    let mut rgba = vec![0u8; (W * W * 4) as usize];
    let mut put = |x: u32, y: u32| {
        let i = ((y * W + x) * 4) as usize;
        rgba[i] = r;
        rgba[i + 1] = g;
        rgba[i + 2] = b;
        rgba[i + 3] = 255;
    };
    // A 16 px microphone: capsule, stem, base.
    for y in 2..=9 {
        for x in 6..=9 {
            put(x, y);
        }
    }
    for y in 10..=11 {
        for x in 7..=8 {
            put(x, y);
        }
    }
    for x in 4..=11 {
        put(x, 12);
    }
    Icon::from_rgba(rgba, W, W).expect("16x16 RGBA is a valid icon")
}

fn register_hotkeys() -> Vec<String> {
    let mut notes = Vec::new();
    let mods = MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT;
    for (id, vk, label) in [
        (HK_MUTE, VK_M, "Ctrl+Shift+M (mute)"),
        (HK_HEAR, VK_H, "Ctrl+Shift+H (hear myself)"),
        (HK_NR, VK_N, "Ctrl+Shift+N (noise reduction)"),
        (HK_PRESET, VK_P, "Ctrl+Shift+P (cycle preset)"),
    ] {
        // SAFETY: plain Win32 registration on the calling thread.
        if unsafe { RegisterHotKey(None, id, mods, vk) }.is_err() {
            notes.push(format!("hotkey {label} is already taken"));
        }
    }
    notes
}

/// Start the tray/hotkey thread. Blocks until setup finished so the caller can
/// print the notes before the first line of console input.
pub fn spawn(
    events: mpsc::Sender<Event>,
    shared: Arc<Shared>,
    hotkeys: bool,
    tray: bool,
) -> Result<Vec<String>, String> {
    let (ready_tx, ready_rx) = mpsc::channel();
    thread::Builder::new()
        .name("tray-hotkeys".into())
        .spawn(move || {
            let mut notes = Vec::new();
            if hotkeys {
                notes.extend(register_hotkeys());
            }
            let tray = if tray {
                match build_tray(events.clone(), shared.clone()) {
                    Ok(t) => Some(t),
                    Err(e) => {
                        notes.push(format!("tray icon unavailable: {e}"));
                        None
                    }
                }
            } else {
                None
            };
            if ready_tx.send(Ok(notes)).is_err() {
                return;
            }

            let mut preset_idx = 0usize;
            let mut msg = MSG::default();
            loop {
                while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() } {
                    if msg.message == WM_HOTKEY {
                        let action = match msg.wParam.0 as i32 {
                            HK_MUTE => Some(Action::Mute),
                            HK_HEAR => Some(Action::Hear),
                            HK_NR => Some(Action::Nr),
                            HK_PRESET => {
                                let p = Preset::ALL[preset_idx % Preset::ALL.len()];
                                preset_idx += 1;
                                Some(Action::Preset(p))
                            }
                            _ => None,
                        };
                        if let Some(a) = action {
                            apply(a, &shared);
                            let _ = events.send(Event::Action(a));
                            wake_ui();
                        }
                    } else {
                        unsafe {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                }

                if let Some(t) = &tray {
                    t.items.sync(&shared);
                }
                thread::sleep(Duration::from_millis(40));
            }
        })
        .map_err(|e| e.to_string())?;
    ready_rx.recv().map_err(|e| e.to_string())?
}

struct TrayItems {
    mute: CheckMenuItem,
    hear: CheckMenuItem,
    nr: CheckMenuItem,
    icon: tray_icon::TrayIcon,
    icon_muted: std::cell::Cell<bool>,
}

impl TrayItems {
    fn sync(&self, shared: &Shared) {
        let set = |item: &CheckMenuItem, on: bool| {
            if item.is_checked() != on {
                item.set_checked(on);
            }
        };
        let muted = shared.muted.load(Relaxed);
        set(&self.mute, muted);
        set(&self.hear, shared.hear_myself.load(Relaxed));
        set(&self.nr, shared.nr_on.load(Relaxed));
        if self.icon_muted.replace(muted) != muted {
            let _ = self.icon.set_icon(Some(make_icon(muted)));
            let _ = self.icon.set_tooltip(Some(if muted {
                "CleanVoice (muted)"
            } else {
                "CleanVoice"
            }));
        }
    }
}

struct Tray {
    items: TrayItems,
}

fn build_tray(events: mpsc::Sender<Event>, shared: Arc<Shared>) -> Result<Tray, String> {
    let show = MenuItem::new("Open", true, None);
    let mute = CheckMenuItem::new("Mute voice", true, false, None);
    let hear = CheckMenuItem::new("Hear myself", true, false, None);
    let nr = CheckMenuItem::new("Noise reduction", true, true, None);
    let cycle = MenuItem::new("Cycle preset", true, None);
    let clean = MenuItem::new("Preset: Clean", true, None);
    let warm = MenuItem::new("Preset: Warm", true, None);
    let broadcast = MenuItem::new("Preset: Broadcast", true, None);
    let flat = MenuItem::new("Preset: Flat", true, None);
    let quit = MenuItem::new("Quit CleanVoice", true, None);

    let menu = Menu::new();
    menu.append_items(&[
        &show,
        &PredefinedMenuItem::separator(),
        &hear,
        &mute,
        &nr,
        &PredefinedMenuItem::separator(),
        &clean,
        &warm,
        &broadcast,
        &flat,
        &cycle,
        &PredefinedMenuItem::separator(),
        &quit,
    ])
    .map_err(|e| e.to_string())?;

    let ids = [
        (show.id().clone(), Action::Show),
        (mute.id().clone(), Action::Mute),
        (hear.id().clone(), Action::Hear),
        (nr.id().clone(), Action::Nr),
        (clean.id().clone(), Action::Preset(Preset::Clean)),
        (warm.id().clone(), Action::Preset(Preset::Warm)),
        (broadcast.id().clone(), Action::Preset(Preset::Broadcast)),
        (flat.id().clone(), Action::Preset(Preset::Flat)),
        (cycle.id().clone(), Action::Preset(Preset::Clean)),
        (quit.id().clone(), Action::Quit),
    ];
    // The menu must flip the atomics itself (as the hotkeys do): the audio
    // thread only reads those, the window just mirrors them.
    let menu_events = events.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
        if let Some((_, action)) = ids.iter().find(|(id, _)| *id == e.id) {
            apply(*action, &shared);
            let _ = menu_events.send(Event::Action(*action));
            wake_ui();
        }
    })));

    let clicks = events.clone();
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| match e {
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        }
        | TrayIconEvent::DoubleClick {
            button: MouseButton::Left,
            ..
        } => {
            let _ = clicks.send(Event::Action(Action::Show));
            wake_ui();
        }
        _ => {}
    }));

    let icon = TrayIconBuilder::new()
        .with_icon(make_icon(false))
        .with_tooltip("CleanVoice")
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()
        .map_err(|e| e.to_string())?;

    Ok(Tray {
        items: TrayItems {
            mute,
            hear,
            nr,
            icon,
            icon_muted: std::cell::Cell::new(false),
        },
    })
}

/// Device ids the endpoint watcher checks; the window updates it whenever
/// the user picks another mic or output.
pub type Watched = Arc<Mutex<Vec<String>>>;

/// Watch the endpoints and report loss/recovery.
///
/// `EndpointsBack` repeats while everything is present, so a rebuild that
/// failed (device still initialising) is retried on the next tick.
pub fn spawn_endpoint_watcher(events: mpsc::Sender<Event>, watched: Watched) {
    thread::Builder::new()
        .name("endpoint-watch".into())
        .spawn(move || {
            let host = cpal::default_host();
            let present = || {
                let ids = watched.lock().map(|v| v.clone()).unwrap_or_default();
                ids.iter()
                    .all(|id| crate::audio::devices::find(&host, id).is_some())
            };
            let mut lost = false;
            loop {
                thread::sleep(Duration::from_secs(2));
                if present() {
                    lost = false;
                    let _ = events.send(Event::EndpointsBack);
                } else if !lost {
                    lost = true;
                    let _ = events.send(Event::EndpointsLost);
                }
                wake_ui();
            }
        })
        .ok();
}

/// Read stdin on its own thread so the main loop can react to tray events.
pub fn spawn_stdin(events: mpsc::Sender<Event>) {    thread::Builder::new()
        .name("stdin".into())
        .spawn(move || {
            use std::io::BufRead;
            let stdin = std::io::stdin();
            for line in stdin.lock().lines() {
                let Ok(line) = line else { break };
                if events.send(Event::Line(line)).is_err() {
                    return;
                }
            }
            let _ = events.send(Event::StdinClosed);
        })
        .ok();
}
