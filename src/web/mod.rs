//! `blush web`: a browser companion for blush sessions.
//!
//! ```text
//!   browser ──ws /ws──▶ hub (blush web serve) ◀──ws /host── blush TUI (shares its session)
//!                         │
//!                         └─ spawns ─▶ blush web host (a headless session opened from the web)
//! ```
//!
//! The hub is a small axum server. Every running TUI (and every session the
//! web opens) is a *host*: it streams its transcript to the hub as diffs and
//! takes commands (prompts, stop, permission answers) back. The hub caches
//! each host's state and relays it to the browsers attached to it.

pub mod assets;
pub mod files;
pub mod host;
pub mod hub;
pub mod power;
pub mod sync;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;

use crate::config::{Config, config_path, home_dir};

/// What `blush web serve` writes once it's listening.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServerInfo {
    pub pid: u32,
    pub port: u16,
    pub bind: String,
    /// Unix seconds.
    pub started: i64,
    pub version: String,
}

pub fn web_dir() -> PathBuf {
    home_dir().join("web")
}

fn info_path() -> PathBuf {
    web_dir().join("server.json")
}

fn token_path() -> PathBuf {
    web_dir().join("token")
}

pub fn log_path() -> PathBuf {
    home_dir().join("logs").join("web.log")
}

/// The password browsers need: `web.password` in config.toml.
///
/// When none is set, the token older versions generated is adopted (so links
/// saved on a phone keep working), or a new one is made, and it's written to
/// the config so it can be read and changed there.
pub fn password() -> Result<String> {
    if let Some(p) = configured_password() {
        return Ok(p);
    }
    let path = token_path();
    let p = match std::fs::read_to_string(&path) {
        Ok(t) if !t.trim().is_empty() => t.trim().to_string(),
        _ => {
            // Also kept in a file of its own, so it stays put even if config.toml
            // can't be written (or doesn't parse) right now.
            let p = generate_password()?;
            std::fs::create_dir_all(web_dir())?;
            std::fs::write(&path, &p).with_context(|| format!("writing {}", path.display()))?;
            restrict_permissions(&path);
            p
        }
    };
    let keep = p.clone();
    Config::persist(|c| c.web.password = keep);
    Ok(p)
}

fn configured_password() -> Option<String> {
    let text = std::fs::read_to_string(config_path()).ok()?;
    let c: Config = toml::from_str(&text).ok()?;
    let p = c.web.password.trim();
    (!p.is_empty()).then(|| p.to_string())
}

/// Set the web password. A running server picks it up straight away, and
/// browsers signed in with the old one have to sign in again.
pub fn set_password(p: &str) -> Result<String> {
    let p = p.trim();
    if p.chars().count() < 4 {
        bail!("the web password needs at least 4 characters");
    }
    if let Ok(text) = std::fs::read_to_string(config_path()) {
        toml::from_str::<Config>(&text).map_err(|e| anyhow!("{} doesn't parse, fix it first: {}", config_path().display(), e.message()))?;
    }
    let keep = p.to_string();
    Config::persist(|c| c.web.password = keep);
    Ok(p.to_string())
}

/// A random password that's easy to read off a screen and type on a phone.
pub fn generate_password() -> Result<String> {
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut out = String::new();
    while out.len() < 16 {
        let mut buf = [0u8; 32];
        getrandom::fill(&mut buf).map_err(|e| anyhow!("no randomness for the web password: {e}"))?;
        // Rejection sampling keeps every character equally likely.
        let limit = (256 / ALPHABET.len() * ALPHABET.len()) as u8;
        out.extend(buf.iter().filter(|&&b| b < limit).map(|&b| ALPHABET[b as usize % ALPHABET.len()] as char));
    }
    out.truncate(16);
    Ok(out)
}

/// The password as it travels in links, cookies and headers: base64url, so
/// it isn't readable at a glance and any characters survive the trip.
/// (Encoding, not encryption.)
pub fn key(password: &str) -> String {
    B64.encode(password.as_bytes())
}

