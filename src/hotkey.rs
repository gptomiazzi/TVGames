//! Quit hotkey. Moonlight's own quit combo is hardcoded (Start+Select+LB+RB)
//! and only disconnects, so the PC watches Sunshine's virtual gamepads during a
//! session: when every combo button is held for `hold_ms`, the running app is
//! closed through the Sunshine API (ends the game, the stream and the session).
//!
//! `session start` spawns `tvgames hotkey-watch` in the background; `session stop`
//! kills it.
//!
//! Linux reads the evdev devices whose name contains `device_match`. Windows
//! polls XInput (Sunshine's pads are virtual Xbox 360 controllers there):
//! XInput has no device names, so any pad counts, and `guide` is not reported.

use crate::config::{cache_dir, Config};
use crate::sunshine::Sunshine;
use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(unix)]
const EV_KEY: u16 = 0x01;
/// `struct input_event` on 64-bit Linux: timeval (16) + type (2) + code (2) + value (4).
#[cfg(unix)]
const EVENT_SIZE: usize = 24;
const WATCH_ARG: &str = "hotkey-watch";

pub fn button_code(name: &str) -> Option<u16> {
    Some(match name.to_ascii_lowercase().as_str() {
        "a" | "south" => 0x130,
        "b" | "east" => 0x131,
        "x" | "west" => 0x133,
        "y" | "north" => 0x134,
        "lb" | "l1" => 0x136,
        "rb" | "r1" => 0x137,
        "select" | "back" | "view" => 0x13a,
        "start" | "menu" => 0x13b,
        "guide" | "mode" | "xbox" => 0x13c,
        "l3" => 0x13d,
        "r3" => 0x13e,
        _ => return None,
    })
}

fn combo_codes(cfg: &Config) -> Result<HashSet<u16>> {
    cfg.hotkey
        .buttons
        .iter()
        .map(|b| button_code(b).with_context(|| format!("hotkey: unknown button {b:?}")))
        .collect()
}

fn pid_file() -> PathBuf {
    cache_dir().join("hotkey-watch.pid")
}

