//! Quit hotkey. Moonlight's own quit combo is hardcoded (Start+Select+L1+R1)
//! and only disconnects, so the PC watches Sunshine's virtual gamepads during a
//! session: when every combo button is held for `hold_ms`, the running app is
//! closed through the Sunshine / Apollo API (ends the game, the stream and the session).
//!
//! With Moonlight's own combo (the default) the client leaves as soon as the fourth
//! button goes down and never sends the four together: the PC sees two or three of them
//! and then the virtual pad goes away, which counts as the hotkey too.
//!
//! Moonlight Extended keeps Create + PS for its Quick Menu and drops every Create press,
//! so neither its own combo nor ours ever completes: with Apollo, `select` is not waited
//! for (see [`required_codes`]).
//!
//! The watcher outlives the server, so on Windows it also closes the game when a server
//! restart (Remote Desktop taking the screen) ended `launch` without running `session stop`.
//!
//! `session start` spawns `tvgames hotkey-watch` in the background; `session stop`
//! kills it.
//!
//! Linux reads the evdev devices whose name contains `device_match`. Windows
//! polls XInput (Sunshine's pads are virtual Xbox 360 controllers there):
//! XInput has no device names, so any pad counts, and `guide` is not reported.
//! Windows also reads DualSense / DualSense Edge pads connected straight to the PC
//! (USB or Bluetooth) over HID, read-only, so a game keeps all their features
//! (adaptive triggers, haptics) while the stream only carries video and audio. The
//! virtual DualSense of Apollo Extended has the same USB ids and reports, so it is
//! read the same way.

use crate::config::{cache_dir, Config, Server};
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
#[cfg(unix)]
const EV_ABS: u16 = 0x03;
/// `struct input_event` on 64-bit Linux: timeval (16) + type (2) + code (2) + value (4).
#[cfg(unix)]
const EVENT_SIZE: usize = 24;
/// An analog trigger (0..=255) counts as held above this (XInput's own threshold).
const TRIGGER_THRESHOLD: i32 = 30;
/// Moonlight's hardcoded quit combo: select, start, l1, r1.
const MOONLIGHT_QUIT: [u16; 4] = [SELECT, 0x13b, 0x136, 0x137];
const SELECT: u16 = 0x13a;
/// How soon after the combo the pad must go away (measured: about half a second). Below
/// the 10 s the server takes to notice a dropped connection, which must not close the game.
const CLIENT_QUIT_WINDOW: Duration = Duration::from_secs(2);
/// The client left the stream with its own quit combo.
static CLIENT_QUIT: AtomicBool = AtomicBool::new(false);
const WATCH_ARG: &str = "hotkey-watch";

