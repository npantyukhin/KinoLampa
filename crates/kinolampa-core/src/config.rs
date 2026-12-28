use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub first_run_done: bool,
    pub tmdb_api_key: String,
    pub kinopoisk_api_key: String,
    pub cub_token: String,
    pub cub_email: String,
    pub cub_profile_id: i64,
    pub language: String,
    pub jacred_urls: Vec<String>,
    pub jacred_disabled_urls: Vec<String>,
    pub torrserve_url: String,
    pub torrserve_cache_mb: u64,
    pub torrserve_use_disk: bool,
    pub torrserve_save_path: String,
    pub torrserve_remove_on_drop: bool,
    pub vlc_path: String,
    pub android_player_pkg: String,
    pub use_external_player_only: bool,
    pub watched_threshold_pct: i32,
    pub seek_step_sec: i32,
    pub auto_next_episode: bool,
    pub default_quality: String,
    pub hide_zero_seeds: bool,
    pub pref_audio_lang: String,
    pub default_subs_enabled: bool,
    pub timeout_sec: u64,
    pub seen_news_ids: Vec<String>,
    pub log_level: String,
    pub auto_report_crashes: bool,
    pub low_memory_mode: bool,
}

pub fn default_jacred_urls() -> Vec<String> {
    vec![
        "https://jr.maxvol.pro".to_string(),
        "https://jacred.su".to_string(),
        "https://jac.black".to_string(),
        "https://ru.jac.black".to_string(),
        "https://jac.red".to_string(),
    ]
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            first_run_done: false,
            tmdb_api_key: "179e186c4985c294159897f2b79da534".to_string(),
            kinopoisk_api_key: String::new(),
            cub_token: String::new(),
            cub_email: String::new(),
            cub_profile_id: 0,
            language: "ru-RU".to_string(),
            jacred_urls: default_jacred_urls(),
            jacred_disabled_urls: Vec::new(),
            torrserve_url: "http://127.0.0.1:8090".to_string(),
            torrserve_cache_mb: 384,
            torrserve_use_disk: true,
            torrserve_save_path: String::new(),
            torrserve_remove_on_drop: false,
            vlc_path: r"C:\Program Files\VideoLAN\VLC\vlc.exe".to_string(),
            android_player_pkg: String::new(),
            use_external_player_only: false,
            watched_threshold_pct: 90,
            seek_step_sec: 10,
            auto_next_episode: true,
            default_quality: "all".to_string(),
            hide_zero_seeds: false,
            pref_audio_lang: "rus".to_string(),
            default_subs_enabled: false,
            timeout_sec: 12,
            seen_news_ids: Vec::new(),
            log_level: "info".to_string(),
            auto_report_crashes: true,
            low_memory_mode: false,
        }
    }
}

pub fn app_root_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            // When running via cargo run in target\debug or target\release, use project root if config.json exists there
            let candidate = dir.join("config.json");
            if candidate.exists() {
                return dir.to_path_buf();
            }
            if let Some(p1) = dir.parent().and_then(|p| p.parent()) {
                if p1.join("config.json").exists() || p1.join("Cargo.toml").exists() {
                    return p1.to_path_buf();
                }
            }
            return dir.to_path_buf();
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub fn config_path(root: &Path) -> PathBuf {
    root.join("config.json")
}

pub fn library_path(root: &Path) -> PathBuf {
    root.join("data").join("library.json")
}

fn norm_jacred_url(u: &str) -> String {
    u.trim().trim_end_matches('/').to_ascii_lowercase()
}

/// Appends any newly introduced default JacRed mirrors without touching or removing
/// user-added URLs or mirrors the user explicitly disabled.
pub fn merge_default_jacred_urls(cfg: &mut AppConfig) -> bool {
    let mut changed = false;
    for def in default_jacred_urls() {
        let key = norm_jacred_url(&def);
        let in_active = cfg.jacred_urls.iter().any(|u| norm_jacred_url(u) == key);
        let in_disabled = cfg.jacred_disabled_urls.iter().any(|u| norm_jacred_url(u) == key);
        if !in_active && !in_disabled {
            cfg.jacred_urls.push(def);
            changed = true;
        }
    }
    changed
}

