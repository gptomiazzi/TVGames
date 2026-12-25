//! tvgames — PC-side orchestrator that publishes local games and emulators to
//! Sunshine, so they show up in Moonlight on the TV.

mod art;
mod cheevos;
mod config;
mod display;
mod hotkey;
mod launch;
mod model;
mod providers;
mod serve;
mod sunshine;
mod tv;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use config::{cache_dir, config_path, Config};
use model::Game;
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about = "Publica jogos/emuladores do PC no Sunshine ou Apollo para jogar na TV via Moonlight")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Cria ~/.config/tvgames/config.toml (não sobrescreve um existente).
    Init {
        /// Servidor a configurar (o outro pode ser acrescentado depois no config.toml).
        #[arg(long, value_enum, default_value = "sunshine")]
        server: config::Server,
        /// Endereço do web UI (padrão: https://localhost:47990).
        #[arg(long)]
        url: Option<String>,
        /// Usuário do web UI do Sunshine/Apollo (o criado no primeiro acesso a https://localhost:47990).
        #[arg(long)]
        sunshine_user: Option<String>,
        /// Senha do web UI do Sunshine/Apollo (ou variável TVGAMES_SUNSHINE_PASSWORD).
        #[arg(long, env = "TVGAMES_SUNSHINE_PASSWORD", hide_env_values = true)]
        sunshine_password: Option<String>,
    },
    /// Lista os jogos encontrados e os que foram ignorados (com o motivo).
    Scan {
        #[arg(long)]
        json: bool,
    },
    /// Descobre os jogos, gera capas e publica no Sunshine/Apollo.
    Sync {
        /// Mostra o que seria publicado sem alterar o servidor.
        #[arg(long)]
        dry_run: bool,
        /// Publica só neste servidor (padrão: todos os que estão no config.toml).
        #[arg(long, value_enum)]
        server: Option<config::Server>,
    },
    /// Lança um jogo e bloqueia até ele fechar (usado pelo Sunshine).
    Launch { id: String },
    /// Preparação/restauração da tela (prep-cmd do Sunshine).
    Session {
        #[command(subcommand)]
        action: SessionAction,
    },
    /// Comandos para a TV via ADB.
    Tv {
        #[command(subcommand)]
        action: TvAction,
    },
    /// Verifica Sunshine, TV, tela e providers.
    Doctor,
    /// RetroAchievements: login, configuração dos emuladores e progresso.
    Cheevos {
        #[command(subcommand)]
        action: CheevosAction,
    },
    /// API na rede local para o app da TV.
    Serve {
        #[arg(long, default_value = "0.0.0.0:47900")]
        bind: String,
    },
    /// (interno) Vigia o atalho de sair no controle durante a sessão.
    #[command(name = "hotkey-watch", hide = true)]
    HotkeyWatch,
}

#[derive(Subcommand)]
enum CheevosAction {
    /// Faz login (troca a senha por um token) e configura RetroArch, DuckStation e PCSX2.
    Login {
        #[arg(long)]
        user: String,
        /// Senha (ou variável TVGAMES_RA_PASSWORD; sem nenhuma, é lida da entrada padrão).
        #[arg(long, env = "TVGAMES_RA_PASSWORD", hide_env_values = true)]
        password: Option<String>,
        /// "Web API Key" do painel do RetroAchievements (progresso na TV).
        #[arg(long)]
        api_key: Option<String>,
    },
    /// Regrava o login na config dos emuladores (ex.: depois de resetar um deles).
    Apply,
    /// Hash, id e progresso de cada jogo.
    Status,
}

#[derive(Subcommand)]
enum SessionAction {
    Start,
    Stop,
}

#[derive(Subcommand)]
enum TvAction {
    /// Conexão ADB, Moonlight instalado e qualidade do Wi-Fi.
    Status,
    /// Acorda a TV.
    Wake,
    /// Acorda a TV e abre o Moonlight.
    Moonlight,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    if matches!(cli.cmd, Cmd::Launch { .. } | Cmd::Session { .. } | Cmd::HotkeyWatch) {
        log_to_file_when_headless();
    }
    let res = run(cli);
    if let Err(e) = &res {
        eprintln!("tvgames: error: {e:#}");
    }
    res
}

