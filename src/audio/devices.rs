//! Device enumeration and virtual-cable detection.

use cpal::traits::{DeviceTrait, HostTrait};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceEntry {
    /// `cpal::DeviceId` in its `Display` form (stable across runs).
    pub id: String,
    /// Windows friendly name, e.g. `CABLE Input (VB-Audio Virtual Cable)`.
    pub name: String,
}

fn entries<I: Iterator<Item = cpal::Device>>(devices: I) -> Vec<DeviceEntry> {
    devices
        .filter_map(|d| {
            let id = d.id().ok()?.to_string();
            let name = d.description().ok()?.name().to_owned();
            Some(DeviceEntry { id, name })
        })
        .collect()
}

pub fn inputs(host: &cpal::Host) -> Vec<DeviceEntry> {
    host.input_devices().map(entries).unwrap_or_default()
}

pub fn outputs(host: &cpal::Host) -> Vec<DeviceEntry> {
    host.output_devices().map(entries).unwrap_or_default()
}

pub fn find(host: &cpal::Host, id: &str) -> Option<cpal::Device> {
    host.device_by_id(&id.parse().ok()?)
}

/// The driver/interface part of a friendly name: the text in the last
/// parentheses. `"Speakers (High Definition Audio Device)"` -> `"High Definition Audio Device"`.
pub fn interface_name(name: &str) -> Option<&str> {
    let s = name.trim_end();
    let inner_end = s.len().checked_sub(1).filter(|_| s.ends_with(')'))?;
    let mut depth = 0u32;
    for (i, c) in s.char_indices().rev() {
        match c {
            ')' => depth += 1,
            '(' => {
                depth -= 1;
                if depth == 0 {
                    return Some(s[i + 1..inner_end].trim());
                }
            }
            _ => {}
        }
    }
    None
}

/// Playback endpoints that swallow audio into a cable.
const CABLE_MARKERS: &[&str] = &[
    "vb-audio",
    "cable input",
    "cable output",
    "voicemeeter",
    "voicemod virtual",
];

pub fn is_cable(name: &str) -> bool {
    let n = name.to_lowercase();
    let iface = interface_name(name).map(str::to_lowercase).unwrap_or_default();
    CABLE_MARKERS.iter().any(|m| n.contains(m) || iface.contains(m))
}

pub fn cable_candidates(outputs: &[DeviceEntry]) -> Vec<DeviceEntry> {
    outputs
        .iter()
        .filter(|d| is_cable(&d.name))
        .cloned()
        .collect()
}

/// Rank: a real VB-Cable first, then Voicemod's own cable, then anything virtual.
pub fn auto_pick_cable(candidates: &[DeviceEntry]) -> Option<&DeviceEntry> {
    let rank = |d: &DeviceEntry| {
        let n = d.name.to_lowercase();
        if n.contains("vb-audio") && n.contains("cable") {
            0
        } else if n.contains("voicemod virtual") {
            1
        } else {
            2
        }
    };
    candidates.iter().min_by_key(|d| rank(d))
}

const VIRTUAL_OUTPUT_MARKERS: &[&str] = &[
    "vb-audio",
    "voicemeeter",
    "steam streaming",
    "oculus virtual",
    "voicemod",
];

pub fn is_virtual_output(name: &str) -> bool {
    let n = name.to_lowercase();
    VIRTUAL_OUTPUT_MARKERS.iter().any(|m| n.contains(m))
}

/// Real headphones/speakers for Hear Myself.
pub fn monitor_candidates(outputs: &[DeviceEntry]) -> Vec<DeviceEntry> {
    outputs
        .iter()
        .filter(|d| !is_virtual_output(&d.name))
        .cloned()
        .collect()
}

/// Virtual capture endpoints (the far side of a cable), never a real mic.
pub fn is_virtual_input(name: &str) -> bool {
    is_cable(name) || is_virtual_output(name)
}

fn entry(d: &cpal::Device) -> Option<DeviceEntry> {
    Some(DeviceEntry {
        id: d.id().ok()?.to_string(),
        name: d.description().ok()?.name().to_owned(),
    })
}

/// Windows' default mic, unless that is a virtual cable (e.g. after "Set
/// CleanVoice as default input"): then the first real mic.
pub fn default_input(host: &cpal::Host, ins: &[DeviceEntry]) -> Option<DeviceEntry> {
    host.default_input_device()
        .and_then(|d| entry(&d))
        .filter(|d| !is_virtual_input(&d.name))
        .or_else(|| ins.iter().find(|d| !is_virtual_input(&d.name)).cloned())
        .or_else(|| ins.first().cloned())
}

