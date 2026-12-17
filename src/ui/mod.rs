//! The window: a Voice tab (cards, meters and faders) and a Settings tab.

mod settings;
mod theme;
mod widgets;

use std::{
    sync::{Arc, atomic::Ordering::Relaxed, mpsc},
    time::{Duration, Instant},
};

use eframe::egui::{
    self, Align, Align2, Color32, FontId, Layout, RichText, Sense, Ui, pos2, vec2,
};

use crate::{
    audio::{Engine, devices::DeviceEntry, params::Shared},
    config::{self, Config, Preset},
    control::{self, Action, Event, Watched},
    keybinds,
    dsp::{eq::slider_to_db, lin_to_db},
};

const SAVE_EVERY: Duration = Duration::from_secs(5);
const FRAME_MS: u64 = 16;
const LABEL_W: f32 = 122.0;
const VALUE_W: f32 = 46.0;

#[derive(Debug, Default)]
struct Meters {
    in_db: f32,
    out_db: f32,
    in_hold: f32,
    out_hold: f32,
    gate_open: bool,
    xruns: u32,
    error: bool,
}

fn glide(cur: &mut f32, target: f32) {
    let k = if target > *cur { 0.6 } else { 0.14 };
    *cur += (target - *cur) * k;
}

fn to_db(peak: f32) -> f32 {
    if peak <= 1e-6 {
        -60.0
    } else {
        lin_to_db(peak).clamp(-60.0, 0.0)
    }
}

fn text_at(ui: &Ui, pos: egui::Pos2, align: Align2, text: &str, size: f32, color: Color32) {
    ui.painter().text(pos, align, text, FontId::monospace(size), color);
}

fn param_row(
    ui: &mut Ui,
    label: &str,
    value: &mut f32,
    min: f32,
    max: f32,
    suffix: &str,
    switch: Option<&mut bool>,
) {
    let enabled = switch.as_ref().is_none_or(|on| **on);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (lcol, _) = ui.allocate_exact_size(vec2(LABEL_W, 22.0), Sense::hover());
        text_at(
            ui,
            pos2(lcol.left(), lcol.center().y),
            Align2::LEFT_CENTER,
            label,
            theme::SIZE_BODY,
            if enabled { theme::TEXT } else { theme::DIM },
        );
        match switch {
            Some(on) => {
                widgets::toggle_switch(ui, on);
            }
            None => {
                ui.add_space(34.0);
            }
        }
        let w = (ui.available_width() - VALUE_W - 8.0).max(60.0);
        widgets::slider_w(ui, value, min, max, w);
        let (vcol, _) = ui.allocate_exact_size(vec2(VALUE_W, 22.0), Sense::hover());
        text_at(
            ui,
            pos2(vcol.right(), vcol.center().y),
            Align2::RIGHT_CENTER,
            &format!("{:.0}{suffix}", *value),
            theme::SIZE_SMALL,
            if enabled { theme::TEXT } else { theme::DIM },
        );
    });
}

fn switch_row(ui: &mut Ui, label: &str, on: &mut bool) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (lcol, _) = ui.allocate_exact_size(vec2(LABEL_W, 22.0), Sense::hover());
        text_at(
            ui,
            pos2(lcol.left(), lcol.center().y),
            Align2::LEFT_CENTER,
            label,
            theme::SIZE_BODY,
            if *on { theme::TEXT } else { theme::DIM },
        );
        widgets::toggle_switch(ui, on);
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Voice,
    Settings,
}

/// A message shown at the top of the window until dismissed (or expired).
#[derive(Debug, Clone)]
pub(crate) struct Notice {
    text: String,
    color: Color32,
    expires: Option<Instant>,
    /// Device notices are replaced each time the streams are rebuilt.
    device: bool,
}

