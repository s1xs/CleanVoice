//! Small Windows integrations used by the Settings tab:
//! the "Start with Windows" Run key and the default recording device.

use windows::{
    Win32::{
        Foundation::ERROR_SUCCESS,
        Media::Audio::{
            DEVICE_STATE_ACTIVE, ERole, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture,
            eCommunications, eConsole, eMultimedia,
        },
        System::{
            Com::{
                CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
                CoUninitialize,
            },
            Registry::{
                HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey,
                RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
            },
        },
    },
    core::{GUID, HRESULT, IUnknown, Interface, PCWSTR, w},
};

// ── Single instance ─────────────────────────────────────────────────────────

/// Named event the first instance owns; later launches signal it to show.
const SHOW_EVENT: PCWSTR = w!("Local\\CleanVoice.SingleInstance.Show");

pub enum Instance {
    /// We are the only CleanVoice. Holds the show-request event, if it could
    /// be created (without it the app simply runs unguarded).
    First(Option<isize>),
    /// Another CleanVoice is running and has been told to show its window.
    Running,
}

/// Claim the single-instance slot. If CleanVoice already runs, ask it to
/// bring its window up (when `show_existing`) and report `Running`.
pub fn single_instance(show_existing: bool) -> Instance {
    use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::{CreateEventW, SetEvent};
    use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};

    // SAFETY: plain Win32 calls on a handle we own.
    let Ok(event) = (unsafe { CreateEventW(None, false, false, SHOW_EVENT) }) else {
        return Instance::First(None);
    };
    if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
        // Kept open for the life of the process: it is the instance marker.
        return Instance::First(Some(event.0 as isize));
    }
    if show_existing {
        unsafe {
            // We were just launched by the user, so we may hand the running
            // instance the right to come to the foreground.
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let _ = SetEvent(event);
        }
    }
    let _ = unsafe { CloseHandle(event) };
    Instance::Running
}

/// Call `on_show` each time a later launch asks this instance to show itself.
pub fn on_show_request(event: isize, on_show: impl Fn() + Send + 'static) {
    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    std::thread::Builder::new()
        .name("single-instance".into())
        .spawn(move || {
            let event = HANDLE(event as *mut _);
            // SAFETY: the event handle stays open for the whole process.
            while unsafe { WaitForSingleObject(event, INFINITE) } == WAIT_OBJECT_0 {
                on_show();
            }
        })
        .ok();
}

// ── Start with Windows ──────────────────────────────────────────────────────

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("CleanVoice");
/// Flag the Run entry passes, so the app knows it was started at login.
pub const AUTOSTART_FLAG: &str = "--autostart";

/// Run value written before the rename to CleanVoice.
const LEGACY_RUN_VALUE: PCWSTR = w!("CleanerVoice");

/// Drop the pre-rename Run entry. Returns whether there was one, so the
/// caller can keep "Start with Windows" on under the new name.
pub fn remove_legacy_run_entry() -> bool {
    let Ok(key) = open_run_key(KEY_SET_VALUE) else {
        return false;
    };
    // SAFETY: open key, constant value name.
    let err = unsafe { RegDeleteValueW(key, LEGACY_RUN_VALUE) };
    unsafe {
        let _ = RegCloseKey(key);
    }
    err == ERROR_SUCCESS
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn open_run_key(access: windows::Win32::System::Registry::REG_SAM_FLAGS) -> Result<HKEY, String> {
    let mut key = HKEY::default();
    // SAFETY: valid constant sub-key, out pointer to a local.
    let err = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, access, &mut key) };
    if err == ERROR_SUCCESS {
        Ok(key)
    } else {
        Err(format!("cannot open the Windows startup key (error {})", err.0))
    }
}

fn run_command() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(format!("\"{}\" {AUTOSTART_FLAG}", exe.display()))
}

/// The command currently registered in the Run key, if any.
fn registered_command() -> Option<String> {
    let key = open_run_key(KEY_QUERY_VALUE).ok()?;
    let mut buf = vec![0u16; 1024];
    let mut bytes = (buf.len() * 2) as u32;
    // SAFETY: buffer and its byte length describe the same allocation.
    let err = unsafe {
        RegQueryValueExW(
            key,
            RUN_VALUE,
            None,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    unsafe {
        let _ = RegCloseKey(key);
    }
    if err != ERROR_SUCCESS {
        return None;
    }
    let len = (bytes as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..len]);
    Some(s.trim_end_matches('\0').to_owned())
}

/// Add or remove the HKCU Run entry. Re-writes it when the exe has moved.
pub fn set_start_with_windows(on: bool) -> Result<(), String> {
    if on {
        let cmd = run_command()?;
        if registered_command().as_deref() == Some(cmd.as_str()) {
            return Ok(());
        }
        let key = open_run_key(KEY_SET_VALUE)?;
        let data = wide(&cmd);
        // SAFETY: REG_SZ data is the UTF-16 string including its terminator.
        let bytes = unsafe { std::slice::from_raw_parts(data.as_ptr().cast::<u8>(), data.len() * 2) };
        let err = unsafe { RegSetValueExW(key, RUN_VALUE, None, REG_SZ, Some(bytes)) };
        unsafe {
            let _ = RegCloseKey(key);
        }
        if err == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!("cannot write the Windows startup entry (error {})", err.0))
        }
    } else {
        if registered_command().is_none() {
            return Ok(());
        }
        let key = open_run_key(KEY_SET_VALUE)?;
        let err = unsafe { RegDeleteValueW(key, RUN_VALUE) };
        unsafe {
            let _ = RegCloseKey(key);
        }
        if err == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!("cannot remove the Windows startup entry (error {})", err.0))
        }
    }
}