/// Sunshine discards the output of `cmd`/`prep-cmd`. When stderr is not a
/// terminal, append it (and the game's inherited output) to
/// `~/.cache/tvgames/tvgames.log`.
fn log_to_file_when_headless() {
    use std::io::IsTerminal;
    // On Windows the servers give their commands a hidden console: a terminal nobody sees.
    let from_server = ["APOLLO_APP_ID", "SUNSHINE_APP_ID"].iter().any(|v| std::env::var_os(v).is_some());
    if std::io::stderr().is_terminal() && !from_server {
        return;
    }
    let path = cache_dir().join("tvgames.log");
    let _ = std::fs::create_dir_all(cache_dir());
    let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) else { return };
    #[cfg(unix)]
    unsafe {
        use std::os::fd::AsRawFd;
        libc::dup2(file.as_raw_fd(), 1);
        libc::dup2(file.as_raw_fd(), 2);
    }
    // std looks the handles up on every write, and children inherit them.
    #[cfg(windows)]
    unsafe {
        use std::os::windows::io::IntoRawHandle;
        use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
        let h = file.into_raw_handle();
        SetStdHandle(STD_OUTPUT_HANDLE, h as _);
        SetStdHandle(STD_ERROR_HANDLE, h as _);
    }
    eprintln!("\n=== {} UTC tvgames {}", utc_now(), std::env::args().skip(1).collect::<Vec<_>>().join(" "));
}

/// `YYYY-MM-DD HH:MM:SS` in UTC, without a date crate or a `date` binary.
fn utc_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn run(cli: Cli) -> Result<()> {
    match cli.cmd {
        Cmd::Init { server, url, sunshine_user, sunshine_password } => init(server, url, sunshine_user, sunshine_password),
        Cmd::Scan { json } => scan(&Config::load()?, json),
        Cmd::Sync { dry_run, server } => sync(&Config::load()?, dry_run, server),
        Cmd::Launch { id } => {
            let cfg = Config::load()?;
            let game = find_game(&cfg, &id)?;
            launch::run(&game)
        }
        Cmd::Session { action: SessionAction::Start } => {
            let cfg = Config::load()?;
            if cfg.hotkey.enabled {
                // A missing hotkey must not block the game from starting.
                if let Err(e) = hotkey::spawn_watcher() {
                    eprintln!("tvgames: hotkey: {e:#}");
                }
            }
            display::start(&cfg.display)
        }
        Cmd::Session { action: SessionAction::Stop } => {
            hotkey::stop_watcher();
            // Windows: Sunshine ends `launch` outright; stop what it left running.
            launch::cleanup_leftover();
            // Achievements may have been unlocked: let the API refresh progress.
            cheevos::mark_dirty();
            display::stop()
        }
        Cmd::Cheevos { action } => cheevos_cmd(action),
        Cmd::HotkeyWatch => hotkey::watch(&Config::load()?),
        Cmd::Serve { bind } => serve::serve(&Config::load()?, &bind),
        Cmd::Tv { action } => tv_cmd(&Config::load()?, action),
        Cmd::Doctor => doctor(&Config::load()?),
    }
}

fn init(server: config::Server, url: Option<String>, user: Option<String>, password: Option<String>) -> Result<()> {
    let path = config_path();
    if path.exists() {
        bail!("{} já existe; edite-o diretamente", path.display());
    }
    let mut cfg = Config::with_default_emulators();
    let mut target = config::ServerCfg::default();
    if let Some(url) = url {
        target.url = url;
    }
    if let Some(user) = user {
        target.username = user;
    }
    target.password = password.unwrap_or_default();
    match server {
        config::Server::Sunshine => cfg.sunshine = target,
        config::Server::Apollo => cfg.apollo = Some(target),
    }
    cfg.save(&path)?;
    println!("config criada em {} (permissão 600)", path.display());
    if cfg.server(server).is_none() {
        println!("aviso: preencha password em {} antes de rodar `tvgames sync`", server.section());
    }
    Ok(())
}

fn library_cache() -> PathBuf {
    cache_dir().join("library.json")
}

