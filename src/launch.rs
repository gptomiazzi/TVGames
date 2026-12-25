//! `tvgames launch <id>`: spawn the game and block until it exits, so Sunshine
//! ends the stream (and runs the `undo` prep-cmd) when the game closes.
//! On SIGTERM/SIGINT/SIGHUP (user quit the app in Moonlight) the game is stopped.
//!
//! Sunshine on Windows ends `launch` without a signal we can catch, so what the
//! game left running (a Steam game outside Sunshine's job, Big Picture) is
//! recorded in `running.json` and stopped by `session stop` ([`cleanup_leftover`]).

use crate::config::cache_dir;
use crate::model::{Game, WaitSpec};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(1000);
/// A launcher-based game must be gone this long before we call it finished
/// (some games restart their own process once at startup).
const GONE_GRACE: Duration = Duration::from_secs(5);
const KILL_GRACE: Duration = Duration::from_secs(10);

pub fn run(game: &Game) -> Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    let signals = [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT, signal_hook::consts::SIGHUP];
    #[cfg(windows)]
    let signals = [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT];
    for sig in signals {
        signal_hook::flag::register(sig, Arc::clone(&stop))?;
    }
    run_until(game, &stop)
}

/// Like [`run`], with an externally controlled stop flag.
pub fn run_until(game: &Game, stop: &AtomicBool) -> Result<()> {
    eprintln!("tvgames: launching {} ({}): {:?}", game.title, game.id, game.launch);
    let mut child = spawn(game)?;
    record_running(game);
    let res = match &game.wait {
        WaitSpec::Child => wait_child(&mut child, stop),
        WaitSpec::Process { pattern, start_timeout_secs } => {
            let res = wait_process(pattern, Duration::from_secs(*start_timeout_secs), stop);
            // Reap the hand-off process (e.g. `steam steam://...`) if it already exited.
            let _ = child.try_wait();
            res
        }
        WaitSpec::UntilStopped { on_stop } => {
            while !stop.load(Ordering::Relaxed) {
                let _ = child.try_wait();
                std::thread::sleep(POLL);
            }
            eprintln!("tvgames: stop requested, running {on_stop:?}");
            run_on_stop(on_stop, &game.env);
            let _ = child.try_wait();
            Ok(())
        }
    };
    let _ = std::fs::remove_file(running_file());
    res
}

fn spawn(game: &Game) -> Result<Child> {
    let (program, args) = game.launch.split_first().context("empty launch command")?;
    let mut cmd = Command::new(program);
    cmd.args(args).envs(game.env.iter().cloned());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Windows games often expect to start in their own folder.
        if let Some(dir) = std::path::Path::new(program).parent().filter(|d| d.is_dir()) {
            cmd.current_dir(dir);
        }
        // A launcher (Steam, Heroic) started here must outlive the stream:
        // keep it out of the job Sunshine kills at the end, like `setsid` on Linux.
        if !matches!(game.wait, WaitSpec::Child) {
            const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
            cmd.creation_flags(CREATE_BREAKAWAY_FROM_JOB);
            match cmd.spawn() {
                Ok(c) => return Ok(c),
                // The job may forbid breakaway: start it inside the job then.
                Err(e) => eprintln!("tvgames: breakaway from Sunshine's job refused ({e}), starting inside it"),
            }
            cmd.creation_flags(0);
        }
    }
    cmd.spawn().with_context(|| format!("spawning {program}"))
}

fn run_on_stop(on_stop: &[String], env: &[(String, String)]) {
    if let Some((p, a)) = on_stop.split_first() {
        let _ = Command::new(p).args(a).envs(env.iter().cloned()).status();
    }
}

