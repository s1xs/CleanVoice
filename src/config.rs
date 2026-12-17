//! Persisted settings and built-in presets.

use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;

use serde::{Deserialize, Serialize};

use crate::audio::{devices::DeviceEntry, params::Shared};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub mic: Option<String>,
    pub out: Option<String>,
    pub monitor: Option<String>,
    pub bass: f32,
    pub middle: f32,
    pub treble: f32,
    pub mix: f32,
    pub voice_volume: f32,
    pub master_volume: f32,
    pub muted: bool,
    pub nr_on: bool,
    pub nr_level: f32,
    pub gate_on: bool,
    pub gate_threshold_db: f32,
    pub hear_myself: bool,
    pub limiter_on: bool,
    /// "Eliminate popping": bigger audio buffers.
    pub large_buffer: bool,

    // Settings tab
    pub start_with_windows: bool,
    pub start_in_tray: bool,
    pub minimize_to_tray: bool,
    pub set_default_input: bool,
    /// Windows' default recording device before we replaced it (endpoint id).
    pub previous_default_input: Option<String>,
    pub exclusive_mode: bool,
    pub avoid_loops: bool,
    /// See `keybinds::Bind`.
    pub hear_keybind: u32,
    pub mute_keybind: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            mic: None,
            out: None,
            monitor: None,
            bass: 50.0,
            middle: 50.0,
            treble: 50.0,
            mix: 50.0,
            voice_volume: 50.0,
            master_volume: 50.0,
            muted: false,
            nr_on: true,
            nr_level: 50.0,
            gate_on: true,
            // Halfway along the -60..-20 dB slider.
            gate_threshold_db: -40.0,
            hear_myself: false,
            limiter_on: true,
            large_buffer: false,
            start_with_windows: false,
            start_in_tray: false,
            minimize_to_tray: true,
            set_default_input: false,
            previous_default_input: None,
            exclusive_mode: false,
            avoid_loops: true,
            hear_keybind: crate::keybinds::DEFAULT_HEAR,
            mute_keybind: crate::keybinds::DEFAULT_MUTE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    Clean,
    Flat,
    Warm,
    Broadcast,
}

impl Preset {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "clean" | "default" => Some(Self::Clean),
            "flat" | "off" => Some(Self::Flat),
            "warm" => Some(Self::Warm),
            "broadcast" | "radio" => Some(Self::Broadcast),
            _ => None,
        }
    }

    pub const ALL: [Preset; 4] = [Self::Clean, Self::Warm, Self::Broadcast, Self::Flat];

    pub const NAMES: &'static [&'static str] = &["clean", "flat", "warm", "broadcast"];

    pub fn label(self) -> &'static str {
        match self {
            Self::Clean => "Clean",
            Self::Flat => "Flat",
            Self::Warm => "Warm",
            Self::Broadcast => "Broadcast",
        }
    }

    /// True when the live settings are the ones this preset would produce.
    pub fn matches(self, c: &Config) -> bool {
        let mut p = Config::default();
        p.apply_preset(self);
        let near = |a: f32, b: f32| (a - b).abs() < 0.5;
        near(c.bass, p.bass)
            && near(c.middle, p.middle)
            && near(c.treble, p.treble)
            && near(c.mix, p.mix)
            && near(c.nr_level, p.nr_level)
            && near(c.gate_threshold_db, p.gate_threshold_db)
            && c.nr_on == p.nr_on
            && c.gate_on == p.gate_on
    }

    /// Apply the preset's processing fields directly to the audio atomics,
    /// leaving mute, Hear Myself and stored devices untouched.
    pub fn apply_to(self, s: &Shared) {
        let mut c = Config::default();
        c.apply_preset(self);
        s.bass.store(c.bass);
        s.middle.store(c.middle);
        s.treble.store(c.treble);
        s.mix.store(c.mix);
        s.nr_on.store(c.nr_on, Relaxed);
        s.nr_level.store(c.nr_level);
        s.gate_on.store(c.gate_on, Relaxed);
        s.gate_threshold_db.store(c.gate_threshold_db);
    }
}

