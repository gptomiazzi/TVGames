//! Sunshine / Apollo web API client and library sync.
//! Apps created by tvgames are recognised by their `cmd` (`.../tvgames launch <id>`);
//! every other app (Desktop, Steam Big Picture, ...) is left untouched.

use crate::config::{Config, Server};
use crate::model::Game;
use anyhow::{bail, Context, Result};
use reqwest::blocking::Response;
use reqwest::{Method, StatusCode};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

const MARKER: &str = "tvgames launch ";
/// Keys tvgames sets; only these are compared to decide if a resync is needed.
const KEYS: &[&str] = &["name", "cmd", "image-path", "prep-cmd", "exit-timeout", "auto-detach", "wait-all", "terminate-on-pause"];

pub struct Sunshine {
    http: reqwest::blocking::Client,
    server: Server,
    base: String,
    user: String,
    pass: String,
    /// Apollo's `auth` session cookie, once logged in.
    session: Mutex<Option<String>>,
}

#[derive(Debug, Default, PartialEq)]
pub struct SyncReport {
    pub removed: usize,
    pub added: usize,
    pub unchanged: bool,
}

/// How Moonlight knows this PC.
#[derive(Debug, Default, PartialEq, serde::Serialize)]
pub struct Host {
    pub name: String,
    pub uuid: String,
}

impl Sunshine {
    pub fn new(cfg: &Config, server: Server) -> Result<Self> {
        cfg.servers(Some(server))?;
        let cfg = cfg.server(server).context("servidor sem config")?;
        let url = reqwest::Url::parse(&cfg.url).with_context(|| format!("url em {}", server.section()))?;
        let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "::1"));
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(15))
            // Sunshine uses a self-signed cert; only trust it blindly on this machine.
            .danger_accept_invalid_certs(local)
            // A redirect means "not set up / not logged in": report it, don't follow it.
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            http,
            server,
            base: cfg.url.trim_end_matches('/').to_string(),
            user: cfg.username.clone(),
            pass: cfg.password.clone(),
            session: Mutex::new(None),
        })
    }

    fn send(&self, method: &Method, path: &str, body: Option<&Value>) -> Result<Response> {
        let mut req = self.http.request(method.clone(), format!("{}{path}", self.base)).header("Origin", &self.base);
        match self.server {
            Server::Sunshine => req = req.basic_auth(&self.user, Some(&self.pass)),
            Server::Apollo => {
                if let Some(auth) = self.session.lock().unwrap().as_ref() {
                    req = req.header("Cookie", format!("auth={auth}"));
                }
            }
        }
        if let Some(body) = body {
            req = req.json(body);
        }
        Ok(req.send()?)
    }

    /// Sends an API request, logging in to Apollo when it asks for it. Apollo keeps
    /// a single session: logging in here signs its web UI out, and vice versa.
    fn call(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Value> {
        let mut resp = self.send(&method, path, body)?;
        if self.server == Server::Apollo && resp.status() == StatusCode::UNAUTHORIZED {
            self.login()?;
            resp = self.send(&method, path, body)?;
        }
        check(resp, self.server)
    }

    fn login(&self) -> Result<()> {
        let resp = self
            .http
            .post(format!("{}/api/login", self.base))
            .header("Origin", &self.base)
            .json(&json!({ "username": self.user, "password": self.pass }))
            .send()?;
        if resp.status() == StatusCode::UNAUTHORIZED {
            bail!("o Apollo recusou o usuário ou a senha (seção [apollo] do config.toml)");
        }
        let auth = resp
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok()?.split(';').next()?.trim().strip_prefix("auth="))
            .next()
            .map(String::from)
            .with_context(|| format!("login no Apollo sem cookie de sessão ({})", resp.status()))?;
        *self.session.lock().unwrap() = Some(auth);
        Ok(())
    }

    pub fn apps(&self) -> Result<Vec<Value>> {
        Ok(self.apps_and_host()?.0)
    }

    /// The published apps (in file order) and the host's identity.
    pub fn apps_and_host(&self) -> Result<(Vec<Value>, Host)> {
        let v = self.call(Method::GET, "/api/apps", None)?;
        let host = match self.server {
            Server::Sunshine => sunshine_host(),
            Server::Apollo => Host {
                name: v["host_name"].as_str().unwrap_or_default().into(),
                uuid: v["host_uuid"].as_str().unwrap_or_default().into(),
            },
        };
        Ok((v["apps"].as_array().cloned().unwrap_or_default(), host))
    }

    pub fn add(&self, app: &Value) -> Result<()> {
        let mut body = app.clone();
        if self.server == Server::Sunshine {
            body["index"] = json!(-1);
        }
        self.call(Method::POST, "/api/apps", Some(&body))?;
        Ok(())
    }

    /// Sunshine deletes by position, Apollo by uuid.
    fn delete(&self, index: usize, app: &Value) -> Result<()> {
        match self.server {
            Server::Sunshine => self.call(Method::DELETE, &format!("/api/apps/{index}"), None)?,
            Server::Apollo => {
                let uuid = app["uuid"].as_str().context("app do Apollo sem uuid")?;
                self.call(Method::POST, "/api/apps/delete", Some(&json!({ "uuid": uuid })))?
            }
        };
        Ok(())
    }

    /// Closes the running app (ends the stream on the client too).
    pub fn close_app(&self) -> Result<()> {
        // Apollo refuses a POST without a JSON content type.
        let body = (self.server == Server::Apollo).then(|| json!({}));
        self.call(Method::POST, "/api/apps/close", body.as_ref())?;
        Ok(())
    }

    /// On Apollo a lost stream (network drop, Ctrl+Alt+Shift+Q) only pauses the app: the
    /// game stays open to be resumed. Sent explicitly to undo an app published with `true`.
    fn adapt(&self, app: &Value) -> Value {
        let mut app = app.clone();
        if self.server == Server::Apollo {
            app["terminate-on-pause"] = json!(false);
        }
        app
    }

    /// Makes the managed apps equal to `desired` (in order).
    pub fn sync(&self, desired: &[Value]) -> Result<SyncReport> {
        let apps = self.apps()?;
        let managed: Vec<(usize, &Value)> = apps.iter().enumerate().filter(|(_, a)| is_managed(a)).collect();
        let current: Vec<Value> = managed.iter().map(|(_, a)| project(a)).collect();
        let desired: Vec<Value> = desired.iter().map(|a| self.adapt(a)).collect();
        let wanted: Vec<Value> = desired.iter().map(project).collect();
        if current == wanted {
            return Ok(SyncReport { unchanged: true, ..Default::default() });
        }
        let mut report = SyncReport::default();
        for (idx, app) in managed.iter().rev() {
            self.delete(*idx, app)?;
            report.removed += 1;
        }
        for mut app in desired {
            // Apollo clients remember apps by uuid: a republished game keeps its own.
            if self.server == Server::Apollo
                && let Some((_, old)) = managed.iter().find(|(_, a)| game_id(a) == game_id(&app))
            {
                app["uuid"] = old["uuid"].clone();
            }
            self.add(&app)?;
            report.added += 1;
        }
        Ok(report)
    }
}

