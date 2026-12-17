# CleanVoice

A small mic processor for Windows: noise
reduction, noise gate, 3-band EQ (Bass / Middle / Treble), dry–wet mix, voice
and master volume, mute, and a Hear Myself monitor, rendered into a virtual
cable so any app can use it as a microphone.

One dark window with live meters, an EQ response curve and faders, plus a tray
icon and global hotkeys. No accounts, no network. One process, three audio
streams, atomics between the UI thread and the audio callbacks.

## Signal chain

```
mic ─► DC block ─► 80 Hz rumble HPF ─► noise reduction (RNNoise, 10 ms)
    ─► gate ─► 3-band EQ ─► mix (dry ↔ EQ'd) ─► voice volume
    ─► master volume × mute ─► limiter ─┬─► virtual cable
                                        └─► Hear Myself (optional)
```

- Noise reduction always runs so timing never shifts; the amount crossfades
  between the delayed dry signal and the denoised one.
- The gate's detector listens above 150 Hz, so fan hum can't hold it open.
- EQ is a low shelf at 150 Hz, a bell at 1 kHz (Q 0.7) and a high shelf at
  4 kHz. Slider 0 = flat, 100 = +12 dB. Gains glide instead of jumping.
- Every control is read once per 10 ms frame and ramped across it, so moving a
  slider never clicks.
- The monitor is fed from the same processed ring as the cable: no extra DSP
  delay, only the device buffer.

## Build

```powershell
cargo build --release
```

Binary: `target\release\cleanvoice.exe`

## Run

```powershell
# see endpoints (0-based indexes, substring match also works)
cleanvoice --list

# auto-pick the first virtual cable, first mic
cleanvoice

# explicit endpoints, monitor on the USB headset
cleanvoice --mic "USB Headset" --out "VB-Audio Virtual Cable" --monitor "USB Headset" --hear

# apply a preset and start muted
cleanvoice --preset broadcast --mute

# old terminal mode (no window)
cleanvoice --console

# open straight to Settings; open the mic in WASAPI exclusive mode
cleanvoice --settings
cleanvoice --exclusive
```

With no `--mic`, the Windows default recording device is used, unless that is
a virtual cable (then the first real mic). Hear Myself plays on the device
picked in Settings, or the Windows default playback device.

`--out` must be a **playback** endpoint that feeds a cable (`CABLE Input`,
`VoiceMeeter Input`, `Line (Voicemod Virtual Audio Device)`, …). The app plays
into the cable; other apps then select the cable's capture side as their mic.

## Window

Default launch opens the CleanVoice window. It has two tabs, **Voice** and
**Settings**. Messages (a saved device that isn't plugged in, an exclusive-mode
fallback, Hear Myself turned off by the loop guard) appear at the top until
dismissed.

Voice tab:

- **Signal** — live input and output meters (dBFS, peak hold), gate LED.
- **Equaliser** — the real combined frequency response of the three bands and
  one fader per band (Bass 150 Hz shelf, Middle 1 kHz bell, Treble 4 kHz shelf).
- **Processing** — noise reduction amount, gate threshold, dry/wet mix, limiter.
- **Output** — voice and master level.
- **Footer** — preset chips (`Clean`, `Warm`, `Broadcast`, `Flat`), MUTE and
  HEAR MYSELF buttons, and the active endpoints.

Settings tab:

- **General**: Start with Windows (HKCU `Run` key), Start in system tray,
  Minimize to the system tray on closing.
- **Audio devices**: input (mic) and output (Hear Myself) dropdowns by real
  device name, and *Refresh devices*. Switching reopens the streams at once.
  Choices are saved; a saved device that isn't plugged in falls back to the
  Windows default with a message. Any rate/channel count works (44.1/48 kHz,
  mono/stereo); stereo mics with a dead or phase-inverted channel are handled.
- **Advanced Audio Settings** (click the arrow): Set CleanVoice as default
  input device (makes the cable's recording side, e.g. `CABLE Output`, the
  Windows default mic for every role and restores the previous one when turned
  off), Eliminate popping (bigger buffers), Mic exclusive mode (WASAPI
  exclusive, falls back to shared with a message), Avoid audio loops.