#[cfg(unix)]
fn restrict_permissions(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}
#[cfg(not(unix))]
fn restrict_permissions(_: &std::path::Path) {}

pub fn read_info() -> Option<ServerInfo> {
    serde_json::from_str(&std::fs::read_to_string(info_path()).ok()?).ok()
}

pub fn write_info(info: &ServerInfo) -> Result<()> {
    std::fs::create_dir_all(web_dir())?;
    std::fs::write(info_path(), serde_json::to_string_pretty(info)?)?;
    Ok(())
}

/// Remove server.json, but only if it still describes this process.
pub fn clear_info(pid: u32) {
    if read_info().is_some_and(|i| i.pid == pid) {
        let _ = std::fs::remove_file(info_path());
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_millis(1500)))
        .http_status_as_error(false)
        .build()
        .into()
}

/// The running server, if server.json points at one that answers.
pub fn running() -> Option<ServerInfo> {
    let info = read_info()?;
    let url = format!("http://127.0.0.1:{}/api/health", info.port);
    let mut res = agent().get(&url).call().ok()?;
    let v: serde_json::Value = serde_json::from_str(&res.body_mut().read_to_string().ok()?).ok()?;
    (v.get("pid").and_then(|p| p.as_u64()) == Some(info.pid as u64)).then_some(info)
}

/// Addresses other devices can use, best first, then localhost: this
/// machine's tailnet name, then its Tailscale IP, then LAN addresses.
pub fn urls(info: &ServerInfo, password: &str) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    let local_only = info.bind == "127.0.0.1" || info.bind == "localhost" || info.bind == "::1";
    if !local_only {
        if info.bind != "0.0.0.0" && info.bind != "::" {
            hosts.push(info.bind.clone());
        } else {
            hosts.extend(tailnet_name());
            let mut ips: Vec<(u8, String)> = if_addrs::get_if_addrs()
                .unwrap_or_default()
                .into_iter()
                .filter(|i| !i.is_loopback())
                .filter_map(|i| match i.ip() {
                    std::net::IpAddr::V4(v4) if !v4.is_link_local() => {
                        // Tailscale's CGNAT range first, then private LAN ranges, then the rest.
                        let o = v4.octets();
                        let rank = if o[0] == 100 && (64..128).contains(&o[1]) {
                            0
                        } else if v4.is_private() {
                            1
                        } else {
                            2
                        };
                        Some((rank, v4.to_string()))
                    }
                    _ => None,
                })
                .collect();
            ips.sort();
            ips.dedup();
            hosts.extend(ips.into_iter().map(|(_, ip)| ip));
        }
    }
    hosts.push("localhost".into());
    let k = key(password);
    hosts.into_iter().map(|h| format!("http://{h}:{}/?k={k}", info.port)).collect()
}

/// This machine's MagicDNS name (`box.tail1234.ts.net`), when Tailscale is
/// installed, running, and has MagicDNS on.
fn tailnet_name() -> Option<String> {
    let exe = which::which("tailscale").ok().or_else(|| {
        [
            r"C:\Program Files\Tailscale\tailscale.exe",
            "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
        ]
        .into_iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
    })?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["status", "--json", "--peers=false"]).stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    // Don't let a wedged daemon hold up `blush web`.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(cmd.output());
    });
    let out = rx.recv_timeout(Duration::from_secs(3)).ok()?.ok()?;
    if !out.status.success() {
        return None;
    }
    parse_tailnet_name(&String::from_utf8_lossy(&out.stdout))
}

fn parse_tailnet_name(status_json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(status_json).ok()?;
    if v.get("BackendState").and_then(|s| s.as_str()) != Some("Running") {
        return None;
    }
    if v.pointer("/CurrentTailnet/MagicDNSEnabled").and_then(|b| b.as_bool()) == Some(false) {
        return None;
    }
    let name = v.pointer("/Self/DNSName")?.as_str()?.trim_end_matches('.');
    (!name.is_empty()).then(|| name.to_string())
}