fn wait_child(child: &mut Child, stop: &AtomicBool) -> Result<()> {
    loop {
        if let Some(status) = child.try_wait()? {
            eprintln!("tvgames: game exited: {status}");
            return Ok(());
        }
        if stop.load(Ordering::Relaxed) {
            // The whole tree: `flatpak run` exits on SIGTERM but leaves the
            // sandboxed emulator (bwrap → retroarch/pcsx2) running otherwise.
            let tree = process_tree(&[child.id() as i32]);
            eprintln!("tvgames: stop requested, terminating {tree:?}");
            terminate(&tree);
            let _ = child.wait();
            return Ok(());
        }
        std::thread::sleep(POLL);
    }
}

fn wait_process(pattern: &str, start_timeout: Duration, stop: &AtomicBool) -> Result<()> {
    let start = Instant::now();
    eprintln!("tvgames: waiting for a process matching {pattern:?}");
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        if !matching_pids(pattern).is_empty() {
            break;
        }
        if start.elapsed() > start_timeout {
            bail!("game process matching {pattern:?} did not start within {start_timeout:?}");
        }
        std::thread::sleep(POLL);
    }
    eprintln!("tvgames: game is running");
    let mut gone_since: Option<Instant> = None;
    loop {
        let pids = matching_pids(pattern);
        if stop.load(Ordering::Relaxed) {
            let tree = process_tree(&pids);
            eprintln!("tvgames: stop requested, terminating {tree:?}");
            terminate(&tree);
            return Ok(());
        }
        if pids.is_empty() {
            let since = *gone_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= GONE_GRACE {
                eprintln!("tvgames: game exited");
                return Ok(());
            }
        } else {
            gone_since = None;
        }
        std::thread::sleep(POLL);
    }
}

// ------------------------------------------------ leftovers after the stream --

/// What has to be stopped if `launch` dies without cleaning up.
#[derive(Debug, Serialize, Deserialize, PartialEq)]
struct Running {
    id: String,
    pattern: Option<String>,
    on_stop: Vec<String>,
    env: Vec<(String, String)>,
}

fn running_file() -> PathBuf {
    cache_dir().join("running.json")
}

fn record_running(game: &Game) {
    let (pattern, on_stop) = match &game.wait {
        WaitSpec::Child => (None, vec![]),
        WaitSpec::Process { pattern, .. } => (Some(pattern.clone()), vec![]),
        WaitSpec::UntilStopped { on_stop } => (None, on_stop.clone()),
    };
    if pattern.is_none() && on_stop.is_empty() {
        return;
    }
    let r = Running { id: game.id.clone(), pattern, on_stop, env: game.env.clone() };
    let _ = std::fs::create_dir_all(cache_dir());
    if let Err(e) = std::fs::write(running_file(), serde_json::to_string(&r).unwrap_or_default()) {
        eprintln!("tvgames: writing {}: {e}", running_file().display());
    }
}

/// `session stop`: stops what a `launch` that was killed outright left behind.
/// A `launch` that handled the stop itself already removed the record.
pub fn cleanup_leftover() {
    let path = running_file();
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let _ = std::fs::remove_file(&path);
    let Ok(r) = serde_json::from_str::<Running>(&text) else { return };
    if let Some(pattern) = &r.pattern {
        let tree = process_tree(&matching_pids(pattern));
        if !tree.is_empty() {
            eprintln!("tvgames: {} still running after the stream, terminating {tree:?}", r.id);
            terminate(&tree);
        }
    }
    if !r.on_stop.is_empty() {
        eprintln!("tvgames: {} ended without cleanup, running {:?}", r.id, r.on_stop);
        run_on_stop(&r.on_stop, &r.env);
    }
}

/// Tells when a server restart ended `launch` but left the game running: nobody runs
/// `session stop` then.
#[cfg(windows)]
#[derive(Default)]
pub struct OrphanCheck {
    last: Option<Instant>,
    /// `launch` was seen running, so its absence means something.
    seen: bool,
    gone_since: Option<Instant>,
}

