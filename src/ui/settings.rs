//! The Settings tab.
//!
//! Layout is a list of sections; each section is a function below and each
//! switch is one `toggle_row` call. To add a setting: add a field to
//! `Config` (it is saved automatically), add a `toggle_row` (or other row) to
//! the right section, and react to `changed` if it needs a side effect.

use eframe::egui::{self, Align, FontId, Layout, RichText, Ui, vec2};

use super::{App, Notice, theme, widgets};
use crate::{
    audio::devices::{self, DeviceEntry},
    keybinds::{self, Slot},
    winsys,
};

/// Per-tab UI state that is not saved.
#[derive(Default)]
pub(super) struct SettingsState {
    pub inputs: Vec<DeviceEntry>,
    pub outputs: Vec<DeviceEntry>,
    pub advanced_open: bool,
    pub capturing: Option<Slot>,
    pub scanned: bool,
}

const ROW_GAP: f32 = 10.0;

/// Title, grey description underneath, switch on the right.
fn toggle_row(ui: &mut Ui, title: &str, desc: &str, on: &mut bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let text_w = ui.available_width() - 56.0;
        ui.allocate_ui_with_layout(vec2(text_w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.label(
                RichText::new(title)
                    .font(FontId::monospace(theme::SIZE_BODY))
                    .color(theme::WHITE),
            );
            ui.add(
                egui::Label::new(
                    RichText::new(desc)
                        .font(FontId::monospace(theme::SIZE_SMALL))
                        .color(theme::DESC),
                )
                .wrap(),
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            changed = widgets::cyan_switch(ui, on).changed();
        });
    });
    ui.add_space(ROW_GAP);
    changed
}

fn title_desc(ui: &mut Ui, title: &str, desc: &str) {
    ui.label(
        RichText::new(title)
            .font(FontId::monospace(theme::SIZE_BODY))
            .color(theme::WHITE),
    );
    ui.add(
        egui::Label::new(
            RichText::new(desc)
                .font(FontId::monospace(theme::SIZE_SMALL))
                .color(theme::DESC),
        )
        .wrap(),
    );
}

/// Dropdown of devices by name. Returns the picked one, if changed.
fn device_combo(
    ui: &mut Ui,
    id: &str,
    list: &[DeviceEntry],
    current: Option<&DeviceEntry>,
) -> Option<DeviceEntry> {
    let mut picked = None;
    let label = current.map_or("None", |d| d.name.as_str());
    egui::ComboBox::from_id_salt(id)
        .width(ui.available_width())
        .selected_text(RichText::new(label).color(theme::WHITE))
        .show_ui(ui, |ui| {
            if list.is_empty() {
                ui.label(RichText::new("No devices found").color(theme::DESC));
            }
            for d in list {
                let selected = current.is_some_and(|c| c.id == d.id);
                if ui.selectable_label(selected, &d.name).clicked() && !selected {
                    picked = Some(d.clone());
                }
            }
        });
    picked
}

impl App {
    pub(super) fn rescan_devices(&mut self) {
        let host = cpal::default_host();
        self.settings.inputs = devices::inputs(&host)
            .into_iter()
            .filter(|d| !devices::is_virtual_input(&d.name))
            .collect();
        self.settings.outputs = devices::monitor_candidates(&devices::outputs(&host));
        self.settings.scanned = true;
    }

    /// Refresh button: rescan, and switch back to a saved device that is
    /// plugged in again (we may be running on the fallback).
    fn refresh_devices(&mut self) {
        self.rescan_devices();
        let wants = |saved: &Option<String>, active: Option<&DeviceEntry>, list: &[DeviceEntry]| {
            saved.as_deref().is_some_and(|q| {
                devices::resolve(list, q).is_some_and(|d| active.is_none_or(|a| a.id != d.id))
            })
        };
        let mic_back = wants(&self.cfg.mic, Some(&self.mic), &self.settings.inputs);
        let mon_back = wants(&self.cfg.monitor, self.monitor.as_ref(), &self.settings.outputs);
        if mic_back || mon_back || self.engine.is_none() {
            self.restart_engine();
        }
        self.notify(Notice::info(format!(
            "Found {} microphone(s) and {} output(s).",
            self.settings.inputs.len(),
            self.settings.outputs.len()
        )));
    }