pub fn button_code(name: &str) -> Option<u16> {
    Some(match name.to_ascii_lowercase().as_str() {
        "a" | "south" => 0x130,
        "b" | "east" => 0x131,
        "x" | "west" => 0x133,
        "y" | "north" => 0x134,
        "lb" | "l1" => 0x136,
        "rb" | "r1" => 0x137,
        "lt" | "l2" => 0x138,
        "rt" | "r2" => 0x139,
        "select" | "back" | "view" | "create" | "share" => 0x13a,
        "start" | "menu" | "options" => 0x13b,
        "guide" | "mode" | "xbox" | "ps" => 0x13c,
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

/// The buttons that must be held. Moonlight Extended never sends Create (`select`).
fn required_codes(mut combo: HashSet<u16>, server: Server) -> HashSet<u16> {
    if server == Server::Apollo && combo == HashSet::from(MOONLIGHT_QUIT) {
        combo.remove(&SELECT);
    }
    combo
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

struct Combo {
    /// The configured buttons.
    all: HashSet<u16>,
    /// Those that must be held together (see [`required_codes`]).
    required: HashSet<u16>,
}

impl Combo {
    fn new(all: HashSet<u16>, server: Server) -> Self {
        Self { required: required_codes(all.clone(), server), all }
    }

    fn names(&self, codes: &HashSet<u16>) -> Vec<&'static str> {
        const NAMES: [&str; 13] =
            ["a", "b", "x", "y", "l1", "r1", "l2", "r2", "select", "start", "guide", "l3", "r3"];
        NAMES.into_iter().filter(|n| button_code(n).is_some_and(|c| codes.contains(&c))).collect()
    }
}

#[derive(Default)]
struct PadState {
    pressed: HashSet<u16>,
    combo_since: Option<Instant>,
    /// Combo buttons seen since the last time all were up, for the log.
    seen: HashSet<u16>,
    /// Last time enough of the combo was held to be Moonlight's (see [`almost_combo`]).
    almost_at: Option<Instant>,
}

/// Two or more combo buttons, select or start among them: buttons pressed at the same
/// instant may reach the PC already released. L1 + R1 alone is normal play.
fn almost_combo(pressed: &HashSet<u16>) -> bool {
    pressed.len() >= 2 && (pressed.contains(&0x13a) || pressed.contains(&0x13b))
}

/// Whether a pad that just went away was closed by Moonlight's quit combo.
fn left_with_combo(state: &PadState, combo: &Combo, now: Instant) -> bool {
    combo.all == HashSet::from(MOONLIGHT_QUIT)
        && state.almost_at.is_some_and(|t| now.duration_since(t) <= CLIENT_QUIT_WINDOW)
}

/// Forgets a pad that went away. False if it was not known.
fn forget_pad(pads: &Pads, key: &PathBuf, combo: &Combo) -> bool {
    let Some(state) = pads.lock().unwrap().remove(key) else { return false };
    if left_with_combo(&state, combo, Instant::now()) {
        eprintln!("tvgames: Moonlight left with its quit combo");
        CLIENT_QUIT.store(true, Ordering::Relaxed);
    } else if let Some(t) = state.almost_at {
        eprintln!("tvgames: the pad left {:?} after the last quit combo buttons", t.elapsed());
    }
    true
}

/// Updates `state` with one key event and (re)starts/clears the combo timer.
fn apply_key(state: &mut PadState, combo: &Combo, code: u16, value: i32, now: Instant) {
    if !combo.all.contains(&code) {
        return;
    }
    let was_almost = almost_combo(&state.pressed);
    if value == 0 {
        state.pressed.remove(&code);
    } else {
        state.pressed.insert(code);
        state.seen.insert(code);
    }
    if state.pressed.is_empty() {
        let seen = std::mem::take(&mut state.seen);
        // Tells which buttons the client really sends when the combo does not work.
        if almost_combo(&seen) {
            eprintln!("tvgames: hotkey saw {:?}", combo.names(&seen));
        }
    }
    if was_almost || almost_combo(&state.pressed) {
        state.almost_at = Some(now);
    }
    let complete = combo.required.iter().all(|c| state.pressed.contains(c));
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

/// (button code, value) of an event. Xbox pads report L2/R2 only as the axes
/// ABS_Z/ABS_RZ, which become presses here.
#[cfg(unix)]
fn key_event((ty, code, value): (u16, u16, i32)) -> Option<(u16, i32)> {
    let held = i32::from(value > TRIGGER_THRESHOLD);
    match (ty, code) {
        (EV_KEY, _) => Some((code, value)),
        (EV_ABS, 0x02) => Some((0x138, held)),
        (EV_ABS, 0x05) => Some((0x139, held)),
        _ => None,
    }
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

/// Who started this session. Apollo sets `APOLLO_*` in the environment of its
/// prep-cmd (besides Sunshine's own variables), and the watcher inherits it.
fn session_server(apollo_env: bool) -> Server {
    if apollo_env { Server::Apollo } else { Server::Sunshine }
}

pub fn watch(cfg: &Config) -> Result<()> {
    if !cfg.hotkey.enabled {
        return Ok(());
    }
    let server = session_server(std::env::var_os("APOLLO_APP_ID").is_some());
    let combo = Arc::new(Combo::new(combo_codes(cfg)?, server));
    if combo.all.is_empty() {
        bail!("hotkey.buttons is empty");
    }
    let hold = Duration::from_millis(cfg.hotkey.hold_ms);
    let stop = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&stop))?;
    signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&stop))?;

    let pads: Pads = Arc::default();
    #[cfg(windows)]
    let mut hid = {
        // Only DualSense pads are listed, in `scan_dualsense`.
        hidapi::HidApi::disable_device_discovery();
        hidapi::HidApi::new()
    }
    .inspect_err(|e| eprintln!("tvgames: hotkey without DualSense support: {e}"))
    .ok();
    let mut last_scan: Option<Instant> = None;
    eprintln!("tvgames: hotkey watcher waiting for {:?} held {hold:?}", combo.names(&combo.required));
    #[cfg(windows)]
    let mut orphan = crate::launch::OrphanCheck::default();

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
            if last_scan.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
                last_scan = Some(Instant::now());
                scan_dualsense(&mut hid, &pads, &combo);
            }
            poll_xinput(&pads, &combo);
            if orphan.game_left_alone() {
                eprintln!("tvgames: the server ended without closing the game, closing it");
                crate::launch::cleanup_leftover();
                return Ok(());
            }
        }
        let held = pads
            .lock()
            .unwrap()
            .values()
            .any(|p| p.combo_since.is_some_and(|t| t.elapsed() >= hold));
        if held || CLIENT_QUIT.load(Ordering::Relaxed) {
            eprintln!("tvgames: quit hotkey pressed, closing the running app");
            let closed = Sunshine::new(cfg, server).and_then(|s| s.close_app());
            if closed.is_err() {
                // The server did not answer: at least the game must go.
                crate::launch::cleanup_leftover();
            }
            return closed;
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
fn poll_xinput(pads: &Pads, combo: &Combo) {
    use windows_sys::Win32::UI::Input::XboxController::{XInputGetState, XINPUT_STATE};
    let now = Instant::now();
    for slot in 0..4u32 {
        let key = PathBuf::from(format!("xinput{slot}"));
        let mut state: XINPUT_STATE = unsafe { std::mem::zeroed() };
        if unsafe { XInputGetState(slot, &mut state) } != 0 {
            if forget_pad(pads, &key, combo) {
                eprintln!("tvgames: hotkey lost {}", key.display());
            }
            continue;
        }
        let mut map = pads.lock().unwrap();
        let pad = map.entry(key.clone()).or_insert_with(|| {
            eprintln!("tvgames: hotkey watching {}", key.display());
            PadState::default()
        });
        let g = state.Gamepad;
        apply_buttons(pad, combo, g.wButtons, now);
        apply_down(pad, combo, trigger_buttons(g.bLeftTrigger, g.bRightTrigger), now);
    }
}

/// XInput has no L2/R2 buttons, only how far the triggers are pulled.
#[cfg_attr(not(windows), allow(dead_code))]
fn trigger_buttons(left: u8, right: u8) -> [(u16, bool); 2] {
    [(0x138, i32::from(left) > TRIGGER_THRESHOLD), (0x139, i32::from(right) > TRIGGER_THRESHOLD)]
}

/// Applies an XInput button mask as press/release events.
#[cfg_attr(not(windows), allow(dead_code))]
fn apply_buttons(pad: &mut PadState, combo: &Combo, mask: u16, now: Instant) {
    #[cfg(windows)]
    let table = XINPUT_BUTTONS;
    #[cfg(not(windows))]
    let table: [(u16, u16); 2] = [(0x0020, 0x13a), (0x0010, 0x13b)];
    apply_down(pad, combo, table.into_iter().map(|(bit, code)| (code, mask & bit != 0)), now);
}

/// Applies the (code, held) state of each button. Only changes count, so reading a
/// held button again keeps its start time.
fn apply_down(
    pad: &mut PadState,
    combo: &Combo,
    buttons: impl IntoIterator<Item = (u16, bool)>,
    now: Instant,
) {
    for (code, down) in buttons {
        if down != pad.pressed.contains(&code) {
            apply_key(pad, combo, code, i32::from(down), now);
        }
    }
}

#[cfg(windows)]
const SONY_VID: u16 = 0x054c;
/// DualSense, DualSense Edge.
#[cfg(windows)]
const DUALSENSE_PIDS: [u16; 2] = [0x0ce6, 0x0df2];

/// (index into the 3 button bytes, bit, evdev code).
const DUALSENSE_BUTTONS: [(usize, u8, u16); 13] = [
    (0, 0x20, 0x130), // Cross
    (0, 0x40, 0x131), // Circle
    (0, 0x10, 0x133), // Square
    (0, 0x80, 0x134), // Triangle
    (1, 0x01, 0x136), // L1
    (1, 0x02, 0x137), // R1
    (1, 0x04, 0x138), // L2
    (1, 0x08, 0x139), // R2
    (1, 0x10, 0x13a), // Create
    (1, 0x20, 0x13b), // Options
    (1, 0x40, 0x13d), // L3
    (1, 0x80, 0x13e), // R3
    (2, 0x01, 0x13c), // PS
];

/// The three button bytes of a DualSense input report, if it is one: report 0x01
/// over USB, 0x31 over Bluetooth (full mode, one extra leading byte) and 0x01 over
/// Bluetooth (simple mode, until a game turns on the full one: DS4-like layout).
/// L2/R2 also count as held by how far they are pulled: Moonlight only sends that.
#[cfg_attr(not(windows), allow(dead_code))]
fn dualsense_button_bytes(report: &[u8], bluetooth: bool) -> Option<[u8; 3]> {
    let start = match (report.first()?, bluetooth) {
        (0x31, _) => 9,
        (0x01, false) => 8,
        (0x01, true) => 5,
        _ => return None,
    };
    let mut bytes: [u8; 3] = report.get(start..start + 3)?.try_into().ok()?;
    let triggers = if start == 5 { start + 3 } else { start - 3 };
    for (i, bit) in [(triggers, 0x04), (triggers + 1, 0x08)] {
        if report.get(i).is_some_and(|&v| i32::from(v) > TRIGGER_THRESHOLD) {
            bytes[1] |= bit;
        }
    }
    Some(bytes)
}

/// (code, held) for every DualSense button.
#[cfg_attr(not(windows), allow(dead_code))]
fn dualsense_buttons(bytes: [u8; 3]) -> impl Iterator<Item = (u16, bool)> {
    DUALSENSE_BUTTONS.into_iter().map(move |(i, bit, code)| (code, bytes[i] & bit != 0))
}

/// Opens every DualSense not read yet and reads it on its own thread.
#[cfg(windows)]
fn scan_dualsense(hid: &mut Option<hidapi::HidApi>, pads: &Pads, combo: &Arc<Combo>) {
    let Some(api) = hid else { return };
    let listed = api
        .reset_devices()
        .and_then(|()| DUALSENSE_PIDS.iter().try_for_each(|&pid| api.add_devices(SONY_VID, pid)));
    if let Err(e) = listed {
        eprintln!("tvgames: hotkey could not list HID devices: {e}");
        return;
    }
    let found: Vec<_> = api
        .device_list()
        // The gamepad collection (Generic Desktop / Game Pad).
        .filter(|d| d.usage_page() == 0x01 && d.usage() == 0x05)
        .map(|d| (d.path().to_owned(), matches!(d.bus_type(), hidapi::BusType::Bluetooth)))
        .collect();
    for (path, bluetooth) in found {
        let key = PathBuf::from(format!("dualsense:{}", path.to_string_lossy()));
        if pads.lock().unwrap().contains_key(&key) {
            continue;
        }
        // Read-only: nothing is written, so the pad's mode and the game's effects stay.
        let dev = match api.open_path(&path) {
            Ok(dev) => dev,
            Err(e) => {
                eprintln!("tvgames: hotkey could not open a DualSense: {e}");
                continue;
            }
        };
        pads.lock().unwrap().insert(key.clone(), PadState::default());
        let bus = if bluetooth { "Bluetooth" } else { "USB" };
        eprintln!("tvgames: hotkey watching a DualSense ({bus})");
        let (pads, combo) = (Arc::clone(pads), Arc::clone(combo));
        std::thread::spawn(move || {
            let mut buf = [0u8; 128];
            let mut reading = false;
            let res = loop {
                match dev.read_timeout(&mut buf, 1000) {
                    Ok(n) => {
                        let Some(bytes) = dualsense_button_bytes(&buf[..n], bluetooth) else {
                            continue;
                        };
                        if !std::mem::replace(&mut reading, true) {
                            eprintln!("tvgames: hotkey reading the DualSense buttons ({bus})");
                        }
                        let mut map = pads.lock().unwrap();
                        let Some(pad) = map.get_mut(&key) else {
                            break Ok(());
                        };
                        apply_down(pad, &combo, dualsense_buttons(bytes), Instant::now());
                    }
                    Err(e) => break Err(e),
                }
            };
            // Disconnected or turned off: forget it so a reconnect is picked up.
            forget_pad(&pads, &key, &combo);
            if let Err(e) = res {
                eprintln!("tvgames: hotkey lost a DualSense ({bus}): {e}");
            }
        });
    }
}

#[cfg(unix)]
fn spawn_reader(path: PathBuf, pads: Pads, combo: Arc<Combo>) {
    std::thread::spawn(move || {
        let res = (|| -> Result<()> {
            use std::io::Read;
            let mut f = std::fs::File::open(&path)?;
            let mut buf = [0u8; EVENT_SIZE];
            loop {
                f.read_exact(&mut buf)?;
                let Some((code, value)) = key_event(parse_event(&buf)) else { continue };
                if let Some(state) = pads.lock().unwrap().get_mut(&path) {
                    apply_key(state, &combo, code, value, Instant::now());
                }
            }
        })();
        // Device went away (stream ended / reconnect): forget it so a new one is picked up.
        forget_pad(&pads, &path, &combo);
        if let Err(e) = res {
            eprintln!("tvgames: hotkey stopped reading {}: {e}", path.display());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sunshine(codes: impl IntoIterator<Item = u16>) -> Combo {
        Combo::new(codes.into_iter().collect(), Server::Sunshine)
    }

    fn combo() -> Combo {
        sunshine([0x13a, 0x13b])
    }

    /// Moonlight Extended drops Create: Options + L1 + R1 is all the PC gets.
    #[test]
    fn apollo_combo_does_not_wait_for_create() {
        let all = combo_codes(&Config::default()).unwrap();
        let t0 = Instant::now();
        for (server, byte, complete) in [
            (Server::Apollo, 0x23, true),  // Options + L1 + R1
            (Server::Apollo, 0x33, true),  // and Create, if it is sent
            (Server::Apollo, 0x03, false), // L1 + R1
            (Server::Apollo, 0x31, false), // no R1
            (Server::Sunshine, 0x23, false),
        ] {
            let c = Combo::new(all.clone(), server);
            let mut s = PadState::default();
            apply_down(&mut s, &c, dualsense_buttons([0x08, byte, 0x00]), t0);
            assert_eq!(s.combo_since.is_some(), complete, "{server:?} {byte:#x}");
        }
        // Other combos are used as configured.
        let other = HashSet::from([SELECT, 0x13b]);
        assert_eq!(required_codes(other.clone(), Server::Apollo), other);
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
    fn dualsense_reports_by_transport() {
        // D-pad released (8) in the low nibble, Create + Options held.
        let held = [0x08, 0x30, 0x00];
        let mut usb = vec![0u8; 64];
        usb[0] = 0x01;
        usb[8..11].copy_from_slice(&held);
        assert_eq!(dualsense_button_bytes(&usb, false), Some(held));
        let mut bt_full = vec![0u8; 78];
        bt_full[0] = 0x31;
        bt_full[9..12].copy_from_slice(&held);
        assert_eq!(dualsense_button_bytes(&bt_full, true), Some(held));
        let bt_simple = [0x01, 0x80, 0x80, 0x80, 0x80, 0x08, 0x30, 0x00, 0, 0];
        assert_eq!(dualsense_button_bytes(&bt_simple, true), Some(held));
        // Other reports and short reads are ignored.
        assert_eq!(dualsense_button_bytes(&[0x05, 1, 2, 3], false), None);
        assert_eq!(dualsense_button_bytes(&[0x01, 0, 0], false), None);
        assert_eq!(dualsense_button_bytes(&[], false), None);
    }

    #[test]
    fn dualsense_create_options_drive_the_combo() {
        let c = combo();
        let mut s = PadState::default();
        let t0 = Instant::now();
        apply_down(&mut s, &c, dualsense_buttons([0x28, 0x10, 0x00]), t0); // Cross + Create
        assert!(s.combo_since.is_none());
        apply_down(&mut s, &c, dualsense_buttons([0x08, 0x30, 0x00]), t0); // Create + Options
        assert_eq!(s.combo_since, Some(t0));
        let later = t0 + Duration::from_millis(50);
        apply_down(&mut s, &c, dualsense_buttons([0x08, 0x30, 0x00]), later);
        assert_eq!(s.combo_since, Some(t0));
        apply_down(&mut s, &c, dualsense_buttons([0x08, 0x20, 0x00]), t0); // Create released
        assert!(s.combo_since.is_none());
    }

    /// The default combo: Create + Options + L1 + R1.
    #[test]
    fn default_combo_needs_all_four_buttons() {
        let c = sunshine(combo_codes(&Config::default()).unwrap());
        let t0 = Instant::now();
        // Byte 1 of the DualSense: L1 0x01, R1 0x02, L2 0x04, Create 0x10, Options 0x20.
        for (byte, complete) in [(0x33, true), (0x30, false), (0x31, false), (0x32, false), (0x35, false)] {
            let mut s = PadState::default();
            apply_down(&mut s, &c, dualsense_buttons([0x08, byte, 0x00]), t0);
            assert_eq!(s.combo_since.is_some(), complete, "{byte:#x}");
        }
    }

    /// XInput: L2 comes from the trigger, not from the button mask.
    #[test]
    fn xinput_trigger_counts_as_l2() {
        let c = sunshine([0x13a, 0x13b, 0x136, 0x138]);
        let t0 = Instant::now();
        for (l2, complete) in [(255, true), (30, false)] {
            let mut s = PadState::default();
            let xinput = [(0x13a, true), (0x13b, true), (0x136, true)];
            apply_down(&mut s, &c, xinput.into_iter().chain(trigger_buttons(l2, 0)), t0);
            assert_eq!(s.combo_since.is_some(), complete, "L2 at {l2}");
        }
    }

    #[test]
    fn dualsense_triggers_count_when_pulled() {
        let mut usb = [0u8; 64];
        usb[0] = 0x01;
        usb[5] = 255; // L2, without its button bit
        assert_eq!(dualsense_button_bytes(&usb, false), Some([0, 0x04, 0]));
        let mut bt = [0u8; 78];
        bt[0] = 0x31;
        bt[7] = 255; // R2
        assert_eq!(dualsense_button_bytes(&bt, true), Some([0, 0x08, 0]));
        let bt_simple = [0x01, 0x80, 0x80, 0x80, 0x80, 0x08, 0, 0, 255, 0];
        assert_eq!(dualsense_button_bytes(&bt_simple, true), Some([0x08, 0x04, 0]));
    }

    /// Moonlight never sends its own combo: three buttons, everything released, pad gone.
    #[test]
    fn client_quit_combo_counts_when_the_pad_goes_away() {
        let c = sunshine(combo_codes(&Config::default()).unwrap());
        let t0 = Instant::now();
        let press = |c: &Combo, bytes: &[u8]| {
            let mut s = PadState::default();
            for &b in bytes {
                apply_down(&mut s, c, dualsense_buttons([0x08, b, 0x00]), t0);
            }
            s
        };
        let left = press(&c, &[0x10, 0x30, 0x31, 0x00]);
        assert!(left.combo_since.is_none());
        assert!(left_with_combo(&left, &c, t0 + Duration::from_millis(300)));
        // Pad lost long after (dropped connection), or without the combo: not a quit.
        assert!(!left_with_combo(&left, &c, t0 + Duration::from_secs(10)));
        assert!(left_with_combo(&press(&c, &[0x30, 0x00]), &c, t0));
        assert!(!left_with_combo(&press(&c, &[0x03, 0x00]), &c, t0)); // L1 + R1
        assert!(!left_with_combo(&press(&c, &[0x20, 0x00]), &c, t0)); // Options
        assert!(!left_with_combo(&PadState::default(), &c, t0));
        // Moonlight does not leave with other combos.
        let other = combo();
        assert!(!left_with_combo(&press(&other, &[0x30, 0x00]), &other, t0));
    }

    #[cfg(unix)]
    #[test]
    fn trigger_axes_count_as_buttons() {
        assert_eq!(key_event((EV_ABS, 0x02, 255)), Some((0x138, 1)));
        assert_eq!(key_event((EV_ABS, 0x02, 0)), Some((0x138, 0)));
        assert_eq!(key_event((EV_ABS, 0x00, 255)), None);
        assert_eq!(key_event((EV_KEY, 0x13b, 1)), Some((0x13b, 1)));
    }

    #[test]
    fn dualsense_ps_is_guide() {
        let guide = sunshine([0x13c]);
        let mut s = PadState::default();
        let t0 = Instant::now();
        apply_down(&mut s, &guide, dualsense_buttons([0x08, 0x00, 0x01]), t0);
        assert_eq!(s.combo_since, Some(t0));
    }

    #[test]
    fn button_names() {
        assert_eq!(button_code("Select"), Some(0x13a));
        assert_eq!(button_code("start"), Some(0x13b));
        assert_eq!(button_code("nope"), None);
    }
}
