//! `~/.config/tvgames/config.toml`.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    /// Streaming hosts. Each one with a password is used; both may be.
    pub sunshine: ServerCfg,
    pub apollo: Option<ServerCfg>,
    pub display: DisplayCfg,
    pub tv: TvCfg,
    pub library: LibraryCfg,
    pub art: ArtCfg,
    pub steam: SteamCfg,
    pub heroic: HeroicCfg,
    pub hydra: HydraCfg,
    pub hotkey: HotkeyCfg,
    pub retroachievements: RetroAchievementsCfg,
    /// One entry per emulator; the key becomes part of the game id.
    pub emulators: BTreeMap<String, EmulatorCfg>,
    /// Games outside any launcher, one entry per game (`[games.<key>]`).
    pub games: BTreeMap<String, ManualGameCfg>,
}

/// A game started straight from its executable.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ManualGameCfg {
    pub enabled: bool,
    pub title: String,
    pub exe: PathBuf,
    pub args: Vec<String>,
    /// Cover image: path or URL (e.g. the game's Steam `library_600x900` URL).
    pub art: Option<String>,
    /// Folder whose processes count as the game (default: the exe's folder).
    /// Set it to the install root when a launcher exe starts another one.
    pub wait_dir: Option<PathBuf>,
}

impl Default for ManualGameCfg {
    fn default() -> Self {
        Self { enabled: true, title: String::new(), exe: PathBuf::new(), args: Vec::new(), art: None, wait_dir: None }
    }
}

/// Streaming host. Apollo is a Sunshine fork with its own login and app API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Server {
    Sunshine,
    Apollo,
}