/// Install folder on Windows (the default one).
fn install_dir(server: Server) -> PathBuf {
    let base = std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into());
    Path::new(&base).join(server.name())
}

/// The host's assets folder (`SUNSHINE_ASSETS_DIR`): the package's share dir on
/// Linux, `assets` next to the exe on Windows.
pub fn assets_dir(server: Server) -> PathBuf {
    if cfg!(windows) { install_dir(server).join("assets") } else { "/usr/share/sunshine".into() }
}

/// Sunshine's API does not tell its name and uuid: read them from its files.
fn sunshine_host() -> Host {
    let dir = if cfg!(windows) {
        install_dir(Server::Sunshine).join("config")
    } else {
        dirs::config_dir().unwrap_or_default().join("sunshine")
    };
    let uuid = std::fs::read_to_string(dir.join("sunshine_state.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["root"]["uniqueid"].as_str().map(String::from))
        .unwrap_or_default();
    let name = std::fs::read_to_string(dir.join("sunshine.conf"))
        .ok()
        .and_then(|t| {
            t.lines()
                .filter_map(|l| l.split_once('='))
                .find(|(k, _)| k.trim() == "sunshine_name")
                .map(|(_, v)| v.trim().to_string())
        })
        .unwrap_or_default();
    Host { name, uuid }
}

/// The ids Sunshine assigns to `apps` (in file order), as Moonlight sees them.
/// Mirrors `calculate_app_id` in Sunshine's src/process.cpp (2026.914):
/// CRC-32 of name + SHA-256 hex of the app image, `abs()` as int32; on
/// collision the app's index is appended to the hashed input.
pub fn app_ids(apps: &[Value], assets_dir: &Path) -> Vec<String> {
    let mut used = std::collections::HashSet::new();
    apps.iter()
        .enumerate()
        .map(|(i, app)| {
            let mut input = app["name"].as_str().unwrap_or("").to_string();
            if let Some(img) = resolve_image(app["image-path"].as_str().unwrap_or(""), assets_dir) {
                input.push_str(&sha256_hex(&img).unwrap_or_else(|| img.display().to_string()));
            }
            let mut id = crc_id(&input);
            if used.contains(&id) {
                id = crc_id(&format!("{input}{i}"));
            }
            used.insert(id.clone());
            id
        })
        .collect()
}

fn crc_id(input: &str) -> String {
    (crc32fast::hash(input.as_bytes()) as i32).wrapping_abs().to_string()
}

/// `validate_app_image_path`: `None` means Sunshine's default box image,
/// which is not part of the id.
fn resolve_image(image: &str, assets_dir: &Path) -> Option<std::path::PathBuf> {
    if image.is_empty() || !image.to_ascii_lowercase().ends_with(".png") {
        return None;
    }
    let in_assets = assets_dir.join(image);
    if in_assets.exists() {
        return is_png(&in_assets).then_some(in_assets);
    }
    if image == "./assets/steam.png" {
        return Some(assets_dir.join("steam.png"));
    }
    let p = Path::new(image);
    (p.exists() && is_png(p)).then(|| p.to_path_buf())
}

fn is_png(p: &Path) -> bool {
    let mut sig = [0u8; 8];
    std::fs::File::open(p).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut sig)).is_ok()
        && sig == [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]
}