    pub(super) fn settings_tab(&mut self, ui: &mut Ui) {
        if !self.settings.scanned {
            self.rescan_devices();
        }
        self.general_section(ui);
        ui.add_space(theme::SECTION_GAP);
        self.devices_section(ui);
        ui.add_space(theme::SECTION_GAP);
        self.advanced_section(ui);
        ui.add_space(theme::SECTION_GAP);
        self.keybinds_section(ui);
    }

    fn general_section(&mut self, ui: &mut Ui) {
        widgets::card(ui, "GENERAL", "", |ui| {
            if toggle_row(
                ui,
                "Start with Windows",
                "Open CleanVoice automatically when you sign in to Windows.",
                &mut self.cfg.start_with_windows,
            ) && let Err(e) = winsys::set_start_with_windows(self.cfg.start_with_windows)
            {
                self.cfg.start_with_windows = !self.cfg.start_with_windows;
                self.notify(Notice::warn(format!("Couldn't change Windows startup: {e}")));
            }
            let tray_hint = if self.tray_up {
                ""
            } else {
                " (Needs the tray icon, which is off for this session.)"
            };
            toggle_row(
                ui,
                "Start in system tray",
                &format!("Launch hidden, with only the tray icon showing.{tray_hint}"),
                &mut self.cfg.start_in_tray,
            );
            toggle_row(
                ui,
                "Minimize to the system tray on closing",
                &format!(
                    "Clicking X hides the window to the tray instead of quitting. Your voice keeps being processed.{tray_hint}"
                ),
                &mut self.cfg.minimize_to_tray,
            );
        });
    }

    fn devices_section(&mut self, ui: &mut Ui) {
        widgets::card(ui, "AUDIO DEVICES", "", |ui| {
            title_desc(ui, "Input device", "The microphone CleanVoice cleans up.");
            ui.add_space(4.0);
            let inputs = self.settings.inputs.clone();
            if let Some(d) = device_combo(ui, "input-device", &inputs, Some(&self.mic)) {
                self.cfg.mic = Some(d.name.clone());
                self.restart_engine();
            }
            if let Some(e) = &self.engine {
                ui.label(
                    RichText::new(format!("{}  ->  48 kHz mono", e.input_info.format))
                        .font(FontId::monospace(theme::SIZE_TINY))
                        .color(theme::FAINT),
                );
            }
            ui.add_space(ROW_GAP);

            title_desc(
                ui,
                "Output device",
                "Your headphones or speakers. Used for Hear Myself.",
            );
            ui.add_space(4.0);
            let outputs = self.settings.outputs.clone();
            if let Some(d) = device_combo(ui, "output-device", &outputs, self.monitor.as_ref()) {
                self.cfg.monitor = Some(d.name.clone());
                self.restart_engine();
            }
            if let Some(m) = self.engine.as_ref().and_then(|e| e.monitor_info.as_ref()) {
                ui.label(
                    RichText::new(&m.format)
                        .font(FontId::monospace(theme::SIZE_TINY))
                        .color(theme::FAINT),
                );
            }
            ui.add_space(ROW_GAP);

            ui.horizontal(|ui| {
                if widgets::chip(ui, "Refresh devices", false).clicked() {
                    self.refresh_devices();
                }
                ui.label(
                    RichText::new(format!("Sending to {}", self.out.name))
                        .font(FontId::monospace(theme::SIZE_TINY))
                        .color(theme::FAINT),
                );
            });
        });
    }