impl Server {
    pub fn name(self) -> &'static str {
        match self {
            Server::Sunshine => "Sunshine",
            Server::Apollo => "Apollo",
        }
    }

    /// Its section in config.toml.
    pub fn section(self) -> &'static str {
        match self {
            Server::Sunshine => "[sunshine]",
            Server::Apollo => "[apollo]",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerCfg {
    /// Web UI address: the server's `port` + 1.
    pub url: String,
    pub username: String,
    pub password: String,
}

impl Default for ServerCfg {
    fn default() -> Self {
        Self {
            url: "https://localhost:47990".into(),
            username: "filipe".into(),
            password: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplayCfg {
    /// Output that Sunshine captures (`output_name` in sunshine.conf).
    pub output: String,
    /// kscreen-doctor mode applied to `output` during a session.
    pub mode: String,
    /// Make `output` the primary display during a session (XWayland/Wine use it).
    pub make_primary: bool,
    /// During a session, move every newly opened window to `output` (KWin script).
    pub move_new_windows: bool,
}

impl Default for DisplayCfg {
    fn default() -> Self {
        Self {
            // Windows: GDI device name, as `tvgames doctor` lists them.
            output: if cfg!(windows) { r"\\.\DISPLAY1".into() } else { "HDMI-A-1".into() },
            mode: "1920x1080@60".into(),
            make_primary: true,
            move_new_windows: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TvCfg {
    /// `adb -s` serial of the TV.
    pub adb_serial: String,
    /// Streaming host the TV app plays from (default: Sunshine when set up, else Apollo).
    pub server: Option<Server>,
}

impl Default for TvCfg {
    fn default() -> Self {
        Self { adb_serial: "192.168.50.149:5555".into(), server: None }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RetroAchievementsCfg {
    pub username: String,
    /// Login token from `tvgames cheevos login` (the password is never stored).
    pub token: String,
    /// "Web API Key" from the RetroAchievements control panel (progress on the TV).
    pub web_api_key: String,
    /// Hardcore: more points, but no save states/cheats/slow motion.
    pub hardcore: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyCfg {
    /// Close the running app when `buttons` are held together on the TV controller.
    pub enabled: bool,
    /// Button names: a b x y l1 r1 l2 r2 l3 r3 select start guide. DualSense's
    /// Create is `select`, Options is `start` and PS is `guide`.
    pub buttons: Vec<String>,
    pub hold_ms: u64,
    /// Only gamepads whose name contains this (Sunshine's virtual pads).
    pub device_match: String,
}

impl Default for HotkeyCfg {
    fn default() -> Self {
        Self {
            enabled: true,
            buttons: ["select", "start", "l1", "r1"].map(String::from).to_vec(),
            hold_ms: 500,
            device_match: "Sunshine".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LibraryCfg {
    /// Game ids to hide (e.g. `"heroic:s46gDwWneUMqx3Cxie1Fb1"`).
    pub exclude: Vec<String>,
    /// Display-name overrides: id -> title.
    pub rename: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ArtCfg {
    /// Optional SteamGridDB API key, used for titles without art.
    pub steamgriddb_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SteamCfg {
    pub enabled: bool,
    pub root: PathBuf,
    /// Publish a "Steam Big Picture" app.
    pub big_picture: bool,
}

impl Default for SteamCfg {
    fn default() -> Self {
        Self { enabled: true, root: default_steam_root(), big_picture: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HeroicCfg {
    pub enabled: bool,
    pub config_dir: PathBuf,
    /// Heroic binary (handles `heroic://` URIs).
    pub binary: String,
}

impl Default for HeroicCfg {
    fn default() -> Self {
        Self {
            enabled: true,
            config_dir: appdata().join("heroic"),
            binary: if cfg!(windows) {
                local_appdata().join(r"Programs\heroic\Heroic.exe").display().to_string()
            } else {
                "/opt/Heroic/heroic".into()
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HydraCfg {
    pub enabled: bool,
    pub db_dir: PathBuf,
}

impl Default for HydraCfg {
    fn default() -> Self {
        Self { enabled: true, db_dir: appdata().join("hydralauncher").join("hydra-db") }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EmulatorCfg {
    pub enabled: bool,
    /// Human name, e.g. "PlayStation 2". Used as prefix for ROM titles.
    pub name: String,
    /// Base command, e.g. `["flatpak", "run", "net.pcsx2.PCSX2"]`.
    pub command: Vec<String>,
    /// Args for the "frontend" app (emulator UI navigable with a controller).
    /// Empty = no frontend app.
    pub frontend_args: Vec<String>,
    /// Args to boot a ROM; `{rom}` is replaced with the file path.
    pub rom_args: Vec<String>,
    pub rom_dirs: Vec<PathBuf>,
    /// Lowercase file extensions without dot.
    pub extensions: Vec<String>,
    /// Optional cover image for the frontend app (path or URL).
    pub art: Option<String>,
    /// Folder with ROM covers named after the ROM file (`<stem>.png|jpg|webp`).
    pub covers_dir: Option<PathBuf>,
    /// `"ps1"` / `"ps2"`: discs identified as another console are ignored
    /// (lets PCSX2 and DuckStation share one mixed ROM folder).
    pub platform: Option<String>,
    /// libretro-thumbnails system name (e.g. "Nintendo - Super Nintendo
    /// Entertainment System"): box art is fetched by ROM file name.
    pub thumbnails: Option<String>,
}

impl Default for EmulatorCfg {
    fn default() -> Self {
        Self {
            enabled: true,
            name: String::new(),
            command: Vec::new(),
            frontend_args: Vec::new(),
            rom_args: vec!["{rom}".into()],
            rom_dirs: Vec::new(),
            extensions: Vec::new(),
            art: None,
            covers_dir: None,
            platform: None,
            thumbnails: None,
        }
    }
}

pub fn home() -> PathBuf {
    dirs::home_dir().expect("HOME not set")
}

/// `%APPDATA%` (Roaming) on Windows, `~/.config` on Linux.
pub fn appdata() -> PathBuf {
    dirs::config_dir().expect("no config dir")
}

/// `%LOCALAPPDATA%` on Windows.
pub fn local_appdata() -> PathBuf {
    dirs::data_local_dir().expect("no local data dir")
}

/// Steam's install folder: `~/.local/share/Steam`, or on Windows the
/// `SteamPath` the client records in the registry.
fn default_steam_root() -> PathBuf {
    if !cfg!(windows) {
        return home().join(".local/share/Steam");
    }
    reg_query(r"HKCU\Software\Valve\Steam", "SteamPath")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)\Steam"))
}

/// A registry value read with `reg query` (Windows only; `None` elsewhere).
pub fn reg_query(key: &str, value: &str) -> Option<String> {
    let out = std::process::Command::new("reg").args(["query", key, "/v", value]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    parse_reg_query(&String::from_utf8_lossy(&out.stdout), value)
}

/// Data of the `    <value>    <type>    <data>` line of `reg query` output.
/// DWORDs come back as `0x...` and are returned in decimal.
pub fn parse_reg_query(text: &str, value: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let mut parts = l.trim().splitn(3, "    ");
        let (name, ty, data) = (parts.next()?, parts.next()?, parts.next()?.trim());
        if !name.eq_ignore_ascii_case(value) {
            return None;
        }
        Some(match (ty.trim(), data.strip_prefix("0x")) {
            ("REG_DWORD", Some(hex)) => u32::from_str_radix(hex, 16).ok()?.to_string(),
            _ => data.to_string(),
        })
    })
}

/// Where the default emulators live on this OS.
struct EmulatorPaths {
    pcsx2: Vec<String>,
    duckstation: Vec<String>,
    retroarch: Vec<String>,
    cores: PathBuf,
    core_ext: &'static str,
    roms: PathBuf,
}

/// Folder of the official RetroArch Windows installer.
pub const RETROARCH_WIN_DIR: &str = r"C:\RetroArch-Win64";

impl EmulatorPaths {
    fn for_this_os() -> Self {
        if cfg!(windows) {
            let ra = PathBuf::from(RETROARCH_WIN_DIR);
            Self {
                pcsx2: vec![r"C:\Program Files\PCSX2\pcsx2-qt.exe".into()],
                duckstation: vec![local_appdata()
                    .join(r"Programs\DuckStation\duckstation-qt-x64-ReleaseLTCG.exe")
                    .display()
                    .to_string()],
                retroarch: vec![ra.join("retroarch.exe").display().to_string()],
                cores: ra.join("cores"),
                core_ext: "dll",
                roms: home().join(r"Games\Roms"),
            }
        } else {
            let flatpak = |app: &str| vec!["flatpak".to_string(), "run".into(), app.into()];
            Self {
                pcsx2: flatpak("net.pcsx2.PCSX2"),
                duckstation: vec![home().join("Applications/duckstation.AppImage").display().to_string()],
                retroarch: flatpak("org.libretro.RetroArch"),
                cores: home().join(".var/app/org.libretro.RetroArch/config/retroarch/cores"),
                core_ext: "so",
                roms: PathBuf::from("/games/Roms"),
            }
        }
    }
}

pub fn config_path() -> PathBuf {
    dirs::config_dir().expect("no config dir").join("tvgames").join("config.toml")
}

pub fn cache_dir() -> PathBuf {
    dirs::cache_dir().expect("no cache dir").join("tvgames")
}

impl Config {
    /// The section of `server`, if it is set up (has a password).
    pub fn server(&self, server: Server) -> Option<&ServerCfg> {
        let cfg = match server {
            Server::Sunshine => Some(&self.sunshine),
            Server::Apollo => self.apollo.as_ref(),
        };
        cfg.filter(|c| !c.password.is_empty())
    }

    /// Every streaming host set up, or just `only`. Never empty.
    pub fn servers(&self, only: Option<Server>) -> Result<Vec<Server>> {
        if let Some(server) = only {
            if self.server(server).is_none() {
                bail!("preencha a seção {} (com password) no config.toml", server.section());
            }
            return Ok(vec![server]);
        }
        let all: Vec<_> =
            [Server::Sunshine, Server::Apollo].into_iter().filter(|s| self.server(*s).is_some()).collect();
        if all.is_empty() {
            bail!("nenhum servidor no config.toml: preencha password em [sunshine] ou [apollo]");
        }
        Ok(all)
    }

    pub fn load() -> Result<Self> {
        Self::load_from(&config_path())
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::with_default_emulators());
        }
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }

    /// Defaults plus the usual emulator install of this OS (flatpak/AppImage on
    /// Linux, the official installers' folders on Windows). Missing emulators
    /// are only skipped by `scan`; fix `command` in config.toml if needed.
    pub fn with_default_emulators() -> Self {
        let mut cfg = Self::default();
        let paths = EmulatorPaths::for_this_os();
        cfg.emulators.insert(
            "pcsx2".into(),
            EmulatorCfg {
                name: "PlayStation 2".into(),
                command: paths.pcsx2.clone(),
                frontend_args: vec!["-bigpicture".into(), "-fullscreen".into()],
                rom_args: vec!["-fullscreen".into(), "-nogui".into(), "--".into(), "{rom}".into()],
                extensions: ["iso", "chd", "cso", "zso", "gz", "cue", "bin", "elf"].map(String::from).to_vec(),
                platform: Some("ps2".into()),
                thumbnails: Some("Sony - PlayStation 2".into()),
                ..Default::default()
            },
        );
        cfg.emulators.insert(
            "duckstation".into(),
            EmulatorCfg {
                name: "PlayStation".into(),
                command: paths.duckstation.clone(),
                frontend_args: vec!["-bigpicture".into(), "-fullscreen".into()],
                rom_args: vec!["-fullscreen".into(), "-nogui".into(), "--".into(), "{rom}".into()],
                extensions: ["cue", "chd", "pbp", "m3u", "iso", "bin", "ecm", "mds"].map(String::from).to_vec(),
                platform: Some("ps1".into()),
                thumbnails: Some("Sony - PlayStation".into()),
                ..Default::default()
            },
        );
        let retroarch = || paths.retroarch.clone();
        let core_args = |core: &str| {
            let lib = paths.cores.join(format!("{core}_libretro.{}", paths.core_ext));
            vec!["-f".to_string(), "-L".into(), lib.display().to_string(), "{rom}".into()]
        };
        cfg.emulators.insert(
            "retroarch".into(),
            EmulatorCfg { name: "RetroArch".into(), command: retroarch(), frontend_args: vec!["-f".into()], ..Default::default() },
        );
        cfg.emulators.insert(
            "snes".into(),
            EmulatorCfg {
                name: "Super Nintendo".into(),
                command: retroarch(),
                rom_args: core_args("snes9x"),
                rom_dirs: vec![paths.roms.join("snes")],
                extensions: ["sfc", "smc", "fig", "swc", "bs", "zip", "7z"].map(String::from).to_vec(),
                thumbnails: Some("Nintendo - Super Nintendo Entertainment System".into()),
                platform: Some("snes".into()),
                ..Default::default()
            },
        );
        cfg.emulators.insert(
            "n64".into(),
            EmulatorCfg {
                name: "Nintendo 64".into(),
                command: retroarch(),
                rom_args: core_args("mupen64plus_next"),
                rom_dirs: vec![paths.roms.join("n64")],
                extensions: ["z64", "n64", "v64", "zip", "7z"].map(String::from).to_vec(),
                thumbnails: Some("Nintendo - Nintendo 64".into()),
                platform: Some("n64".into()),
                ..Default::default()
            },
        );
        cfg
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self)?;
        std::fs::write(path, text)?;
        // Contains the Sunshine password. On Windows the profile folder
        // (%APPDATA%) is already readable only by the user.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_are_the_sections_with_a_password() {
        let read = |t: &str| toml::from_str::<Config>(t).unwrap();
        let (sun, apo) = ("[sunshine]\npassword = 'a'\n", "[apollo]\nurl = 'https://localhost:48981'\npassword = 'b'\n");
        assert_eq!(read(sun).servers(None).unwrap(), [Server::Sunshine]);
        assert_eq!(read(apo).servers(None).unwrap(), [Server::Apollo]);
        let both = read(&format!("{sun}{apo}"));
        assert_eq!(both.servers(None).unwrap(), [Server::Sunshine, Server::Apollo]);
        assert_eq!(both.servers(Some(Server::Apollo)).unwrap(), [Server::Apollo]);
        assert_eq!(both.server(Server::Apollo).unwrap().url, "https://localhost:48981");
        assert!(read(sun).servers(Some(Server::Apollo)).is_err());
        assert!(read("").servers(None).is_err());
        // Saving a config without Apollo does not add an empty section.
        assert!(!toml::to_string_pretty(&read(sun)).unwrap().contains("apollo"));
        assert_eq!(read("[tv]\nserver = 'apollo'").tv.server, Some(Server::Apollo));
    }

    #[test]
    fn parses_reg_query_output() {
        let out = "\r\nHKEY_CURRENT_USER\\Software\\Valve\\Steam\r\n    SteamPath    REG_SZ    c:/program files (x86)/steam\r\n    RunningAppID    REG_DWORD    0x23a\r\n\r\n";
        assert_eq!(parse_reg_query(out, "SteamPath").as_deref(), Some("c:/program files (x86)/steam"));
        assert_eq!(parse_reg_query(out, "RunningAppID").as_deref(), Some("570"));
        assert_eq!(parse_reg_query(out, "Other"), None);
    }
}