/// A QR code for `text`, drawn with half blocks (two rows per line).
pub fn qr(text: &str) -> Option<String> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let w = code.width();
    let dark = |x: isize, y: isize| -> bool {
        x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < w && code[(x as usize, y as usize)] == qrcode::Color::Dark
    };
    // A quiet zone of 1 module; dark modules print as spaces so the code
    // reads on a dark terminal (light background = "on").
    let mut out = String::new();
    let (lo, hi) = (-1isize, w as isize + 1);
    let mut y = lo;
    while y < hi {
        for x in lo..hi {
            let top = !dark(x, y);
            let bottom = !dark(x, y + 1) && y + 1 < hi;
            out.push(match (top, bottom) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        out.push('\n');
        y += 2;
    }
    Some(out)
}

fn uptime(started: i64) -> String {
    let secs = (chrono::Utc::now().timestamp() - started).max(0);
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86_400 => format!("{}h {}m", s / 3600, (s % 3600) / 60),
        s => format!("{}d {}h", s / 86_400, (s % 86_400) / 3600),
    }
}

/// Live session count from the hub, for `blush web`.
fn session_count(info: &ServerInfo, password: &str) -> Option<u64> {
    let url = format!("http://127.0.0.1:{}/api/status", info.port);
    let mut res = agent().get(&url).header("x-blush-token", key(password)).call().ok()?;
    let v: serde_json::Value = serde_json::from_str(&res.body_mut().read_to_string().ok()?).ok()?;
    v.get("sessions").and_then(|s| s.as_u64())
}

/// Human-readable status, for `blush web` and `/web`.
pub fn status_text(with_qr: bool) -> String {
    match running() {
        Some(info) => describe(&info, "is running", with_qr),
        None => "The web server isn't running. Start it with `blush web up` (or /web up).".into(),
    }
}

fn describe(info: &ServerInfo, verb: &str, with_qr: bool) -> String {
    let password = password().unwrap_or_default();
    let urls = urls(info, &password);
    let mut s = format!("blush web {verb} on port {} (pid {}, up {})", info.port, info.pid, uptime(info.started));
    if let Some(n) = session_count(info, &password) {
        s.push_str(&format!(" · {n} live session{}", if n == 1 { "" } else { "s" }));
    }
    s.push_str("\n\nOpen on your phone or any browser:\n");
    for u in &urls {
        s.push_str(&format!("  {u}\n"));
    }
    s.push_str(&format!("\nPassword: {password}  (change it with `blush web password`)\n"));
    if with_qr && let Some(code) = urls.first().and_then(|u| qr(u)) {
        s.push('\n');
        s.push_str(&code);
    }
    s.push_str("\nStop it with `blush web down`.");
    s
}

/// Start the server in the background (or report the one already running).
/// `blush web serve` reads the port and bind address from the config.
pub fn up(with_qr: bool) -> Result<String> {
    if let Some(info) = running() {
        return Ok(describe(&info, "is already running", with_qr));
    }
    password()?;
    let exe = std::env::current_exe().context("locating the blush binary")?;
    let log = log_path();
    std::fs::create_dir_all(log.parent().unwrap())?;
    let out = std::fs::OpenOptions::new().create(true).append(true).open(&log)?;
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(["web", "serve"])
        .stdin(std::process::Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out);
    let mut child = spawn_detached(&mut cmd).context("starting the web server")?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(info) = running() {
            return Ok(describe(&info, "is up", with_qr));
        }
        if let Ok(Some(status)) = child.try_wait() {
            let tail = std::fs::read_to_string(&log).unwrap_or_default();
            let tail: Vec<&str> = tail.lines().rev().take(4).collect();
            let tail: Vec<&str> = tail.into_iter().rev().collect();
            bail!("the web server exited ({status}).\n{}", tail.join("\n"));
        }
        if Instant::now() > deadline {
            bail!("the web server didn't come up in time; see {}", log.display());
        }
        std::thread::sleep(Duration::from_millis(120));
    }
}