/// Starts the background watcher (replacing a stale one).
pub fn spawn_watcher() -> Result<()> {
    stop_watcher();
    let exe = std::env::current_exe()?;
    let mut cmd = Command::new(exe);
    cmd.arg(WATCH_ARG).stdin(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Own process group: not part of Sunshine's prep-cmd/app groups.
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window, and out of Sunshine's job if the job allows it.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB);
        if let Ok(child) = cmd.spawn() {
            return record_watcher(child.id());
        }
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let child = cmd.spawn().context("spawning hotkey watcher")?;
    record_watcher(child.id())
}

fn record_watcher(pid: u32) -> Result<()> {
    std::fs::create_dir_all(cache_dir())?;
    std::fs::write(pid_file(), pid.to_string())?;
    eprintln!("tvgames: hotkey watcher started (pid {pid})");
    Ok(())
}

pub fn stop_watcher() {
    let Ok(text) = std::fs::read_to_string(pid_file()) else { return };
    let _ = std::fs::remove_file(pid_file());
    let Ok(pid) = text.trim().parse::<i32>() else { return };
    // Only kill it if that pid is still our watcher.
    if !crate::launch::matching_pids(&format!(" {WATCH_ARG} ")).contains(&pid) {
        return;
    }
    #[cfg(unix)]
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    // It has no window to close: end it outright.
    #[cfg(windows)]
    let _ = Command::new("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    eprintln!("tvgames: hotkey watcher stopped (pid {pid})");
}

#[derive(Default)]
struct PadState {
    pressed: HashSet<u16>,
    combo_since: Option<Instant>,
}

/// Updates `state` with one key event and (re)starts/clears the combo timer.
fn apply_key(state: &mut PadState, combo: &HashSet<u16>, code: u16, value: i32, now: Instant) {
    if !combo.contains(&code) {
        return;
    }
    if value == 0 {
        state.pressed.remove(&code);
    } else {
        state.pressed.insert(code);
    }
    let complete = combo.iter().all(|c| state.pressed.contains(c));
    state.combo_since = match (complete, state.combo_since) {
        (true, Some(t)) => Some(t),
        (true, None) => Some(now),
        (false, _) => None,
    };
}

/// (type, code, value) of a raw `input_event`.
#[cfg(unix)]
fn parse_event(buf: &[u8; EVENT_SIZE]) -> (u16, u16, i32) {
    let ty = u16::from_ne_bytes([buf[16], buf[17]]);
    let code = u16::from_ne_bytes([buf[18], buf[19]]);
    let value = i32::from_ne_bytes([buf[20], buf[21], buf[22], buf[23]]);
    (ty, code, value)
}

/// `/dev/input/eventN` of every device whose name contains `name_match`.
#[cfg(unix)]
fn find_pads(devices: &str, name_match: &str) -> Vec<PathBuf> {
    devices
        .split("\n\n")
        .filter(|block| {
            block.lines().any(|l| l.starts_with("N: Name=") && l.contains(name_match))
                && block.lines().any(|l| l.starts_with("H: Handlers=") && l.contains("js"))
        })
        .filter_map(|block| {
            let handlers = block.lines().find_map(|l| l.strip_prefix("H: Handlers="))?;
            let ev = handlers.split_whitespace().find(|h| h.starts_with("event"))?;
            Some(PathBuf::from(format!("/dev/input/{ev}")))
        })
        .collect()
}

pub fn watch(cfg: &Config) -> Result<()> {
    if !cfg.hotkey.enabled {
        return Ok(());
    }
    let combo = Arc::new(combo_codes(cfg)?);
    if combo.is_empty() {
        bail!("hotkey.buttons is empty");
    }
    let hold = Duration::from_millis(cfg.hotkey.hold_ms);
    let stop = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&stop))?;
    signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&stop))?;

    let pads: Pads = Arc::default();
    let mut last_scan: Option<Instant> = None;
    eprintln!("tvgames: hotkey watcher waiting for {:?} held {hold:?}", cfg.hotkey.buttons);

    while !stop.load(Ordering::Relaxed) {
        #[cfg(unix)]
        if last_scan.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
            last_scan = Some(Instant::now());
            let devices = std::fs::read_to_string("/proc/bus/input/devices").unwrap_or_default();
            for path in find_pads(&devices, &cfg.hotkey.device_match) {
                let mut map = pads.lock().unwrap();
                if map.contains_key(&path) {
                    continue;
                }
                map.insert(path.clone(), PadState::default());
                drop(map);
                eprintln!("tvgames: hotkey watching {}", path.display());
                spawn_reader(path, Arc::clone(&pads), Arc::clone(&combo));
            }
        }
        #[cfg(windows)]
        {
            let _ = &mut last_scan;
            poll_xinput(&pads, &combo);
        }
        let triggered = pads
            .lock()
            .unwrap()
            .values()
            .any(|p| p.combo_since.is_some_and(|t| t.elapsed() >= hold));
        if triggered {
            eprintln!("tvgames: quit hotkey pressed, closing the running app");
            Sunshine::new(&cfg.sunshine)?.close_app()?;
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Pad key (evdev path, or `xinput<N>` on Windows) -> its state.
type Pads = Arc<Mutex<HashMap<PathBuf, PadState>>>;

/// XInput button bit -> the evdev code the combo is expressed in.
#[cfg(windows)]
const XINPUT_BUTTONS: [(u16, u16); 10] = [
    (0x1000, 0x130), // A
    (0x2000, 0x131), // B
    (0x4000, 0x133), // X
    (0x8000, 0x134), // Y
    (0x0100, 0x136), // LB
    (0x0200, 0x137), // RB
    (0x0020, 0x13a), // Back/Select
    (0x0010, 0x13b), // Start
    (0x0040, 0x13d), // L3
    (0x0080, 0x13e), // R3
];

/// Feeds the current state of each XInput slot into `pads`.
#[cfg(windows)]
fn poll_xinput(pads: &Pads, combo: &HashSet<u16>) {
    use windows_sys::Win32::UI::Input::XboxController::{XInputGetState, XINPUT_STATE};
    let now = Instant::now();
    let mut map = pads.lock().unwrap();
    for slot in 0..4u32 {
        let key = PathBuf::from(format!("xinput{slot}"));
        let mut state: XINPUT_STATE = unsafe { std::mem::zeroed() };
        if unsafe { XInputGetState(slot, &mut state) } != 0 {
            if map.remove(&key).is_some() {
                eprintln!("tvgames: hotkey lost {}", key.display());
            }
            continue;
        }
        let pad = map.entry(key.clone()).or_insert_with(|| {
            eprintln!("tvgames: hotkey watching {}", key.display());
            PadState::default()
        });
        apply_buttons(pad, combo, state.Gamepad.wButtons, now);
    }
}

/// Applies an XInput button mask as press/release events.
#[cfg_attr(not(windows), allow(dead_code))]
fn apply_buttons(pad: &mut PadState, combo: &HashSet<u16>, mask: u16, now: Instant) {
    #[cfg(windows)]
    let table = XINPUT_BUTTONS;
    #[cfg(not(windows))]
    let table: [(u16, u16); 2] = [(0x0020, 0x13a), (0x0010, 0x13b)];
    for (bit, code) in table {
        let down = mask & bit != 0;
        // Re-pressing a held key keeps its start time; only changes matter.
        if down != pad.pressed.contains(&code) {
            apply_key(pad, combo, code, i32::from(down), now);
        }
    }
}

#[cfg(unix)]
fn spawn_reader(path: PathBuf, pads: Pads, combo: Arc<HashSet<u16>>) {
    std::thread::spawn(move || {
        let res = (|| -> Result<()> {
            use std::io::Read;
            let mut f = std::fs::File::open(&path)?;
            let mut buf = [0u8; EVENT_SIZE];
            loop {
                f.read_exact(&mut buf)?;
                let (ty, code, value) = parse_event(&buf);
                if ty == EV_KEY
                    && let Some(state) = pads.lock().unwrap().get_mut(&path)
                {
                    apply_key(state, &combo, code, value, Instant::now());
                }
            }
        })();
        // Device went away (stream ended / reconnect): forget it so a new one is picked up.
        pads.lock().unwrap().remove(&path);
        if let Err(e) = res {
            eprintln!("tvgames: hotkey stopped reading {}: {e}", path.display());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combo() -> HashSet<u16> {
        [0x13a, 0x13b].into_iter().collect()
    }

    #[test]
    fn combo_completes_only_with_all_buttons_and_resets_on_release() {
        let c = combo();
        let mut s = PadState::default();
        let t0 = Instant::now();
        apply_key(&mut s, &c, 0x13a, 1, t0);
        assert!(s.combo_since.is_none());
        apply_key(&mut s, &c, 0x130, 1, t0); // A: not part of the combo
        apply_key(&mut s, &c, 0x13b, 1, t0);
        assert_eq!(s.combo_since, Some(t0));
        // key repeat (value 2) keeps the original start time
        apply_key(&mut s, &c, 0x13b, 2, t0 + Duration::from_millis(500));
        assert_eq!(s.combo_since, Some(t0));
        apply_key(&mut s, &c, 0x13a, 0, t0);
        assert!(s.combo_since.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn parses_raw_input_event() {
        let mut buf = [0u8; EVENT_SIZE];
        buf[16..18].copy_from_slice(&EV_KEY.to_ne_bytes());
        buf[18..20].copy_from_slice(&0x13bu16.to_ne_bytes());
        buf[20..24].copy_from_slice(&1i32.to_ne_bytes());
        assert_eq!(parse_event(&buf), (EV_KEY, 0x13b, 1));
    }

    #[cfg(unix)]
    #[test]
    fn finds_only_sunshine_gamepads() {
        let devices = "I: Bus=0003\nN: Name=\"GameSir T4 pro\"\nH: Handlers=kbd event9 js0\n\n\
                       I: Bus=0003\nN: Name=\"Sunshine (libvirtualhid) X-Box Series Controller\"\nH: Handlers=kbd event24 js1\n\n\
                       I: Bus=0003\nN: Name=\"libvirtualhid Mouse\"\nH: Handlers=mouse2 event20\n\n\
                       I: Bus=0003\nN: Name=\"Sunshine pad 2\"\nH: Handlers=event9 js2 \n";
        assert_eq!(
            find_pads(devices, "Sunshine"),
            vec![PathBuf::from("/dev/input/event24"), PathBuf::from("/dev/input/event9")]
        );
    }

    #[test]
    fn xinput_mask_drives_the_combo() {
        let c = combo();
        let mut s = PadState::default();
        let t0 = Instant::now();
        apply_buttons(&mut s, &c, 0x0020 | 0x1000, t0); // Back + A
        assert!(s.combo_since.is_none());
        apply_buttons(&mut s, &c, 0x0020 | 0x0010, t0); // Back + Start
        assert_eq!(s.combo_since, Some(t0));
        // Still held on the next poll: the timer keeps running.
        apply_buttons(&mut s, &c, 0x0020 | 0x0010, t0 + Duration::from_millis(50));
        assert_eq!(s.combo_since, Some(t0));
        apply_buttons(&mut s, &c, 0x0010, t0);
        assert!(s.combo_since.is_none());
    }

    #[test]
    fn button_names() {
        assert_eq!(button_code("Select"), Some(0x13a));
        assert_eq!(button_code("start"), Some(0x13b));
        assert_eq!(button_code("nope"), None);
    }
}