/// Launched from the Run key: drop the console window Windows opened for us.
pub fn detach_console() {
    use windows::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    let mut pids = [0u32; 4];
    // Only when the console is ours alone (not a terminal the user typed in).
    if unsafe { GetConsoleProcessList(&mut pids) } == 1 {
        let _ = unsafe { FreeConsole() };
    }
}

// ── Default recording device ────────────────────────────────────────────────

/// The WASAPI endpoint id inside a cpal id string (`"wasapi:{0.0.1.00000000}.{…}"`).
pub fn endpoint_id(cpal_id: &str) -> &str {
    cpal_id.strip_prefix("wasapi:").unwrap_or(cpal_id)
}

/// Run `f` on a short-lived MTA thread: the UI thread is already an STA.
fn with_com<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    std::thread::spawn(move || {
        // SAFETY: balanced with CoUninitialize below on this fresh thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let r = f();
        if hr.is_ok() {
            unsafe { CoUninitialize() };
        }
        r
    })
    .join()
    .map_err(|_| "COM worker panicked".to_owned())?
}

/// Endpoint id of the current default recording device (console role).
pub fn default_capture_endpoint() -> Result<String, String> {
    with_com(|| unsafe {
        let en: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
        let dev = en
            .GetDefaultAudioEndpoint(eCapture, eConsole)
            .map_err(|e| e.to_string())?;
        let id = dev.GetId().map_err(|e| e.to_string())?;
        let s = id.to_string().map_err(|e| e.to_string());
        CoTaskMemFree(Some(id.0 as _));
        s
    })
}

/// Whether an endpoint id still names an active device.
pub fn endpoint_active(id: &str) -> bool {
    let id = id.to_owned();
    with_com(move || unsafe {
        let en: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
        let w = wide(&id);
        let dev = en.GetDevice(PCWSTR(w.as_ptr())).map_err(|e| e.to_string())?;
        Ok(dev.GetState().map_err(|e| e.to_string())? == DEVICE_STATE_ACTIVE)
    })
    .unwrap_or(false)
}

// Windows has no public API for changing the default device. Every tool that
// does it (the Sound control panel included) goes through the undocumented
// but long-stable IPolicyConfig interface, implemented by CPolicyConfigClient.
const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const IID_POLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
/// IUnknown (3) + GetMixFormat, GetDeviceFormat, ResetDeviceFormat,
/// SetDeviceFormat, GetProcessingPeriod, SetProcessingPeriod, GetShareMode,
/// SetShareMode, GetPropertyValue, SetPropertyValue (10).
const SET_DEFAULT_ENDPOINT_SLOT: usize = 13;

type SetDefaultEndpointFn = unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR, ERole) -> HRESULT;

/// Make `endpoint` the default recording device for every role.
pub fn set_default_capture_endpoint(endpoint: &str) -> Result<(), String> {
    let endpoint = endpoint.to_owned();
    with_com(move || unsafe {
        let unk: IUnknown = CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)
            .map_err(|e| format!("policy config unavailable: {e}"))?;
        let mut raw = std::ptr::null_mut();
        unk.query(&IID_POLICY_CONFIG, &mut raw)
            .ok()
            .map_err(|e| format!("policy config unavailable: {e}"))?;
        // Owns the reference QueryInterface added; released on drop.
        let policy = IUnknown::from_raw(raw);
        let vtbl = *(raw as *const *const usize);
        let set: SetDefaultEndpointFn = std::mem::transmute(*vtbl.add(SET_DEFAULT_ENDPOINT_SLOT));
        let w = wide(&endpoint);
        for role in [eConsole, eMultimedia, eCommunications] {
            set(raw, PCWSTR(w.as_ptr()), role)
                .ok()
                .map_err(|e| format!("Windows refused the change: {e}"))?;
        }
        drop(policy);
        Ok(())
    })
}

/// These touch the real system (registry, default mic) and put everything
/// back afterwards. Run on purpose: `cargo test --release -- --ignored`.
#[cfg(test)]
mod system_tests {
    use super::*;

    #[test]
    #[ignore]
    fn start_with_windows_round_trip() {
        let before = registered_command();
        set_start_with_windows(true).unwrap();
        assert_eq!(registered_command(), Some(run_command().unwrap()));
        set_start_with_windows(false).unwrap();
        assert_eq!(registered_command(), None);
        if before.is_some() {
            set_start_with_windows(true).unwrap();
        }
    }

    #[test]
    #[ignore]
    fn default_mic_round_trip() {
        use crate::audio::devices;
        let host = cpal::default_host();
        let ins = devices::inputs(&host);
        let outs = devices::outputs(&host);
        let cable = devices::auto_pick_cable(&devices::cable_candidates(&outs))
            .expect("a virtual cable")
            .clone();
        let cable_mic = endpoint_id(&devices::cable_capture_side(&cable, &ins).expect("cable mic").id).to_owned();
        let before = default_capture_endpoint().unwrap();
        // Switch to something other than the current default, so the test
        // proves a change actually happens.
        let target = if before != cable_mic {
            cable_mic
        } else {
            let real = ins.iter().find(|d| !devices::is_virtual_input(&d.name)).expect("a real mic");
            endpoint_id(&real.id).to_owned()
        };
        set_default_capture_endpoint(&target).unwrap();
        let during = default_capture_endpoint().unwrap();
        set_default_capture_endpoint(&before).unwrap();
        let after = default_capture_endpoint().unwrap();
        println!("before {before}\nduring {during}\nafter  {after}");
        assert_eq!(during, target);
        assert_eq!(after, before);
    }
}