#[cfg(windows)]
impl OrphanCheck {
    /// Cheap to call often: it looks at the processes every 2 s.
    pub fn game_left_alone(&mut self) -> bool {
        const EVERY: Duration = Duration::from_secs(2);
        if self.last.is_some_and(|t| t.elapsed() < EVERY) {
            return false;
        }
        self.last = Some(Instant::now());
        // A `launch` that ended by itself, or a `session stop`, removes the record.
        let id = std::fs::read_to_string(running_file())
            .ok()
            .and_then(|t| serde_json::from_str::<Running>(&t).ok())
            .map(|r| r.id);
        let Some(id) = id else {
            self.gone_since = None;
            return false;
        };
        if !matching_pids(&format!("tvgames.exe launch {id} ")).is_empty() {
            self.seen = true;
            self.gone_since = None;
            return false;
        }
        // The server runs `session stop` right after ending `launch`: give it time.
        self.seen && self.gone_since.get_or_insert_with(Instant::now).elapsed() >= GONE_GRACE
    }
}

// ------------------------------------------------------------- processes --

fn cmdline_matches(raw: &[u8], pattern_lower: &str) -> bool {
    if raw.is_empty() {
        return false;
    }
    let mut s: String = raw
        .split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    s.push(' ');
    s.to_lowercase().contains(pattern_lower)
}

/// `roots` plus all their descendants, deepest first (so apps get closed
/// before the wrappers that would otherwise orphan them).
fn tree_from(roots: &[i32], children: &std::collections::HashMap<i32, Vec<i32>>) -> Vec<i32> {
    let mut order = Vec::new();
    let mut queue: std::collections::VecDeque<i32> = roots.iter().copied().collect();
    while let Some(pid) = queue.pop_front() {
        if order.contains(&pid) {
            continue;
        }
        order.push(pid);
        queue.extend(children.get(&pid).into_iter().flatten().copied());
    }
    order.reverse();
    order
}

pub use sys::{matching_pids, process_tree, terminate};

#[cfg(unix)]
mod sys {
    use super::{cmdline_matches, tree_from, KILL_GRACE};
    use std::time::{Duration, Instant};