impl Notice {
    fn new(text: impl Into<String>, color: Color32, ttl: Option<u64>) -> Self {
        Self {
            text: text.into(),
            color,
            expires: ttl.map(|s| Instant::now() + Duration::from_secs(s)),
            device: false,
        }
    }
    pub(crate) fn warn(text: impl Into<String>) -> Self {
        Self::new(text, theme::WARN, None)
    }
    pub(crate) fn ok(text: impl Into<String>) -> Self {
        Self::new(text, theme::OK, Some(8))
    }
    pub(crate) fn info(text: impl Into<String>) -> Self {
        Self::new(text, theme::CYAN, Some(5))
    }
    fn device(mut self) -> Self {
        self.device = true;
        self
    }
}

/// Everything `main` hands the window.
pub struct Launch {
    pub cfg: Config,
    pub shared: Arc<Shared>,
    pub engine: Option<Engine>,
    pub events: mpsc::Receiver<Event>,
    pub mic: DeviceEntry,
    pub out: DeviceEntry,
    pub monitor: Option<DeviceEntry>,
    pub tray_up: bool,
    pub save_enabled: bool,
    pub watched: Watched,
    /// Startup messages (e.g. a saved device that isn't plugged in).
    pub notes: Vec<String>,
    /// Open on the Settings tab with every section expanded.
    pub open_settings: bool,
}

