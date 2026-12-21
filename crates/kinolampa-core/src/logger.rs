//! Unified logging + crash reporting. Author: kusanagitsurugi
//!
//! Files (under `<root>/logs/`): `kinolampa.log`, `kinolampa.prev.log`, `crash_pending.json`.

use std::collections::hash_map::DefaultHasher;
use std::fs::{self, File, OpenOptions};
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const MAX_LOG_SIZE: u64 = 5 * 1024 * 1024;
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum LogLevel {
    Info = 0,
    Debug = 1,
}

struct State {
    file: Option<File>,
    dir: PathBuf,
    size: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static LEVEL: AtomicU8 = AtomicU8::new(LogLevel::Info as u8);

pub fn set_level(level: LogLevel) {
    LEVEL.store(level as u8, Ordering::Relaxed);
}

pub fn level() -> LogLevel {
    if LEVEL.load(Ordering::Relaxed) >= 1 {
        LogLevel::Debug
    } else {
        LogLevel::Info
    }
}

pub fn logs_dir(root: &Path) -> PathBuf {
    root.join("logs")
}

fn open_append(path: &Path) -> Option<File> {
    OpenOptions::new().create(true).append(true).open(path).ok()
}

/// Initialise logging in `<root>/logs/kinolampa.log` (appending, rotated at 5 MB).
pub fn init(root: &Path) {
    let dir = logs_dir(root);
    let _ = fs::create_dir_all(&dir);
    let path = dir.join("kinolampa.log");
    let mut size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    if size >= MAX_LOG_SIZE {
        rotate(&dir);
        size = 0;
    }
    if let Some(file) = open_append(&path) {
        if let Ok(mut g) = STATE.lock() {
            *g = Some(State { file: Some(file), dir, size });
        }
        log(&format!("=== KinoLampa v{APP_VERSION} started ==="));
    }
}

fn rotate(dir: &Path) {
    let cur = dir.join("kinolampa.log");
    let prev = dir.join("kinolampa.prev.log");
    let _ = fs::remove_file(&prev);
    let _ = fs::rename(&cur, &prev);
}

fn timestamp() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("[{:02}:{:02}:{:02}]", (secs / 3600) % 24, (secs / 60) % 60, secs % 60)
}

/// Info-level log line.
pub fn log(msg: &str) {
    write_line("INFO", msg);
}

/// Debug-level log line (written only if level is Debug).
pub fn debug(msg: &str) {
    if level() >= LogLevel::Debug {
        write_line("DEBUG", msg);
    }
}