- **Keybinds**: Hear myself and Mute voice. Both start unbound on a fresh
  install.
  Click the button, then press a key or mouse button 3/4/5; Esc cancels.

Closing the window hides it to the tray (unless that setting is off); audio
keeps running and the keybinds stay live. Left-click or double-click the tray
icon, or use **Open** in the tray menu, to bring it back. Quit from the tray
menu (or `quit` on stdin) to exit. With `--no-tray` the close button exits.

## Live controls

The window, the tray icon, the global hotkeys and (when stdin is attached) the
console all drive the same atomics, so they always agree.

| Hotkey | Action |
| --- | --- |
| `Ctrl+Shift+M` | mute |
| `Ctrl+Shift+H` | Hear Myself |
| `Ctrl+Shift+N` | noise reduction |
| `Ctrl+Shift+P` | cycle preset |
| your keybind (set in Settings) | Hear Myself |
| your keybind (set in Settings) | mute |

The rebindable keybinds use low-level keyboard/mouse hooks so mouse buttons
work and they fire in games; they never swallow the key. Windows does not pass
input to them while an app running as administrator has focus.

**Avoid audio loops** watches the Hear Myself signal for feedback (loud,
sustained, tone-like sound with no pauses for 1.5 s) and turns Hear Myself off
with a message.

Tray menu: Open, Hear Myself, mute, noise reduction, the four presets, Quit. `--no-tray` / `--no-hotkeys` disable either side; a hotkey already
claimed by another app is reported and the rest still register.

The window (or `--console`) also reads commands from stdin while audio runs:

```
bass 80          middle 20       treble 55
mix 100          voice 100       master 90
mute on|off|toggle
nr on|off|70     gate on|off|-45
hear on|off      limiter on|off
preset clean|flat|warm|broadcast
status           save            devices           quit
```

Settings persist to `%APPDATA%\CleanVoice\config.json` (window: saved a few
seconds after the last change and on exit; `--console`: on `quit`. `--no-save`
turns persistence off).

## Endpoint watchdog

Every 2 s the app checks that the mic, the cable and the monitor still exist.
If one unplugs or vanishes, audio stops cleanly (the window shows `PAUSED` and
an inline status message; the console mode prints one); when the endpoint comes
back the streams are rebuilt without restarting the app. Rebuilds retry every
tick, so a device that Windows takes a moment to initialise still recovers.

## Latency

Roughly one 10 ms frame plus the cable's buffer (20–30 ms prefill, drift
corrected against the capture clock). Hear Myself runs a tighter 12–20 ms
cushion. *Eliminate popping* (or `--large-buffer`) doubles the cushion at the
cost of ~30 ms if a machine crackles.

## Tests

```powershell
cargo test --release
```

Covers EQ band placement and response, flat response at 0, gate hold/rumble
rejection, limiter ceiling, frame alignment, resampler ratios, cable auto-pick,
preset matching, the mute/passthrough paths, the feedback detector, stereo
downmix and keybind names.

`cargo test --release -- --ignored` also runs two system tests that change the
real Windows startup entry and default mic, then put them back.

## Files

```
src/main.rs          CLI, console REPL, status, mode switch
src/ui/mod.rs        window: state, events, layout
src/ui/theme.rs      palette, fonts, spacing
src/ui/widgets.rs    painted meters, faders, switches, EQ curve
src/ui/settings.rs   Settings tab
src/control.rs       tray icon, global hotkeys, endpoint watcher
src/keybinds.rs      rebindable global keybinds (keyboard + mouse hooks)
src/winsys.rs        Start with Windows, default recording device
src/config.rs        config.json, presets, endpoint resolution
src/audio/mod.rs     engine: mic + cable + monitor
src/audio/stream.rs  cpal streams, ring buffering, drift correction, downmix,
                     feedback detector
src/audio/exclusive.rs  WASAPI exclusive-mode mic capture
src/audio/pipeline.rs  the 48 kHz chain
src/audio/params.rs  lock-free shared state
src/dsp/             biquads, EQ, gate, limiter, RNNoise, resampler
```