struct App {
    cfg: Config,
    shared: Arc<Shared>,
    engine: Option<Engine>,
    events: mpsc::Receiver<Event>,
    mic: DeviceEntry,
    out: DeviceEntry,
    monitor: Option<DeviceEntry>,
    meters: Meters,
    tray_up: bool,
    hidden: bool,
    /// Start in tray: eframe shows the window after its first frame no
    /// matter what, so keep asking for hidden for the first few frames.
    hide_frames: u32,
    /// The "Hear Myself has no output" warning was shown for this toggle.
    warned_no_monitor: bool,
    tab: Tab,
    notices: Vec<Notice>,
    settings: settings::SettingsState,
    watched: Watched,
    dirty: bool,
    last_save: Instant,
    saved_at: Option<Instant>,
    paused: bool,
    quitting: bool,
    save_enabled: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, l: Launch, start_hidden: bool) -> Self {
        theme::apply(&cc.egui_ctx);
        control::set_ui_context(cc.egui_ctx.clone());
        let engine_notes: Vec<String> = l.engine.as_ref().map(|e| e.notes.clone()).unwrap_or_default();
        let mut app = Self {
            cfg: l.cfg,
            shared: l.shared,
            engine: l.engine,
            events: l.events,
            mic: l.mic,
            out: l.out,
            monitor: l.monitor,
            meters: Meters::default(),
            tray_up: l.tray_up,
            hidden: start_hidden,
            hide_frames: if start_hidden { 30 } else { 0 },
            warned_no_monitor: false,
            tab: if l.open_settings { Tab::Settings } else { Tab::Voice },
            notices: Vec::new(),
            settings: settings::SettingsState {
                advanced_open: l.open_settings,
                ..Default::default()
            },
            watched: l.watched,
            dirty: false,
            last_save: Instant::now(),
            saved_at: None,
            paused: false,
            quitting: false,
            save_enabled: l.save_enabled,
        };
        for n in l.notes.into_iter().chain(engine_notes) {
            app.notify(Notice::warn(n).device());
        }
        // Keep Windows in step with the saved switches (the exe may have moved,
        // or the default mic may have been changed behind our back).
        // The pre-rename "CleanerVoice" entry goes; the saved switch below
        // re-creates it as "CleanVoice" pointing at this exe.
        crate::winsys::remove_legacy_run_entry();
        if let Err(e) = crate::winsys::set_start_with_windows(app.cfg.start_with_windows) {
            app.notify(Notice::warn(format!("Windows startup: {e}")));
        }
        if app.cfg.set_default_input {
            app.apply_default_input(false);
        }
        app
    }

    fn notify(&mut self, n: Notice) {
        if let Some(old) = self.notices.iter_mut().find(|o| o.text == n.text) {
            *old = n;
        } else {
            self.notices.push(n);
        }
    }

    /// Re-resolve the endpoints from the config and reopen every stream.
    /// Used when the user picks another device or changes a stream option.
    fn restart_engine(&mut self) {
        // Close first: exclusive mode (and some drivers) need the device free.
        self.engine = None;
        self.notices.retain(|n| !n.device);
        let ep = match config::resolve_endpoints(&self.cfg) {
            Ok(ep) => ep,
            Err(e) => {
                self.paused = true;
                self.notify(Notice::warn(format!("Audio stopped: {e}")).device());
                return;
            }
        };
        for n in &ep.notes {
            self.notify(Notice::warn(n.clone()).device());
        }
        self.mic = ep.mic;
        self.out = ep.out;
        self.monitor = ep.monitor;
        if let Ok(mut w) = self.watched.lock() {
            *w = [Some(&self.mic), Some(&self.out), self.monitor.as_ref()]
                .into_iter()
                .flatten()
                .map(|d| d.id.clone())
                .collect();
        }
        match Engine::start(
            &self.mic,
            &self.out,
            self.monitor.as_ref(),
            crate::engine_options(&self.cfg),
            self.shared.clone(),
        ) {
            Ok(e) => {
                for n in &e.notes {
                    self.notify(Notice::warn(n.clone()).device());
                }
                self.engine = Some(e);
                self.paused = false;
            }
            Err(e) => {
                self.paused = true;
                self.notify(Notice::warn(format!("Audio couldn't start: {e}")).device());
            }
        }
        self.meters = Meters::default();
        self.dirty = true;
    }

    fn notices_bar(&mut self, ui: &mut Ui) {
        let now = Instant::now();
        self.notices.retain(|n| n.expires.is_none_or(|t| t > now));
        let mut dismiss = None;
        for (i, n) in self.notices.iter().enumerate() {
            egui::Frame::new()
                .fill(n.color.gamma_multiply(0.10))
                .stroke(egui::Stroke::new(1.0, n.color.gamma_multiply(0.5)))
                .corner_radius(8)
                .inner_margin(egui::Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let w = ui.available_width() - 24.0;
                        ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&n.text)
                                        .font(FontId::monospace(theme::SIZE_SMALL))
                                        .color(theme::TEXT),
                                )
                                .wrap(),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(egui::Label::new(RichText::new("×").color(theme::DIM)).sense(Sense::click()))
                                .on_hover_text("Dismiss")
                                .clicked()
                            {
                                dismiss = Some(i);
                            }
                        });
                    });
                });
            ui.add_space(4.0);
        }
        if let Some(i) = dismiss {
            self.notices.remove(i);
        }
    }

    fn tabs(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (tab, label) in [(Tab::Voice, "Voice"), (Tab::Settings, "Settings")] {
                if widgets::tab(ui, label, self.tab == tab).clicked() {
                    self.tab = tab;
                }
            }
        });
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().rect_filled(line, 0.0, theme::LINE);
    }

    /// Per-frame checks for things other threads flagged.
    fn poll_flags(&mut self) {
        if self.shared.loop_tripped.swap(false, Relaxed) {
            self.cfg.hear_myself = false;
            self.notify(Notice::warn(
                "Hear Myself was turned off: your mic was picking up its own sound and it started feeding back. Use headphones, or turn the speakers down, then turn it on again.",
            ));
        }
        if let Some(slot) = self.settings.capturing
            && let Some(bind) = keybinds::poll_capture()
        {
            self.settings.capturing = None;
            if bind != keybinds::NONE {
                let (mine, other) = match slot {
                    keybinds::Slot::Hear => (&mut self.cfg.hear_keybind, &mut self.cfg.mute_keybind),
                    keybinds::Slot::Mute => (&mut self.cfg.mute_keybind, &mut self.cfg.hear_keybind),
                };
                // Same key on both: swap rather than have one press do two things.
                if *other == bind {
                    *other = *mine;
                }
                *mine = bind;
                keybinds::set(keybinds::Slot::Hear, self.cfg.hear_keybind);
                keybinds::set(keybinds::Slot::Mute, self.cfg.mute_keybind);
                self.dirty = true;
            }
        }
        let no_monitor = self.engine.as_ref().is_some_and(|e| e.monitor_info.is_none());
        if !self.cfg.hear_myself {
            self.warned_no_monitor = false;
        } else if no_monitor && !std::mem::replace(&mut self.warned_no_monitor, true) {
            self.notify(Notice::warn(
                "Hear Myself is on, but there is no output device for it. Pick your headphones under Settings > Output device.",
            ));
        }
    }

    fn pump(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Action(Action::Show) => {
                    self.hide_frames = 0;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    self.hidden = false;
                }
                Event::Action(Action::Quit) => {
                    self.quitting = true;
                    self.save();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Event::Action(_) => self.cfg.pull_from(&self.shared),
                Event::Line(line) => self.command(&line),
                Event::EndpointsLost => {
                    if self.engine.take().is_some() {
                        self.paused = true;
                        self.meters = Meters::default();
                    }
                }
                Event::EndpointsBack => self.rebuild(),
                Event::StdinClosed => {}
            }
        }
    }

    fn rebuild(&mut self) {
        if self.engine.is_some() {
            return;
        }
        match Engine::start(
            &self.mic,
            &self.out,
            self.monitor.as_ref(),
            crate::engine_options(&self.cfg),
            self.shared.clone(),
        ) {
            Ok(e) => {
                for n in &e.notes {
                    self.notify(Notice::warn(n.clone()).device());
                }
                self.engine = Some(e);
                self.paused = false;
            }
            Err(_) => self.paused = true,
        }
    }

    fn command(&mut self, line: &str) {
        let mut parts = line.split_whitespace();
        let Some(cmd) = parts.next() else { return };
        let cmd = cmd.to_lowercase();
        let value = parts.next();
        let key = match (cmd.as_str(), value) {
            ("quit" | "exit" | "q", _) => {
                self.save();
                std::process::exit(0);
            }
            ("preset", Some(v)) => ("preset", v),
            ("mute" | "hear" | "monitor" | "nr" | "gate" | "limiter", None) => {
                let key = if cmd == "monitor" { "hear" } else { cmd.as_str() };
                self.toggle(key);
                return;
            }
            (other, Some(v)) => (other, v),
            (_, None) => return,
        };
        let _ = crate::set_control(&mut self.cfg, &self.shared, key.0, key.1);
    }

    fn toggle(&mut self, key: &str) {
        match key {
            "mute" => self.cfg.muted = !self.cfg.muted,
            "hear" => self.cfg.hear_myself = !self.cfg.hear_myself,
            "nr" => self.cfg.nr_on = !self.cfg.nr_on,
            "gate" => self.cfg.gate_on = !self.cfg.gate_on,
            "limiter" => self.cfg.limiter_on = !self.cfg.limiter_on,
            _ => return,
        }
        self.cfg.push_to(&self.shared);
    }

    fn save(&mut self) {
        self.cfg.pull_from(&self.shared);
        if self.save_enabled && self.cfg.save().is_ok() {
            self.saved_at = Some(Instant::now());
        }
        self.dirty = false;
        self.last_save = Instant::now();
    }

    fn update_meters(&mut self) {
        let (in_peak, out_peak) = match &self.engine {
            Some(e) => {
                let s = e.snapshot();
                self.meters.gate_open = s.gate_open;
                self.meters.xruns = s.cable_xruns + s.monitor_xruns;
                self.meters.error = s.input_error || s.output_error || s.monitor_error;
                (s.in_peak, s.out_peak)
            }
            None => (0.0, 0.0),
        };
        glide(&mut self.meters.in_db, to_db(in_peak));
        glide(&mut self.meters.out_db, to_db(out_peak));
    }

    fn header(&mut self, ui: &mut Ui) {
        let (text, color) = if self.paused {
            ("PAUSED", theme::WARN)
        } else if self.cfg.muted {
            ("MUTED", theme::DANGER)
        } else if self.meters.error {
            ("NO AUDIO", theme::WARN)
        } else {
            ("LIVE", theme::OK)
        };
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 7.0;
                    let (dot, _) = ui.allocate_exact_size(vec2(7.0, 7.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 3.5, theme::ACCENT);
                    ui.label(
                        RichText::new("CleanVoice")
                            .font(FontId::monospace(theme::SIZE_TITLE))
                            .color(theme::TEXT),
                    );
                    ui.label(
                        RichText::new("by s1xs")
                            .font(FontId::monospace(theme::SIZE_SMALL))
                            .color(theme::TEXT),
                    );
                });
                ui.label(
                    RichText::new("noise reduction · gate · eq · 48 kHz")
                        .font(FontId::monospace(theme::SIZE_TINY))
                        .color(theme::FAINT),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                widgets::status_pill(ui, text, color);
            });
        });
    }

    fn signal(&mut self, ui: &mut Ui) {
        let hint = if self.paused {
            "audio paused".to_owned()
        } else {
            format!("cable xruns {}", self.meters.xruns)
        };
        widgets::card(ui, "SIGNAL", &hint, |ui| {
            widgets::meter_row(ui, "IN", self.meters.in_db, &mut self.meters.in_hold);
            ui.add_space(1.0);
            widgets::meter_row(ui, "OUT", self.meters.out_db, &mut self.meters.out_hold);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                let color = if self.meters.gate_open { theme::OK } else { theme::FAINT };
                ui.painter().circle_filled(dot.center(), 3.0, color);
                ui.label(
                    RichText::new(if self.meters.gate_open { "gate open" } else { "gate closed" })
                        .font(FontId::monospace(theme::SIZE_TINY))
                        .color(if self.meters.gate_open { theme::DIM } else { theme::FAINT }),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(if self.engine.is_some() { "streaming" } else { "stopped" })
                            .font(FontId::monospace(theme::SIZE_TINY))
                            .color(if self.engine.is_some() { theme::FAINT } else { theme::WARN }),
                    );
                });
            });
        });
    }

    fn equaliser(&mut self, ui: &mut Ui) {
        widgets::card(ui, "EQUALISER", "150 Hz · 1 kHz · 4 kHz", |ui| {
            let total = ui.available_width();
            let curve_w = total - 168.0 - 12.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.allocate_ui_with_layout(
                    vec2(curve_w, 104.0),
                    Layout::top_down(Align::Center),
                    |ui| {
                        widgets::eq_curve(
                            ui,
                            self.cfg.bass,
                            self.cfg.middle,
                            self.cfg.treble,
                            104.0,
                        );
                    },
                );
                ui.columns(3, |cols| {
                    let bands = [
                        ("BASS", &mut self.cfg.bass),
                        ("MIDDLE", &mut self.cfg.middle),
                        ("TREBLE", &mut self.cfg.treble),
                    ];
                    for (col, (name, value)) in cols.iter_mut().zip(bands) {
                        col.vertical_centered(|ui| {
                            ui.spacing_mut().item_spacing.y = 5.0;
                            ui.label(
                                RichText::new(format!("{:+.1}", slider_to_db(*value)))
                                    .font(FontId::monospace(theme::SIZE_SMALL))
                                    .color(theme::ACCENT),
                            );
                            widgets::fader(ui, value, 62.0);
                            ui.label(
                                RichText::new(name)
                                    .font(FontId::monospace(theme::SIZE_TINY))
                                    .color(theme::DIM),
                            );
                        });
                    }
                });
            });
        });
    }

    fn processing(&mut self, ui: &mut Ui) {
        widgets::card(ui, "PROCESSING", "nr · gate · eq · mix", |ui| {
            param_row(
                ui,
                "Noise reduction",
                &mut self.cfg.nr_level,
                0.0,
                100.0,
                "",
                Some(&mut self.cfg.nr_on),
            );
            param_row(
                ui,
                "Noise gate",
                &mut self.cfg.gate_threshold_db,
                -60.0,
                -20.0,
                " dB",
                Some(&mut self.cfg.gate_on),
            );
            param_row(
                ui,
                "Dry / wet mix",
                &mut self.cfg.mix,
                0.0,
                100.0,
                "",
                None,
            );
            ui.add_space(2.0);
            switch_row(ui, "Output limiter", &mut self.cfg.limiter_on);
        });
    }

    fn output(&mut self, ui: &mut Ui) {
        widgets::card(ui, "OUTPUT", "to virtual cable", |ui| {
            param_row(
                ui,
                "Voice",
                &mut self.cfg.voice_volume,
                0.0,
                100.0,
                "",
                None,
            );
            param_row(
                ui,
                "Master",
                &mut self.cfg.master_volume,
                0.0,
                100.0,
                "",
                None,
            );
        });
    }

    fn footer(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for preset in Preset::ALL {
                let selected = preset.matches(&self.cfg);
                if widgets::chip(ui, preset.label(), selected).clicked() {
                    self.cfg.apply_preset(preset);
                    self.cfg.push_to(&self.shared);
                    self.dirty = true;
                }
            }
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let width = (ui.available_width() - 8.0) * 0.5;
            if widgets::big_button(
                ui,
                if self.cfg.muted { "UNMUTE" } else { "MUTE" },
                self.cfg.muted,
                true,
                width,
            )
            .clicked()
            {
                self.cfg.muted = !self.cfg.muted;
            }
            if widgets::big_button(ui, "HEAR MYSELF", self.cfg.hear_myself, false, width).clicked() {
                self.cfg.hear_myself = !self.cfg.hear_myself;
            }
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{}  ->  {}", self.mic.name, self.out.name))
                    .font(FontId::monospace(theme::SIZE_TINY))
                    .color(theme::FAINT),
            );
            if let Some(at) = self.saved_at {
                if at.elapsed() < Duration::from_secs(2) {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new("settings saved")
                                .font(FontId::monospace(theme::SIZE_TINY))
                                .color(theme::OK),
                        );
                    });
                }
            }
        });
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested())
            && self.tray_up
            && self.cfg.minimize_to_tray
            && !self.hidden
            && !self.quitting
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.hidden = true;
            self.save();
        }

        if self.hide_frames > 0 {
            self.hide_frames -= 1;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        self.pump(ctx);
        self.cfg.pull_from(&self.shared);
        self.poll_flags();
        self.update_meters();
        if self.dirty && self.last_save.elapsed() > SAVE_EVERY {
            self.save();
        }

        ctx.request_repaint_after(Duration::from_millis(if self.hidden { 120 } else { FRAME_MS }));
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let before = self.cfg.clone();
        widgets::background(ui.ctx());
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.inner_margin(14))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.header(ui);
                        ui.add_space(4.0);
                        self.tabs(ui);
                        ui.add_space(theme::SECTION_GAP + 2.0);
                        self.notices_bar(ui);
                        match self.tab {
                            Tab::Voice => {
                                self.signal(ui);
                                ui.add_space(theme::SECTION_GAP);
                                self.equaliser(ui);
                                ui.add_space(theme::SECTION_GAP);
                                self.processing(ui);
                                ui.add_space(theme::SECTION_GAP);
                                self.output(ui);
                                ui.add_space(theme::SECTION_GAP);
                                self.footer(ui);
                            }
                            Tab::Settings => self.settings_tab(ui),
                        }
                    });
            });

        if self.cfg != before {
            self.cfg.push_to(&self.shared);
            self.dirty = true;
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save();
    }
}

pub fn run(launch: Launch) {
    // Start in the tray only when there is a tray icon to come back from.
    let start_hidden = launch.tray_up && launch.cfg.start_in_tray;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("CleanVoice")
            .with_inner_size(theme::WINDOW_SIZE)
            .with_min_inner_size(theme::MIN_WINDOW_SIZE)
            .with_icon(widgets::window_icon())
            .with_visible(!start_hidden),
        centered: true,
        ..Default::default()
    };
    let result = eframe::run_native(
        "CleanVoice",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, launch, start_hidden)))),
    );
    if let Err(e) = result {
        eprintln!("window: {e}");
    }
}