fn write_line(tag: &str, msg: &str) {
    let line = format!("{} {} {}\n", timestamp(), tag, mask_secrets(msg));
    if let Ok(mut g) = STATE.lock() {
        if let Some(st) = g.as_mut() {
            if st.size + line.len() as u64 > MAX_LOG_SIZE {
                st.file = None;
                rotate(&st.dir);
                st.file = open_append(&st.dir.join("kinolampa.log"));
                st.size = 0;
            }
            if let Some(f) = st.file.as_mut() {
                if f.write_all(line.as_bytes()).is_ok() {
                    let _ = f.flush();
                    st.size += line.len() as u64;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Masking
// ---------------------------------------------------------------------------

const KEYS: &[&str] = &[
    "api_key", "apikey", "api-key", "access_token", "refresh_token", "token", "password",
    "passwd", "pwd", "secret", "kp_key", "tmdb_key", "cub_token", "x-api-key",
];

fn is_val_char(c: char) -> bool {
    !(c.is_whitespace() || matches!(c, '&' | '"' | '\'' | ',' | ';' | '}' | ')' | '<' | '>'))
}

/// Masks API keys, tokens, bearer headers and passwords in a string.
pub fn mask_secrets(input: &str) -> String {
    let mut out = mask_bearer(input);
    for k in KEYS {
        out = mask_key(&out, k);
    }
    out
}

fn mask_bearer(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while let Some(p) = lower[i..].find("bearer ") {
        let start = i + p + 7;
        out.push_str(&s[i..start]);
        let end = s[start..].find(|c: char| !is_val_char(c)).map(|e| start + e).unwrap_or(s.len());
        if end > start {
            out.push_str("***");
        }
        i = end;
    }
    out.push_str(&s[i..]);
    out
}

/// Replace values after `key=`, `key:`, `"key":"..."` (case-insensitive, key at word boundary).
fn mask_key(s: &str, key: &str) -> String {
    // to_ascii_lowercase keeps byte offsets identical to `s`.
    let lower = s.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while let Some(p) = lower[i..].find(key) {
        let ks = i + p;
        let ke = ks + key.len();
        let boundary_ok = ks == 0 || {
            let b = bytes[ks - 1] as char;
            !(b.is_ascii_alphanumeric() || b == '_')
        };
        let mut j = ke;
        while j < s.len() && matches!(bytes[j], b'"' | b'\'' | b' ') {
            j += 1;
        }
        if boundary_ok && j < s.len() && matches!(bytes[j], b'=' | b':') {
            j += 1;
            while j < s.len() && matches!(bytes[j], b' ' | b'"' | b'\'') {
                j += 1;
            }
            let end = s[j..].find(|c: char| !is_val_char(c)).map(|e| j + e).unwrap_or(s.len());
            if end > j && !s[j..end].starts_with("***") {
                out.push_str(&s[i..j]);
                out.push_str("***");
                i = end;
                continue;
            }
        }
        out.push_str(&s[i..ke]);
        i = ke;
    }
    out.push_str(&s[i..]);
    out
}

// ---------------------------------------------------------------------------
// Log tail
// ---------------------------------------------------------------------------

/// Last `max_lines` lines of the current log (masked).
pub fn log_tail(root: &Path, max_lines: usize) -> String {
    let text = fs::read(logs_dir(root).join("kinolampa.log"))
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let from = lines.len().saturating_sub(max_lines);
    mask_secrets(&lines[from..].join("\n"))
}

// ---------------------------------------------------------------------------
// Hardware info
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HardwareInfo {
    pub os: String,
    pub os_version: String,
    pub arch: String,
    pub cpu: String,
    pub cpu_cores: usize,
    pub ram_mb: u64,
    /// Free-form extra (e.g. Android: model, SDK, ABI list passed from JNI).
    pub extra: String,
}

pub fn platform_name() -> &'static str {
    if cfg!(target_os = "android") {
        "android"
    } else if cfg!(windows) {
        "windows"
    } else {
        std::env::consts::OS
    }
}

#[cfg(windows)]
fn run_cmd(prog: &str, args: &[&str]) -> String {
    use std::os::windows::process::CommandExt;
    std::process::Command::new(prog)
        .args(args)
        .creation_flags(0x0800_0000)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// Collect hardware info. `extra` — additional data from the platform layer (JNI on Android).
pub fn collect_hardware_info(extra: &str) -> HardwareInfo {
    #[allow(unused_mut)]
    let mut hw = HardwareInfo {
        os: platform_name().to_string(),
        arch: std::env::consts::ARCH.to_string(),
        cpu_cores: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0),
        extra: extra.to_string(),
        ..Default::default()
    };
    #[cfg(windows)]
    {
        hw.os_version = run_cmd("cmd", &["/C", "ver"]);
        hw.cpu = std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_default();
        let ram = run_cmd(
            "powershell",
            &["-NoProfile", "-Command", "(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory"],
        );
        if let Ok(b) = ram.trim().parse::<u64>() {
            hw.ram_mb = b / 1024 / 1024;
        }
    }
    #[cfg(any(target_os = "android", target_os = "linux"))]
    {
        if let Ok(m) = fs::read_to_string("/proc/meminfo") {
            if let Some(kb) = m
                .lines()
                .find(|l| l.starts_with("MemTotal"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse::<u64>().ok())
            {
                hw.ram_mb = kb / 1024;
            }
        }
        if let Ok(c) = fs::read_to_string("/proc/cpuinfo") {
            if let Some(n) = c
                .lines()
                .find(|l| l.starts_with("model name") || l.starts_with("Hardware"))
                .and_then(|l| l.split(':').nth(1))
            {
                hw.cpu = n.trim().to_string();
            }
        }
        if let Ok(v) = fs::read_to_string("/proc/version") {
            hw.os_version = v.trim().chars().take(120).collect();
        }
    }
    hw
}

// ---------------------------------------------------------------------------
// Panic hook / crash_pending.json
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrashReport {
    pub app_version: String,
    pub platform: String,
    pub panic_text: String,
    pub log_tail: String,
    pub fingerprint: String,
    pub timestamp: u64,
    pub hardware: HardwareInfo,
}

pub fn fingerprint(kind: &str, text: &str) -> String {
    // Stable across runs: strip digits (addresses, line jitter) and hash.
    let norm: String = text.chars().filter(|c| !c.is_ascii_digit()).collect();
    let mut h = DefaultHasher::new();
    kind.hash(&mut h);
    norm.hash(&mut h);
    APP_VERSION.hash(&mut h);
    format!("{:016x}", h.finish())
}

pub fn crash_pending_path(root: &Path) -> PathBuf {
    logs_dir(root).join("crash_pending.json")
}

/// Install a panic hook writing `logs/crash_pending.json`.
pub fn install_panic_hook(root: &Path) {
    let root = root.to_path_buf();
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let loc = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown panic".into());
        let text = mask_secrets(&format!("panic at {loc}: {payload}"));
        write_line("PANIC", &text);
        let report = CrashReport {
            app_version: APP_VERSION.into(),
            platform: platform_name().into(),
            fingerprint: fingerprint("crash", &text),
            panic_text: text,
            log_tail: log_tail(&root, 80),
            timestamp: SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
            hardware: collect_hardware_info(""),
        };
        let _ = fs::create_dir_all(logs_dir(&root));
        if let Ok(json) = serde_json::to_string_pretty(&report) {
            let _ = fs::write(crash_pending_path(&root), json);
        }
        prev(info);
    }));
}

/// Read a pending crash report left by a previous run, if any.
pub fn take_pending_crash(root: &Path) -> Option<CrashReport> {
    serde_json::from_slice(&fs::read(crash_pending_path(root)).ok()?).ok()
}

pub fn clear_pending_crash(root: &Path) {
    let _ = fs::remove_file(crash_pending_path(root));
}

// ---------------------------------------------------------------------------
// Bot reporting
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportOutcome {
    Sent,
    Duplicate,
    RateLimited,
    Failed(String),
}

async fn post_report(
    client: &reqwest::Client,
    bot_url: &str,
    body: &serde_json::Value,
) -> ReportOutcome {
    let url = format!("{}/report", bot_url.trim_end_matches('/'));
    match client.post(url).json(body).timeout(std::time::Duration::from_secs(15)).send().await {
        Ok(r) => {
            let status = r.status();
            if status.as_u16() == 429 {
                return ReportOutcome::RateLimited;
            }
            if !status.is_success() {
                return ReportOutcome::Failed(format!("HTTP {status}"));
            }
            let v: serde_json::Value = r.json().await.unwrap_or_default();
            if v.get("duplicate").and_then(|d| d.as_bool()).unwrap_or(false) {
                ReportOutcome::Duplicate
            } else {
                ReportOutcome::Sent
            }
        }
        Err(e) => ReportOutcome::Failed(e.to_string()),
    }
}

/// POST /report to KinoLampa-Bot. `kind`: "crash" | "error" | "manual".
pub async fn send_report_to_bot(
    client: &reqwest::Client,
    bot_url: &str,
    kind: &str,
    hardware_info: &HardwareInfo,
    log_tail: &str,
    app_version: &str,
) -> ReportOutcome {
    let tail = mask_secrets(log_tail);
    let body = serde_json::json!({
        "app_version": app_version,
        "platform": platform_name(),
        "kind": kind,
        "fingerprint": fingerprint(kind, tail.lines().last().unwrap_or("")),
        "hardware": hardware_info,
        "log_tail": tail,
    });
    post_report(client, bot_url, &body).await
}

/// Send a pending crash (if present); deletes it on Sent/Duplicate.
pub async fn send_pending_crash(
    client: &reqwest::Client,
    bot_url: &str,
    root: &Path,
) -> Option<ReportOutcome> {
    let c = take_pending_crash(root)?;
    let tail = mask_secrets(&format!("{}\n{}", c.panic_text, c.log_tail));
    let body = serde_json::json!({
        "app_version": c.app_version, "platform": c.platform, "kind": "crash",
        "fingerprint": c.fingerprint, "hardware": c.hardware, "log_tail": tail,
    });
    let res = post_report(client, bot_url, &body).await;
    if matches!(res, ReportOutcome::Sent | ReportOutcome::Duplicate) {
        clear_pending_crash(root);
    }
    Some(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks() {
        let s = mask_secrets("GET /x?api_key=abc123&q=1 Authorization: Bearer tok.en-1 password: hunter2");
        assert!(!s.contains("abc123") && !s.contains("tok.en") && !s.contains("hunter2"), "{s}");
        assert!(s.contains("q=1"));
    }
}