pub fn load_config(root: &Path) -> AppConfig {
    let path = config_path(root);
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&raw) {
            if merge_default_jacred_urls(&mut cfg) {
                let _ = save_config(root, &cfg);
            }
            return cfg;
        }
    }
    let def = AppConfig::default();
    let _ = save_config(root, &def);
    def
}

pub fn save_config(root: &Path, cfg: &AppConfig) -> Result<(), String> {
    let path = config_path(root);
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WatchProgress {
    pub position_sec: f64,
    pub duration_sec: f64,
    pub magnet: String,
    pub torrent_title: String,
    #[serde(default)]
    pub season: i32,
    #[serde(default)]
    pub episode: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SeriesTrackPref {
    #[serde(default)]
    pub audio_label: Option<String>,
    #[serde(default)]
    pub sub_label: Option<String>,
    #[serde(default)]
    pub sub_disabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CachedMediaItem {
    pub key: String,
    pub title: String,
    pub media_type: String,
    #[serde(default)]
    pub season: i32,
    #[serde(default)]
    pub episode: i32,
    pub magnet: String,
    pub hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LocalLibrary {
    #[serde(default)]
    pub favorites: Vec<crate::models::MediaCard>,
    #[serde(default)]
    pub watch_later: Vec<crate::models::MediaCard>,
    #[serde(default)]
    pub history: Vec<crate::models::MediaCard>,
    #[serde(default)]
    pub progress: std::collections::HashMap<String, WatchProgress>,
    #[serde(default)]
    pub watched_episodes: std::collections::HashMap<String, Vec<String>>,
    #[serde(default)]
    pub series_prefs: std::collections::HashMap<String, SeriesTrackPref>,
    #[serde(default)]
    pub search_history: Vec<String>,
    #[serde(default)]
    pub seen_episode_keys: Vec<String>,
    #[serde(default)]
    pub cached_items: Vec<CachedMediaItem>,
}

pub fn load_library(root: &Path) -> LocalLibrary {
    let path = library_path(root);
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(lib) = serde_json::from_str::<LocalLibrary>(&raw) {
            return lib;
        }
    }
    LocalLibrary::default()
}

pub fn save_library(root: &Path, lib: &LocalLibrary) -> Result<(), String> {
    let path = library_path(root);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let json = serde_json::to_string_pretty(lib).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}

pub const CACHE_TTL_SECS: i64 = 24 * 3600;

pub fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheEntry<T> {
    pub saved_at: i64,
    pub data: T,
}

impl<T> CacheEntry<T> {
    pub fn new(data: T) -> Self {
        Self {
            saved_at: now_unix_secs(),
            data,
        }
    }

    pub fn is_fresh(&self, now: i64) -> bool {
        now.saturating_sub(self.saved_at) < CACHE_TTL_SECS
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LocalCache {
    #[serde(default)]
    pub collections: Option<CacheEntry<Vec<crate::models::MediaCard>>>,
    #[serde(default)]
    pub catalogs: std::collections::HashMap<String, CacheEntry<Vec<crate::models::MediaCard>>>,
    #[serde(default)]
    pub details: std::collections::HashMap<
        String,
        CacheEntry<(crate::models::MediaDetails, Option<crate::api::kinopoisk::KpDetails>)>,
    >,
    #[serde(default)]
    pub persons: std::collections::HashMap<i64, CacheEntry<crate::models::PersonDetails>>,
    #[serde(default)]
    pub ai_recs: std::collections::HashMap<String, CacheEntry<Vec<crate::models::MediaCard>>>,
}

pub fn cache_path(root: &Path) -> PathBuf {
    root.join("cache.json")
}

pub fn load_cache(root: &Path) -> LocalCache {
    let path = cache_path(root);
    let now = now_unix_secs();
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(mut c) = serde_json::from_str::<LocalCache>(&raw) {
            if let Some(ref col) = c.collections {
                if !col.is_fresh(now) {
                    c.collections = None;
                }
            }
            c.catalogs.retain(|_, v| v.is_fresh(now));
            c.details.retain(|_, v| v.is_fresh(now));
            c.persons.retain(|_, v| v.is_fresh(now));
            c.ai_recs.retain(|_, v| v.is_fresh(now));
            return c;
        }
    }
    LocalCache::default()
}

pub fn save_cache(root: &Path, cache: &LocalCache) -> Result<(), String> {
    let path = cache_path(root);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let json = serde_json::to_string(cache).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}