fn sha256_hex(p: &Path) -> Option<String> {
    use sha2::Digest;
    let bytes = std::fs::read(p).ok()?;
    Some(sha2::Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect())
}

fn check(resp: Response, server: Server) -> Result<Value> {
    let server = server.name();
    let status = resp.status();
    if status.is_redirection() {
        let to = resp.headers().get("location").and_then(|l| l.to_str().ok()).unwrap_or("").to_string();
        if to.contains("welcome") {
            bail!("o {server} ainda não tem usuário: abra o Web UI ({}) e crie usuário e senha", resp.url().origin().ascii_serialization());
        }
        bail!("{server} API redirecionou para {to:?} ({status})");
    }
    let body: Value = resp.json().unwrap_or(Value::Null);
    if !status.is_success() || body["status"] == json!(false) {
        bail!("{server} API error {status}: {body}");
    }
    Ok(body)
}

pub fn is_managed(app: &Value) -> bool {
    game_id(app).is_some()
}

/// The game a published app launches, if tvgames published it.
pub fn game_id(app: &Value) -> Option<String> {
    // Windows: `"C:\...\tvgamesw.exe" launch <id>` (`tvgames.exe` in older versions).
    let cmd = app["cmd"].as_str()?.replace(".exe\"", "").replace('"', "").replace("tvgamesw ", "tvgames ");
    Some(cmd.split_once(MARKER)?.1.trim().to_string())
}

/// The binary as a command word: quoted on Windows, where the path usually
/// has spaces (Sunshine splits `cmd` like a Windows command line).
fn exe_word(exe: &Path) -> String {
    let s = exe.display().to_string();
    // `canonicalize` gives a `\\?\C:\...` path on Windows; Sunshine wants the plain one.
    let s = s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(s);
    if cfg!(windows) { format!("\"{s}\"") } else { s }
}

fn project(app: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for k in KEYS {
        if let Some(v) = app.get(*k) {
            out.insert((*k).to_string(), v.clone());
        }
    }
    Value::Object(out)
}

/// Seconds the server waits for `launch` to close by itself. On Windows nothing tells
/// `launch` to stop, so the wait is lost time in which a server restart leaves the game
/// running: `session stop` closes the games that run outside the server's job, asking
/// their windows first. Emulators (`WaitSpec::Child`) run inside it and get the full wait.
fn exit_timeout(game: &Game, windows: bool) -> u32 {
    if windows && !matches!(game.wait, crate::model::WaitSpec::Child) { 1 } else { 15 }
}