    /// PIDs whose cmdline (args joined by spaces, plus a trailing space) contains
    /// `pattern`, case-insensitively. Excludes this process.
    pub fn matching_pids(pattern: &str) -> Vec<i32> {
        let me = std::process::id() as i32;
        let pat = pattern.to_lowercase();
        let Ok(entries) = std::fs::read_dir("/proc") else { return vec![] };
        entries
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
            .filter(|&pid| pid != me)
            .filter(|pid| {
                std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|raw| cmdline_matches(&raw, &pat))
            })
            .collect()
    }

    pub fn process_tree(roots: &[i32]) -> Vec<i32> {
        let mut children: std::collections::HashMap<i32, Vec<i32>> = std::collections::HashMap::new();
        if let Ok(entries) = std::fs::read_dir("/proc") {
            for pid in entries.flatten().filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok()) {
                if let Some(ppid) = parent_of(pid) {
                    children.entry(ppid).or_default().push(pid);
                }
            }
        }
        tree_from(roots, &children)
    }

    fn parent_of(pid: i32) -> Option<i32> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // "<pid> (<comm>) <state> <ppid> ..." — comm may contain spaces/parens.
        stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
    }

    /// SIGTERM, then SIGKILL whatever is still alive after `KILL_GRACE`.
    pub fn terminate(pids: &[i32]) {
        for &pid in pids {
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
        let deadline = Instant::now() + KILL_GRACE;
        while Instant::now() < deadline {
            if pids.iter().all(|&p| !alive(p)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        for &pid in pids {
            if alive(pid) {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }

    fn alive(pid: i32) -> bool {
        // Zombies still have a /proc entry; treat state Z as dead.
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|s| s.rsplit_once(')').is_some_and(|(_, rest)| !rest.trim_start().starts_with('Z')))
    }
}

#[cfg(windows)]
mod sys {
    use super::{cmdline_matches, tree_from, KILL_GRACE};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    use sysinfo::{Pid, Process, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

    fn snapshot() -> Option<System> {
        let mut sys = System::new().ok()?;
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always).with_exe(UpdateKind::Always),
        );
        Some(sys)
    }

    /// Executable path, then the cmdline, NUL-separated like `/proc/<pid>/cmdline`.
    fn raw_cmdline(p: &Process) -> Vec<u8> {
        let mut raw = Vec::new();
        if let Some(exe) = p.exe() {
            raw.extend_from_slice(exe.to_string_lossy().as_bytes());
            raw.push(0);
        }
        for a in p.cmd() {
            raw.extend_from_slice(a.to_string_lossy().as_bytes());
            raw.push(0);
        }
        raw
    }

    /// PIDs whose executable path or cmdline (joined by spaces, plus a trailing
    /// space) contains `pattern`, case-insensitively. Excludes this process.
    pub fn matching_pids(pattern: &str) -> Vec<i32> {
        let me = std::process::id();
        let pat = pattern.to_lowercase();
        let Some(sys) = snapshot() else { return vec![] };
        sys.processes()
            .iter()
            .filter(|(pid, _)| pid.as_u32() != me)
            .filter(|(_, p)| cmdline_matches(&raw_cmdline(p), &pat))
            .map(|(pid, _)| pid.as_u32() as i32)
            .collect()
    }

    pub fn process_tree(roots: &[i32]) -> Vec<i32> {
        let Some(sys) = snapshot() else { return roots.to_vec() };
        let mut children: std::collections::HashMap<i32, Vec<i32>> = std::collections::HashMap::new();
        for (pid, p) in sys.processes() {
            let Some(parent) = p.parent().and_then(|pp| sys.process(pp)) else { continue };
            // Windows reuses pids: a "parent" newer than its child is someone else.
            if parent.start_time() <= p.start_time() {
                children.entry(parent.pid().as_u32() as i32).or_default().push(pid.as_u32() as i32);
            }
        }
        tree_from(roots, &children)
    }

    fn taskkill(pid: i32, force: bool) {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = Command::new("taskkill");
        cmd.creation_flags(CREATE_NO_WINDOW);
        if force {
            cmd.arg("/F");
        }
        let _ = cmd.args(["/PID", &pid.to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }

    /// Asks each window to close (`taskkill` without /F sends WM_CLOSE), then
    /// forces whatever is still alive after `KILL_GRACE`.
    pub fn terminate(pids: &[i32]) {
        for &pid in pids {
            taskkill(pid, false);
        }
        let deadline = Instant::now() + KILL_GRACE;
        let alive = |pid: i32| {
            let Ok(mut sys) = System::new() else { return false };
            let p = Pid::from_u32(pid as u32);
            sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[p]), true, ProcessRefreshKind::nothing());
            sys.process(p).is_some()
        };
        while Instant::now() < deadline {
            if pids.iter().all(|&p| !alive(p)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        for &pid in pids {
            if alive(pid) {
                taskkill(pid, true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appid_pattern_does_not_match_longer_ids() {
        let raw = b"/steam/reaper\0SteamLaunch\0AppId=5701\0--\0game\0";
        assert!(!cmdline_matches(raw, "appid=570 "));
        assert!(cmdline_matches(raw, "appid=5701 "));
    }

    #[test]
    fn exe_name_matches_case_insensitively() {
        let raw = b"Z:\\Games\\FH6\\ForzaHorizon6.exe\0";
        assert!(cmdline_matches(raw, &"forzahorizon6.exe".to_lowercase()));
    }

    #[test]
    #[cfg(unix)]
    fn child_wait_returns_when_child_exits() {
        let g = Game {
            id: "t".into(),
            title: "t".into(),
            provider: "test".into(),
            category: "test".into(),
            launcher: false,
            rom: None,
            platform: None,
            launch: vec!["/bin/true".into()],
            env: vec![],
            wait: WaitSpec::Child,
            art: None,
        };
        run(&g).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn until_stopped_runs_on_stop_after_signal() {
        let tmp = tempfile::tempdir().unwrap();
        let flag = tmp.path().join("stopped");
        let g = Game {
            id: "t".into(),
            title: "t".into(),
            provider: "test".into(),
            category: "test".into(),
            launcher: false,
            rom: None,
            platform: None,
            launch: vec!["/bin/true".into()],
            env: vec![],
            wait: WaitSpec::UntilStopped { on_stop: vec!["touch".into(), flag.display().to_string()] },
            art: None,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = Arc::clone(&stop);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1500));
            s2.store(true, Ordering::Relaxed);
        });
        run_until(&g, &stop).unwrap();
        assert!(flag.exists());
    }

    #[test]
    #[cfg(unix)]
    fn stop_kills_grandchildren_too() {
        // wrapper (bash) → inner bash → sleep, like flatpak run → bwrap → emulator.
        let marker = format!("tvgames-tree-{}", std::process::id());
        let g = Game {
            id: "t".into(),
            title: "t".into(),
            provider: "test".into(),
            category: "test".into(),
            launcher: false,
            rom: None,
            platform: None,
            launch: vec!["bash".into(), "-c".into(), format!("bash -c 'exec -a {marker} sleep 30' & wait")],
            env: vec![],
            wait: WaitSpec::Child,
            art: None,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = Arc::clone(&stop);
        let m2 = marker.clone();
        std::thread::spawn(move || {
            // wait until the grandchild exists, then request stop
            for _ in 0..50 {
                if !matching_pids(&format!("{m2} ")).is_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            s2.store(true, Ordering::Relaxed);
        });
        run_until(&g, &stop).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(matching_pids(&format!("{marker} ")).is_empty(), "grandchild survived");
    }

    #[test]
    #[cfg(unix)]
    fn process_wait_tracks_a_matching_process() {
        let marker = format!("tvgames-test-marker-{}", std::process::id());
        // `sh -c 'exec -a <marker> sleep 2'` gives a process whose argv[0] is the marker.
        let g = Game {
            id: "t".into(),
            title: "t".into(),
            provider: "test".into(),
            category: "test".into(),
            launcher: false,
            rom: None,
            platform: None,
            launch: vec!["bash".into(), "-c".into(), format!("exec -a {marker} sleep 2")],
            env: vec![],
            wait: WaitSpec::Process { pattern: format!("{marker} "), start_timeout_secs: 5 },
            art: None,
        };
        let t = Instant::now();
        run(&g).unwrap();
        // ran ~2s, then GONE_GRACE
        assert!(t.elapsed() >= Duration::from_secs(2));
    }

    #[cfg(windows)]
    fn game(launch: &[&str], wait: WaitSpec) -> Game {
        Game {
            id: "t".into(),
            title: "t".into(),
            provider: "test".into(),
            category: "test".into(),
            launcher: false,
            rom: None,
            platform: None,
            launch: launch.iter().map(|s| s.to_string()).collect(),
            env: vec![],
            wait,
            art: None,
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_child_wait_returns_when_child_exits() {
        run(&game(&["cmd", "/c", "exit 0"], WaitSpec::Child)).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_matches_executable_path() {
        // `ping -n 3` has no path in its cmdline; it is found by C:\Windows\System32\PING.EXE.
        let mut child = Command::new("ping").args(["-n", "3", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let found = matching_pids(r"\system32\ping.exe");
        let _ = child.wait();
        assert!(found.contains(&(child.id() as i32)), "{found:?}");
    }

    #[cfg(windows)]
    #[test]
    fn windows_stop_kills_grandchildren_too() {
        // cmd → ping, like Heroic → game: the grandchild must go too.
        let count = 40 + std::process::id() % 50;
        let marker = format!("-n {count} 127.0.0.1");
        let g = game(&["cmd", "/c", &format!("ping {marker} >nul")], WaitSpec::Child);
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = Arc::clone(&stop);
        let m2 = marker.clone();
        std::thread::spawn(move || {
            for _ in 0..50 {
                if matching_pids(&m2).len() >= 2 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            s2.store(true, Ordering::Relaxed);
        });
        run_until(&g, &stop).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(matching_pids(&marker).is_empty(), "grandchild survived");
    }
}
