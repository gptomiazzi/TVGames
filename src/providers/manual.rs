//! Games outside any launcher, listed in `config.toml`:
//!
//! ```toml
//! [games.until-dawn]
//! title = "Until Dawn"
//! exe = 'S:\Until Dawn\Windows\Bates\Binaries\Win64\Bates-Win64-Shipping.exe'
//! art = "https://shared.steamstatic.com/store_item_assets/steam/apps/2172010/library_600x900_2x.jpg"
//! ```
//!
//! The game counts as running while any process runs from `wait_dir` (default:
//! the exe's folder), so games that restart themselves or hand off to another
//! exe in the same folder are tracked too.

use super::emulator::art_from_str;
use super::Provider;
use crate::config::{Config, ManualGameCfg};
use crate::model::{Discovery, Game, WaitSpec};
use anyhow::Result;
use std::path::Path;

pub struct Manual;

impl Provider for Manual {
    fn name(&self) -> &'static str {
        "manual"
    }

    fn discover(&self, cfg: &Config) -> Result<Discovery> {
        let mut out = Discovery::default();
        for (key, g) in &cfg.games {
            let title = if g.title.is_empty() { key.as_str() } else { g.title.as_str() };
            if !g.enabled {
                continue;
            }
            if !g.exe.is_file() {
                out.skip("manual", title, format!("executable missing: {}", g.exe.display()));
                continue;
            }
            out.games.push(game_for(key, title, g));
        }
        Ok(out)
    }
}

fn game_for(key: &str, title: &str, g: &ManualGameCfg) -> Game {
    let dir = g.wait_dir.as_deref().or_else(|| g.exe.parent()).unwrap_or(Path::new(""));
    let sep = std::path::MAIN_SEPARATOR;
    let pattern = format!("{}{sep}", dir.display().to_string().trim_end_matches(['/', '\\']));
    Game {
        id: format!("game:{key}"),
        title: title.to_string(),
        provider: "manual".into(),
        category: "PC".into(),
        launcher: false,
        rom: None,
        platform: None,
        launch: std::iter::once(g.exe.display().to_string()).chain(g.args.iter().cloned()).collect(),
        env: vec![],
        wait: WaitSpec::Process { pattern, start_timeout_secs: 120 },
        art: g.art.as_deref().map(art_from_str),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ArtSource;
    use std::path::PathBuf;

    #[test]
    fn lists_existing_exes_and_skips_missing_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("bin").join("Game.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"").unwrap();
        let mut cfg = Config::default();
        cfg.games.insert(
            "ud".into(),
            ManualGameCfg {
                enabled: true,
                title: "Until Dawn".into(),
                exe: exe.clone(),
                args: vec!["-dx12".into()],
                art: Some("https://example.com/c.jpg".into()),
                wait_dir: Some(tmp.path().to_path_buf()),
            },
        );
        cfg.games.insert(
            "gone".into(),
            ManualGameCfg { enabled: true, exe: PathBuf::from("/nope/x.exe"), ..Default::default() },
        );
        cfg.games.insert("off".into(), ManualGameCfg { enabled: false, exe: exe.clone(), ..Default::default() });

        let d = Manual.discover(&cfg).unwrap();
        assert_eq!(d.games.len(), 1);
        assert_eq!(d.skipped.len(), 1);
        let g = &d.games[0];
        assert_eq!(g.id, "game:ud");
        assert_eq!(g.launch, vec![exe.display().to_string(), "-dx12".into()]);
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(
            g.wait,
            WaitSpec::Process { pattern: format!("{}{sep}", tmp.path().display()), start_timeout_secs: 120 }
        );
        assert_eq!(g.art, Some(ArtSource::Url("https://example.com/c.jpg".into())));
    }
}