/// Windows' default playback device for Hear Myself, skipping virtual ones.
pub fn default_monitor(host: &cpal::Host, outs: &[DeviceEntry]) -> Option<DeviceEntry> {
    host.default_output_device()
        .and_then(|d| entry(&d))
        .filter(|d| !is_virtual_output(&d.name))
        .or_else(|| monitor_candidates(outs).into_iter().next())
}

/// The recording side of the cable we play into: same driver/interface name,
/// e.g. `CABLE Input (VB-Audio Virtual Cable)` -> `CABLE Output (VB-Audio Virtual Cable)`.
pub fn cable_capture_side<'a>(cable: &DeviceEntry, ins: &'a [DeviceEntry]) -> Option<&'a DeviceEntry> {
    let iface = interface_name(&cable.name)?.to_lowercase();
    let matches: Vec<_> = ins
        .iter()
        .filter(|d| interface_name(&d.name).is_some_and(|i| i.to_lowercase() == iface))
        .collect();
    matches
        .iter()
        .find(|d| d.name.to_lowercase().contains("output"))
        .or(matches.first())
        .copied()
}

/// Resolve a device by 0-based index into `list`, exact name, or substring.
pub fn resolve<'a>(list: &'a [DeviceEntry], query: &str) -> Option<&'a DeviceEntry> {
    if let Ok(i) = query.parse::<usize>()
        && let Some(d) = list.get(i)
    {
        return Some(d);
    }
    let q = query.to_lowercase();
    list.iter()
        .find(|d| d.name.to_lowercase() == q)
        .or_else(|| list.iter().find(|d| d.name.to_lowercase().contains(&q)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str) -> DeviceEntry {
        DeviceEntry {
            id: name.into(),
            name: name.into(),
        }
    }

    #[test]
    fn parses_interface() {
        assert_eq!(
            interface_name("CABLE Input (VB-Audio Virtual Cable)"),
            Some("VB-Audio Virtual Cable")
        );
        assert_eq!(interface_name("Speakers"), None);
        assert_eq!(
            interface_name("Speakers (High Definition Audio Device)"),
            Some("High Definition Audio Device")
        );
    }

    #[test]
    fn picks_vb_cable_first() {
        let outs = vec![
            e("Line (Voicemod Virtual Audio Device (WDM))"),
            e("CABLE Input (VB-Audio Virtual Cable)"),
        ];
        let c = cable_candidates(&outs);
        assert_eq!(c.len(), 2);
        assert_eq!(
            auto_pick_cable(&c).unwrap().name,
            "CABLE Input (VB-Audio Virtual Cable)"
        );
    }

    #[test]
    fn hides_virtual_outputs_from_monitor() {
        let outs = vec![
            e("Headphones (USB Headset)"),
            e("CABLE Input (VB-Audio Virtual Cable)"),
            e("Line (Voicemod Virtual Audio Device (WDM))"),
        ];
        let names: Vec<_> = monitor_candidates(&outs)
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert_eq!(names, ["Headphones (USB Headset)"]);
    }

    #[test]
    fn finds_cable_capture_side() {
        let cable = e("CABLE Input (VB-Audio Virtual Cable)");
        let ins = vec![
            e("Microphone (High Definition Audio Device)"),
            e("CABLE Output (VB-Audio Virtual Cable)"),
        ];
        assert_eq!(
            cable_capture_side(&cable, &ins).unwrap().name,
            "CABLE Output (VB-Audio Virtual Cable)"
        );
        assert!(is_virtual_input("CABLE Output (VB-Audio Virtual Cable)"));
        assert!(!is_virtual_input("Microphone (USB Headset)"));
    }

    #[test]
    fn resolves_by_index_name_and_substring() {
        let list = vec![
            e("Microphone (USB Headset)"),
            e("Microphone (High Definition Audio Device)"),
        ];
        assert_eq!(resolve(&list, "1").unwrap().name, list[1].name);
        assert_eq!(resolve(&list, "usb headset").unwrap().name, list[0].name);
        assert_eq!(
            resolve(&list, "Microphone (High Definition Audio Device)").unwrap().name,
            list[1].name
        );
        assert!(resolve(&list, "nope").is_none());
    }
}