/// Stop the server. Ok(false) when it wasn't running.
pub fn down() -> Result<bool> {
    let Some(info) = running() else {
        // A stale file from a crash: tidy it up.
        if let Some(i) = read_info() {
            clear_info(i.pid);
        }
        return Ok(false);
    };
    let k = key(&password()?);
    let url = format!("http://127.0.0.1:{}/api/shutdown", info.port);
    let _ = agent().post(&url).header("x-blush-token", &k).send_empty();
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        if running().is_none() {
            clear_info(info.pid);
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    kill_pid(info.pid);
    clear_info(info.pid);
    Ok(true)
}

/// Spawn a process that outlives this one and its terminal.
pub fn spawn_detached(cmd: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        // Leave the terminal's job object when it allows it, so closing the
        // terminal doesn't take the server down with it.
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB);
        match cmd.spawn() {
            Ok(c) => Ok(c),
            Err(_) => {
                cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
                cmd.spawn()
            }
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe and touches no Rust state.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        cmd.spawn()
    }
}

fn kill_pid(pid: u32) {
    #[cfg(windows)]
    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }
}

/// `blush web [status|up|down]` from the command line.
pub fn cli(action: Option<&str>) -> i32 {
    match action.unwrap_or("status") {
        "status" => {
            println!("{}", status_text(true));
            0
        }
        "up" | "start" => match up(true) {
            Ok(s) => {
                println!("{s}");
                0
            }
            Err(e) => {
                eprintln!("error: {e:#}");
                1
            }
        },
        "down" | "stop" => match down() {
            Ok(true) => {
                println!("blush web stopped.");
                0
            }
            Ok(false) => {
                println!("The web server wasn't running.");
                0
            }
            Err(e) => {
                eprintln!("error: {e:#}");
                1
            }
        },
        other => {
            eprintln!("unknown action `{other}` (use: blush web, blush web up, blush web down, blush web password)");
            2
        }
    }
}

/// `blush web password [PASSWORD | --generate]`: show, set, or regenerate it.
pub fn password_cli(value: Option<&str>, generate: bool) -> i32 {
    let res = match (value, generate) {
        (Some(_), true) => Err(anyhow!("give a password or --generate, not both")),
        (Some(p), false) => set_password(p).map(|p| format!("Web password set to: {p}")),
        (None, true) => generate_password().and_then(|p| set_password(&p)).map(|p| format!("New web password: {p}")),
        (None, false) => password().map(|p| format!("Web password: {p}")),
    };
    match res {
        Ok(msg) => {
            println!("{msg}");
            if value.is_some() || generate {
                println!("Browsers signed in with the old one will need to sign in again. `blush web` shows the new link.");
            }
            0
        }
        Err(e) => {
            eprintln!("error: {e:#}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_round_trips_any_password() {
        for p in ["hunter22", "with spaces & ; = signs", "ñandú 🦤", "a/b+c?d"] {
            let k = key(p);
            assert!(k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'), "{k}");
            assert_ne!(k, p);
            assert_eq!(B64.decode(&k).unwrap(), p.as_bytes());
        }
    }

    #[test]
    fn generated_passwords_are_readable() {
        let a = generate_password().unwrap();
        let b = generate_password().unwrap();
        assert_eq!(a.len(), 16);
        assert_ne!(a, b);
        assert!(a.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
        assert!(!a.contains(['l', 'o', 'i', '0', '1']));
    }

    #[test]
    fn tailnet_name_from_status() {
        let up = r#"{"BackendState":"Running","Self":{"DNSName":"box.tail1234.ts.net.","HostName":"DESKTOP-X"},"CurrentTailnet":{"MagicDNSEnabled":true}}"#;
        assert_eq!(parse_tailnet_name(up).as_deref(), Some("box.tail1234.ts.net"));
        let stopped = up.replace("Running", "Stopped");
        assert_eq!(parse_tailnet_name(&stopped), None);
        let no_dns = up.replace("\"MagicDNSEnabled\":true", "\"MagicDNSEnabled\":false");
        assert_eq!(parse_tailnet_name(&no_dns), None);
        assert_eq!(parse_tailnet_name("not json"), None);
    }
}