impl Config {
    pub fn path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("CleanVoice")
            .join("config.json")
    }

    /// Where settings lived before the rename to CleanVoice.
    fn legacy_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("CleanerVoice")
            .join("config.json")
    }

    pub fn load() -> Self {
        // First run after the rename: pick up the old settings; the next
        // save writes them to the new folder.
        std::fs::read_to_string(Self::path())
            .or_else(|_| std::fs::read_to_string(Self::legacy_path()))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&path, json).map_err(|e| e.to_string())
    }

    pub fn apply_preset(&mut self, preset: Preset) {
        match preset {
            Preset::Clean => {
                self.bass = 60.0;
                self.middle = 20.0;
                self.treble = 40.0;
                self.mix = 100.0;
                self.nr_on = true;
                self.nr_level = 46.0;
                self.gate_on = true;
                self.gate_threshold_db = -45.0;
            }
            Preset::Flat => {
                self.bass = 0.0;
                self.middle = 0.0;
                self.treble = 0.0;
                self.mix = 100.0;
                self.nr_on = false;
                self.nr_level = 0.0;
                self.gate_on = false;
            }
            Preset::Warm => {
                self.bass = 80.0;
                self.middle = 0.0;
                self.treble = 20.0;
                self.mix = 100.0;
                self.nr_on = true;
                self.nr_level = 40.0;
                self.gate_on = true;
                self.gate_threshold_db = -48.0;
            }
            Preset::Broadcast => {
                self.bass = 30.0;
                self.middle = 45.0;
                self.treble = 55.0;
                self.mix = 100.0;
                self.nr_on = true;
                self.nr_level = 65.0;
                self.gate_on = true;
                self.gate_threshold_db = -42.0;
            }
        }
    }

    /// Push every control into the atomics the audio thread reads.
    pub fn push_to(&self, s: &Shared) {
        s.bass.store(self.bass);
        s.middle.store(self.middle);
        s.treble.store(self.treble);
        s.mix.store(self.mix);
        s.voice_volume.store(self.voice_volume);
        s.master_volume.store(self.master_volume);
        s.muted.store(self.muted, Relaxed);
        s.nr_on.store(self.nr_on, Relaxed);
        s.nr_level.store(self.nr_level);
        s.gate_on.store(self.gate_on, Relaxed);
        s.gate_threshold_db.store(self.gate_threshold_db);
        s.hear_myself.store(self.hear_myself, Relaxed);
        s.limiter_on.store(self.limiter_on, Relaxed);
        s.avoid_loops.store(self.avoid_loops, Relaxed);
    }

    /// Pull the live values back so `save` writes what is actually running.
    pub fn pull_from(&mut self, s: &Shared) {
        self.bass = s.bass.load();
        self.middle = s.middle.load();
        self.treble = s.treble.load();
        self.mix = s.mix.load();
        self.voice_volume = s.voice_volume.load();
        self.master_volume = s.master_volume.load();
        self.muted = s.muted.load(Relaxed);
        self.nr_on = s.nr_on.load(Relaxed);
        self.nr_level = s.nr_level.load();
        self.gate_on = s.gate_on.load(Relaxed);
        self.gate_threshold_db = s.gate_threshold_db.load();
        self.hear_myself = s.hear_myself.load(Relaxed);
        self.limiter_on = s.limiter_on.load(Relaxed);
    }
}

/// The endpoints to open, plus what had to be substituted.
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub mic: DeviceEntry,
    pub out: DeviceEntry,
    pub monitor: Option<DeviceEntry>,
    pub notes: Vec<String>,
}

/// Resolve the three endpoints from config. A saved mic or headphones that
/// aren't plugged in fall back to the Windows default (with a note); only a
/// missing virtual cable or having no mic at all is an error.
pub fn resolve_endpoints(cfg: &Config) -> Result<Endpoints, String> {
    use crate::audio::devices;
    let host = cpal::default_host();
    let ins = devices::inputs(&host);
    let outs = devices::outputs(&host);
    let mut notes = Vec::new();

    let default_mic = devices::default_input(&host, &ins);
    let mic = match cfg.mic.as_deref() {
        Some(q) => match devices::resolve(&ins, q) {
            Some(d) => d.clone(),
            None => {
                let d = default_mic.ok_or("no microphone found")?;
                notes.push(format!(
                    "Your saved microphone \"{q}\" isn't plugged in. Using the Windows default \"{}\" for now.",
                    d.name
                ));
                d
            }
        },
        None => default_mic.ok_or("no microphone found")?,
    };

    let out = match cfg.out.as_deref() {
        Some(q) => devices::resolve(&outs, q)
            .cloned()
            .ok_or_else(|| format!("no output matches '{q}'"))?,
        None => {
            let cables = devices::cable_candidates(&outs);
            devices::auto_pick_cable(&cables)
                .cloned()
                .ok_or("no virtual cable found (install VB-Cable or Voicemod's virtual device)")?
        }
    };

    let default_monitor = devices::default_monitor(&host, &outs);
    let monitor = match cfg.monitor.as_deref() {
        Some(q) => match devices::resolve(&outs, q) {
            Some(d) => Some(d.clone()),
            None => {
                let d = default_monitor;
                notes.push(match &d {
                    Some(d) => format!(
                        "Your saved output \"{q}\" isn't plugged in. Hear Myself is using the Windows default \"{}\" for now.",
                        d.name
                    ),
                    None => format!("Your saved output \"{q}\" isn't plugged in."),
                });
                d
            }
        },
        None => default_monitor,
    };

    Ok(Endpoints {
        mic,
        out,
        monitor,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn presets_land_in_range() {
        for name in Preset::NAMES {
            let mut c = Config::default();
            c.apply_preset(Preset::parse(name).unwrap());
            for v in [c.bass, c.middle, c.treble, c.mix, c.nr_level] {
                assert!((0.0..=100.0).contains(&v), "{name}: {v}");
            }
            assert!((-60.0..=0.0).contains(&c.gate_threshold_db));
        }
    }

    #[test]
    fn preset_matches_only_its_own_settings() {
        for p in Preset::ALL {
            let mut c = Config::default();
            c.apply_preset(p);
            assert!(p.matches(&c), "{} should match itself", p.label());
            for other in Preset::ALL {
                if other != p {
                    assert!(!other.matches(&c), "{} matched {}", p.label(), other.label());
                }
            }
        }
    }

    #[test]
    fn push_and_pull_round_trip() {
        let s = Arc::new(Shared::new());
        let mut c = Config::default();
        c.bass = 12.0;
        c.muted = true;
        c.push_to(&s);
        let mut back = Config::default();
        back.pull_from(&s);
        assert_eq!(back.bass, 12.0);
        assert!(back.muted);
    }
}