/// Sunshine app entry for a game. `exe` is the installed `tvgames` binary.
pub fn app_for(game: &Game, exe: &Path, image: Option<&Path>) -> Value {
    let exe = exe_word(exe);
    let mut app = json!({
        "name": game.title,
        "cmd": format!("{exe} launch {}", game.id),
        "prep-cmd": [{ "do": format!("{exe} session start"), "undo": format!("{exe} session stop") }],
        "exit-timeout": exit_timeout(game, cfg!(windows)),
        "auto-detach": true,
        "wait-all": true,
    });
    if let Some(img) = image {
        app["image-path"] = json!(img.display().to_string());
    }
    app
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ServerCfg;
    use crate::model::WaitSpec;

    #[test]
    fn app_entry_is_managed_and_carries_session_hooks() {
        let g = Game {
            id: "steam:570".into(),
            title: "Dota 2".into(),
            provider: "steam".into(),
            category: "Steam".into(),
            launcher: false,
            rom: None,
            platform: None,
            launch: vec![],
            env: vec![],
            wait: WaitSpec::Child,
            art: None,
        };
        let app = app_for(&g, Path::new("/home/u/.cargo/bin/tvgames"), Some(Path::new("/c/a.png")));
        #[cfg(unix)]
        {
            assert_eq!(app["cmd"], "/home/u/.cargo/bin/tvgames launch steam:570");
            assert_eq!(app["prep-cmd"][0]["undo"], "/home/u/.cargo/bin/tvgames session stop");
        }
        assert_eq!(app["image-path"], "/c/a.png");
        assert_eq!(app["exit-timeout"], 15);
        let outside = Game { wait: WaitSpec::Process { pattern: "g".into(), start_timeout_secs: 1 }, ..g };
        assert_eq!((exit_timeout(&outside, true), exit_timeout(&outside, false)), (1, 15));
        assert!(is_managed(&app));
        assert!(!is_managed(&json!({"name": "Desktop"})));
    }

    #[test]
    fn windows_cmd_is_quoted_and_still_managed() {
        let app = json!({"cmd": r#""C:\Users\G\.cargo\bin\tvgames.exe" launch steam:570"#});
        assert!(is_managed(&app));
        let app = json!({"cmd": r#""C:\Users\G\.cargo\bin\tvgamesw.exe" launch steam:570"#});
        assert_eq!(game_id(&app).as_deref(), Some("steam:570"));
        #[cfg(windows)]
        assert_eq!(
            exe_word(Path::new(r"\\?\C:\Users\G\.cargo\bin\tvgames.exe")),
            r#""C:\Users\G\.cargo\bin\tvgames.exe""#
        );
    }

    #[test]
    fn app_ids_follow_sunshine_algorithm() {
        let tmp = tempfile::tempdir().unwrap();
        let png = tmp.path().join("c.png");
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        bytes.extend_from_slice(b"rest");
        std::fs::write(&png, &bytes).unwrap();
        let apps = vec![
            json!({"name": "Desktop"}),
            json!({"name": "Game", "image-path": png.display().to_string()}),
            json!({"name": "Desktop"}),
        ];
        let ids = app_ids(&apps, tmp.path());
        // no image: CRC-32 of the name only
        assert_eq!(ids[0], (crc32fast::hash(b"Desktop") as i32).wrapping_abs().to_string());
        // with image: name + sha256 hex of the file
        let sha = sha256_hex(&png).unwrap();
        assert_eq!(ids[1], (crc32fast::hash(format!("Game{sha}").as_bytes()) as i32).wrapping_abs().to_string());
        // collision: index appended
        assert_eq!(ids[2], (crc32fast::hash(b"Desktop2") as i32).wrapping_abs().to_string());
    }

    /// Minimal Apollo web API: cookie login, one session, apps keyed by uuid.
    fn fake_apollo() -> (Config, std::sync::Arc<Mutex<Vec<String>>>) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.server_addr().to_ip().unwrap());
        let log = std::sync::Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        std::thread::spawn(move || {
            let mut apps = vec![
                json!({"name": "Desktop", "uuid": "D"}),
                json!({"name": "Old", "cmd": "/b/tvgames launch game:a", "uuid": "A"}),
                json!({"name": "Gone", "cmd": "/b/tvgames launch game:z", "uuid": "Z"}),
            ];
            for mut req in server.incoming_requests() {
                let header = |n: &'static str| {
                    req.headers().iter().find(|h| h.field.equiv(n)).map(|h| h.value.to_string()).unwrap_or_default()
                };
                let (cookie, json_type) = (header("Cookie"), header("Content-Type") == "application/json");
                let line = format!("{} {}", req.method(), req.url());
                let mut text = String::new();
                req.as_reader().read_to_string(&mut text).unwrap();
                let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                seen.lock().unwrap().push(line.clone());
                let post = line.starts_with("POST");
                let mut out = tiny_http::Response::from_string(r#"{"status":true}"#);
                if post && !json_type {
                    out = tiny_http::Response::from_string("{}").with_status_code(400);
                } else if line == "POST /api/login" {
                    if body == json!({"username": "u", "password": "p"}) {
                        out.add_header("Set-Cookie: auth=S1; Secure; Path=/".parse::<tiny_http::Header>().unwrap());
                    } else {
                        out = tiny_http::Response::from_string("").with_status_code(401);
                    }
                } else if cookie != "auth=S1" {
                    out = tiny_http::Response::from_string(r#"{"status":false}"#).with_status_code(401);
                } else if line == "GET /api/apps" {
                    let all = json!({"apps": apps, "host_uuid": "H", "host_name": "Apollo"});
                    out = tiny_http::Response::from_string(all.to_string());
                } else if line == "POST /api/apps/delete" {
                    apps.retain(|a| a["uuid"] != body["uuid"]);
                } else if line == "POST /api/apps" {
                    let mut app = body;
                    if app["uuid"].is_null() {
                        app["uuid"] = json!("NEW");
                    }
                    apps.push(app);
                }
                req.respond(out).unwrap();
            }
        });
        let apollo = ServerCfg { url, username: "u".into(), password: "p".into() };
        let cfg = Config { apollo: Some(apollo), ..Default::default() };
        (cfg, log)
    }

    #[test]
    fn apollo_sync_logs_in_once_and_keeps_uuids() {
        let (cfg, log) = fake_apollo();
        let client = Sunshine::new(&cfg, Server::Apollo).unwrap();
        let desired = [
            json!({"name": "New name", "cmd": "/b/tvgames launch game:a"}),
            json!({"name": "B", "cmd": "/b/tvgames launch game:b"}),
        ];
        let report = client.sync(&desired).unwrap();
        assert_eq!(report, SyncReport { removed: 2, added: 2, unchanged: false });
        let (apps, host) = client.apps_and_host().unwrap();
        assert_eq!(host, Host { name: "Apollo".into(), uuid: "H".into() });
        let got: Vec<_> = apps.iter().map(|a| (a["name"].as_str().unwrap(), a["uuid"].as_str().unwrap())).collect();
        assert_eq!(got, [("Desktop", "D"), ("New name", "A"), ("B", "NEW")]);
        assert!(apps[1..].iter().all(|a| a["terminate-on-pause"] == json!(false)));
        assert!(client.sync(&desired).unwrap().unchanged);
        client.close_app().unwrap();
        assert_eq!(log.lock().unwrap().iter().filter(|l| l.ends_with("/api/login")).count(), 1);
    }

    #[test]
    fn apollo_logs_in_again_when_the_session_is_lost() {
        let (cfg, _) = fake_apollo();
        let client = Sunshine::new(&cfg, Server::Apollo).unwrap();
        *client.session.lock().unwrap() = Some("stale".into());
        assert_eq!(client.apps().unwrap().len(), 3);
    }

    #[test]
    fn apollo_wrong_password_is_reported() {
        let (mut cfg, _) = fake_apollo();
        cfg.apollo.as_mut().unwrap().password = "x".into();
        let err = Sunshine::new(&cfg, Server::Apollo).unwrap().apps().unwrap_err().to_string();
        assert!(err.contains("recusou"), "{err}");
    }

    #[test]
    fn projection_ignores_extra_server_fields() {
        let a = json!({"name": "X", "cmd": "t launch x", "uuid": "abc"});
        let b = json!({"cmd": "t launch x", "name": "X"});
        assert_eq!(project(&a), project(&b));
    }
}