    fn advanced_section(&mut self, ui: &mut Ui) {
        theme::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            widgets::section_toggle(ui, "Advanced Audio Settings", &mut self.settings.advanced_open);
            if !self.settings.advanced_open {
                return;
            }
            ui.add_space(8.0);

            if toggle_row(
                ui,
                "Set CleanVoice as default input device",
                "Make the virtual cable's recording side Windows' default mic, so apps set to \"Default\" hear your cleaned voice. Turning it off puts your previous default back.",
                &mut self.cfg.set_default_input,
            ) {
                self.apply_default_input(true);
            }
            if toggle_row(
                ui,
                "Eliminate popping",
                "Use bigger audio buffers to stop popping and crackling. Adds a little delay.",
                &mut self.cfg.large_buffer,
            ) {
                self.restart_engine();
            }
            if toggle_row(
                ui,
                "Mic exclusive mode",
                "Open the mic in WASAPI exclusive mode for lower delay and fewer dropouts. Other apps can't use the mic directly while it's on.",
                &mut self.cfg.exclusive_mode,
            ) {
                self.restart_engine();
                if self.cfg.exclusive_mode && self.engine.as_ref().is_some_and(|e| e.exclusive_active) {
                    self.notify(Notice::ok(format!("\"{}\" is open in exclusive mode.", self.mic.name)));
                }
            }
            toggle_row(
                ui,
                "Avoid audio loops",
                "If your mic picks up Hear Myself and the sound starts feeding back, turn Hear Myself off automatically.",
                &mut self.cfg.avoid_loops,
            );
        });
    }

    fn keybinds_section(&mut self, ui: &mut Ui) {
        widgets::card(ui, "KEYBINDS", "work in any app or game", |ui| {
            let live = keybinds::is_running();
            for (slot, title) in [(Slot::Hear, "Hear myself On/Off"), (Slot::Mute, "Mute voice On/Off")] {
                let bind = match slot {
                    Slot::Hear => self.cfg.hear_keybind,
                    Slot::Mute => self.cfg.mute_keybind,
                };
                let waiting = self.settings.capturing == Some(slot);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(title)
                            .font(FontId::monospace(theme::SIZE_BODY))
                            .color(theme::WHITE),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let text = if waiting {
                            "Press a key or mouse button… (Esc cancels)".to_owned()
                        } else {
                            keybinds::name(bind)
                        };
                        let w = if waiting { 290.0 } else { 170.0 };
                        let r = ui.add_enabled_ui(live, |ui| {
                            widgets::keybind_button(ui, &text, keybinds::is_mouse(bind), waiting, w)
                        });
                        if r.inner.clicked() {
                            if waiting {
                                keybinds::cancel_capture();
                                self.settings.capturing = None;
                            } else {
                                keybinds::begin_capture(slot);
                                self.settings.capturing = Some(slot);
                            }
                        }
                    });
                });
                ui.add_space(6.0);
            }
            ui.label(
                RichText::new(if live {
                    "Click a button, then press the new key or mouse button (middle, back or forward). Mute sends silence but keeps everything running."
                } else {
                    "Keybinds are off for this session (started with --no-hotkeys)."
                })
                .font(FontId::monospace(theme::SIZE_SMALL))
                .color(theme::DESC),
            );
        });
    }

    /// Apply "Set CleanVoice as default input device". `user` is false for
    /// the silent re-apply at startup.
    pub(super) fn apply_default_input(&mut self, user: bool) {
        let host = cpal::default_host();
        let ins = devices::inputs(&host);
        if self.cfg.set_default_input {
            let Some(cable_mic) = devices::cable_capture_side(&self.out, &ins).cloned() else {
                self.cfg.set_default_input = false;
                self.notify(Notice::warn(format!(
                    "CleanVoice plays into \"{}\", but Windows has no matching recording device for it, so it can't be made the default mic. Install VB-Cable (vb-audio.com/Cable): its \"CABLE Output\" recording device is what this setting needs.",
                    self.out.name
                )));
                return;
            };
            let target = winsys::endpoint_id(&cable_mic.id).to_owned();
            if let Ok(current) = winsys::default_capture_endpoint()
                && current != target
            {
                self.cfg.previous_default_input = Some(current);
            }
            match winsys::set_default_capture_endpoint(&target) {
                Ok(()) if user => self.notify(Notice::ok(format!(
                    "Windows' default mic is now \"{}\". Apps set to \"Default\" hear your cleaned voice.",
                    cable_mic.name
                ))),
                Ok(()) => {}
                Err(e) => {
                    self.cfg.set_default_input = false;
                    self.notify(Notice::warn(format!("Couldn't change the default mic: {e}")));
                }
            }
        } else if user {
            match self.cfg.previous_default_input.take() {
                Some(prev) if winsys::endpoint_active(&prev) => {
                    let name = ins
                        .iter()
                        .find(|d| winsys::endpoint_id(&d.id) == prev)
                        .map_or("your previous mic".to_owned(), |d| format!("\"{}\"", d.name));
                    match winsys::set_default_capture_endpoint(&prev) {
                        Ok(()) => self.notify(Notice::ok(format!("Restored {name} as Windows' default mic."))),
                        Err(e) => self.notify(Notice::warn(format!("Couldn't restore the default mic: {e}"))),
                    }
                }
                Some(_) => self.notify(Notice::warn(
                    "Your previous default mic isn't connected any more. Pick one in Windows Sound settings.",
                )),
                None => {}
            }
        }
    }
}