fn scan(cfg: &Config, json: bool) -> Result<()> {
    let d = providers::discover_all(cfg);
    if json {
        println!("{}", serde_json::to_string_pretty(&d.games)?);
        return Ok(());
    }
    println!("{} jogo(s):", d.games.len());
    for g in &d.games {
        println!("  {:<40} {}", g.title, g.id);
    }
    if !d.skipped.is_empty() {
        println!("\nignorados ({}):", d.skipped.len());
        for s in &d.skipped {
            println!("  [{}] {} — {}", s.provider, s.title, s.reason);
        }
    }
    Ok(())
}

fn sync(cfg: &Config, dry_run: bool, only: Option<config::Server>) -> Result<()> {
    let mut d = providers::discover_all(cfg);
    // Moonlight/the TV app address apps by name: names must be unique.
    let mut seen = std::collections::HashMap::<String, usize>::new();
    for g in &mut d.games {
        let n = seen.entry(g.title.to_lowercase()).or_insert(0);
        *n += 1;
        if *n > 1 {
            g.title = format!("{} #{}", g.title, n);
        }
    }
    let mut exe = std::env::current_exe()?.canonicalize()?;
    if cfg!(windows) {
        // The one without a console (see src/bin/tvgamesw.rs).
        exe.set_file_name("tvgamesw.exe");
        if !exe.exists() {
            bail!("falta {}; instale com `cargo install --path .`", exe.display());
        }
    }
    if exe.components().any(|c| c.as_os_str() == "target") {
        eprintln!("aviso: publicando com um binário de build ({}); prefira `cargo install --path .`", exe.display());
    }
    let fetcher = art::ArtFetcher::new(&cfg.art)?;
    let apps: Vec<_> = d
        .games
        .iter()
        .map(|g| {
            let img = if dry_run { None } else { fetcher.ensure(g) };
            sunshine::app_for(g, &exe, img.as_deref())
        })
        .collect();
    if dry_run {
        println!("{}", serde_json::to_string_pretty(&apps)?);
        return Ok(());
    }
    let servers = cfg.servers(only)?;
    // `launch` resolves ids from this cache instead of rescanning every time.
    std::fs::create_dir_all(cache_dir())?;
    std::fs::write(library_cache(), serde_json::to_string_pretty(&d.games)?)?;

    // One server being off must not keep the games from the other.
    let mut failed = Vec::new();
    for server in servers {
        let name = server.name();
        match sunshine::Sunshine::new(cfg, server).and_then(|c| c.sync(&apps)) {
            Ok(r) if r.unchanged => println!("{name} já está atualizado ({} jogo(s))", apps.len()),
            Ok(r) => println!("{name}: {} removido(s), {} publicado(s)", r.removed, r.added),
            Err(e) => {
                eprintln!("{name}: não publicado: {e:#}");
                failed.push(name);
            }
        }
    }
    if !d.skipped.is_empty() {
        println!("{} item(ns) ignorado(s); veja `tvgames scan`", d.skipped.len());
    }
    if !failed.is_empty() {
        bail!("a publicação falhou em: {}", failed.join(", "));
    }
    Ok(())
}

fn find_game(cfg: &Config, id: &str) -> Result<Game> {
    if let Ok(text) = std::fs::read_to_string(library_cache()) {
        let games: Vec<Game> = serde_json::from_str(&text).context("reading library cache")?;
        if let Some(g) = games.into_iter().find(|g| g.id == id) {
            return Ok(g);
        }
    }
    providers::discover_all(cfg)
        .games
        .into_iter()
        .find(|g| g.id == id)
        .with_context(|| format!("jogo {id} não encontrado; rode `tvgames scan`"))
}

