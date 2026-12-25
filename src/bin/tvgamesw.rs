//! `tvgames` without a console, like `pythonw`: the servers run this one on Windows.
//! They start each command in a new console, and Windows 11 hands those over to Windows
//! Terminal, which shows a window for every one of them.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::{Command, exit};

fn main() {
    let name = if cfg!(windows) { "tvgames.exe" } else { "tvgames" };
    let exe = std::env::current_exe().map(|p| p.with_file_name(name)).unwrap_or_else(|_| name.into());
    let mut cmd = Command::new(exe);
    cmd.args(std::env::args_os().skip(1));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // A console with no window, which what `tvgames` runs shares.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    exit(cmd.status().ok().and_then(|s| s.code()).unwrap_or(1));
}