fn cheevos_cmd(action: CheevosAction) -> Result<()> {
    let path = config_path();
    let mut cfg = Config::load()?;
    match action {
        CheevosAction::Login { user, password, api_key } => {
            let password = match password {
                Some(p) => p,
                None => {
                    eprint!("Senha do RetroAchievements para {user}: ");
                    let mut line = String::new();
                    std::io::stdin().read_line(&mut line)?;
                    line.trim_end_matches(['\r', '\n']).to_string()
                }
            };
            let (user, token) = cheevos::Client::new()?.login(&user, &password)?;
            println!("login ok: {user}");
            cfg.retroachievements.username = user;
            cfg.retroachievements.token = token;
            if let Some(k) = api_key {
                cfg.retroachievements.web_api_key = k;
            }
            cfg.save(&path)?;
            for line in cheevos::apply_to_emulators(&cfg.retroachievements)? {
                println!("  {line}");
            }
        }
        CheevosAction::Apply => {
            for line in cheevos::apply_to_emulators(&cfg.retroachievements)? {
                println!("{line}");
            }
        }
        CheevosAction::Status => {
            let games: Vec<Game> = providers::discover_all(&cfg).games;
            let cache = cheevos::refresh(&cfg, &games, true);
            if let Some(p) = cache.profile() {
                println!("{}: {} pontos (softcore {})\n", p.user, p.points, p.softcore_points);
            }
            for g in games.iter().filter(|g| g.rom.is_some()) {
                match cache.game_id_for(g) {
                    Some((_, 0)) | None => println!("  {:<55} sem conquistas (hash não reconhecido)", g.title),
                    Some((_, id)) => match cache.progress_for(g) {
                        Some(p) => println!("  {:<55} #{id}: {}/{} conquistas", g.title, p.earned, p.total),
                        None => println!("  {:<55} #{id}", g.title),
                    },
                }
            }
        }
    }
    Ok(())
}

fn tv_cmd(cfg: &Config, action: TvAction) -> Result<()> {
    let tv = tv::Tv::new(&cfg.tv.adb_serial);
    tv.connect()?;
    match action {
        TvAction::Status => {
            println!("ADB: conectado em {}", cfg.tv.adb_serial);
            println!("Moonlight instalado: {}", tv.moonlight_installed()?);
            println!("Wi-Fi: {}", tv.wifi_summary()?);
        }
        TvAction::Wake => tv.wake()?,
        TvAction::Moonlight => {
            tv.wake()?;
            tv.open_moonlight()?;
        }
    }
    Ok(())
}

fn doctor(cfg: &Config) -> Result<()> {
    let ok = |b: bool| if b { "ok " } else { "FALHA" };
    println!("config: {}", config_path().display());

    match cfg.servers(None) {
        Ok(servers) => {
            for server in servers {
                let name = server.name();
                match sunshine::Sunshine::new(cfg, server).and_then(|s| s.apps()) {
                    Ok(apps) => println!(
                        "[{}] {name} API ({} apps, {} gerenciados pelo tvgames)",
                        ok(true),
                        apps.len(),
                        apps.iter().filter(|a| sunshine::is_managed(a)).count()
                    ),
                    Err(e) => println!("[{}] {name} API: {e:#}", ok(false)),
                }
            }
        }
        Err(e) => println!("[{}] {e:#}", ok(false)),
    }

    match display::current_outputs() {
        Ok(outs) => {
            let found = outs.iter().any(|o| o.name == cfg.display.output);
            println!("[{}] tela de stream {} ({:?})", ok(found), cfg.display.output, outs.iter().map(|o| &o.name).collect::<Vec<_>>());
            if cfg!(windows) {
                for o in &outs {
                    let primary = if o.priority == 1 { ", principal" } else { "" };
                    println!("      {} {}{primary}", o.name, o.mode_id);
                }
                println!("      no Windows a troca de tela é feita pelo Sunshine/Apollo (opção Display device)");
            }
        }
        Err(e) => println!("[{}] telas: {e:#}", ok(false)),
    }

    let tv = tv::Tv::new(&cfg.tv.adb_serial);
    match tv.connect().and_then(|_| tv.moonlight_installed()) {
        Ok(m) => {
            println!("[{}] TV via ADB, Moonlight instalado: {m}", ok(m));
            if let Ok(w) = tv.wifi_summary() {
                println!("      Wi-Fi da TV: {w}");
            }
        }
        Err(e) => println!("[{}] TV via ADB: {e:#}", ok(false)),
    }

    let d = providers::discover_all(cfg);
    println!("[{}] {} jogo(s) publicáveis, {} ignorado(s)", ok(!d.games.is_empty()), d.games.len(), d.skipped.len());
    Ok(())
}
