use kinolampa_core::config::AppConfig;
use kinolampa_core::logger;
use reqwest::Client;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

static TORRSERVE_PROC: Mutex<Option<Child>> = Mutex::new(None);

pub async fn is_alive(client: &Client, cfg: &AppConfig) -> bool {
    let base = cfg.torrserve_url.trim_end_matches('/');
    if let Ok(resp) = client.get(format!("{base}/echo")).send().await {
        return resp.status().is_success();
    }
    false
}

pub fn effective_cache_dir(root: &Path, cfg: &AppConfig) -> PathBuf {
    let trimmed = cfg.torrserve_save_path.trim();
    if trimmed.is_empty() {
        root.join("cache").join("torrents")
    } else {
        PathBuf::from(trimmed)
    }
}

pub async fn ensure_running(client: &Client, root: &Path, cfg: &AppConfig) -> Result<(), String> {
    if is_alive(client, cfg).await {
        configure_ram_buffer(client, root, cfg).await;
        return Ok(());
    }

    let exe = root.join("bin").join("TorrServer.exe");
    if !exe.exists() {
        return Err("Не найден bin\\TorrServer.exe".to_string());
    }

    {
        let mut guard = TORRSERVE_PROC.lock().map_err(|e| e.to_string())?;
        let mut cmd = Command::new(&exe);
        cmd.args(["-p", "8090"])
            .current_dir(exe.parent().unwrap_or(root))
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW

        let child = cmd.spawn().map_err(|e| format!("Ошибка запуска TorrServer: {e}"))?;
        *guard = Some(child);
    }

    for _ in 0..20 {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        if is_alive(client, cfg).await {
            logger::log("TorrServer started and responding on port 8090");
            configure_ram_buffer(client, root, cfg).await;
            return Ok(());
        }
    }

    logger::log("TorrServer failed to respond on port 8090");
    Err("TorrServer не ответил на порту 8090".to_string())
}

/// Configure TorrServer cache mode (RAM or Disk) and cleanup policy.
pub async fn configure_ram_buffer(client: &Client, root: &Path, cfg: &AppConfig) {
    let base = cfg.torrserve_url.trim_end_matches('/');
    let effective_mb = if cfg.torrserve_use_disk {
        cfg.torrserve_cache_mb.max(4096).min(16384)
    } else {
        cfg.torrserve_cache_mb.clamp(128, 4096)
    };
    let cache_bytes = effective_mb * 1024 * 1024;
    let preload_pct = if cfg.torrserve_use_disk { 5 } else { 50 };
    let save_dir = effective_cache_dir(root, cfg);

    if let Ok(resp) = client
        .post(format!("{base}/settings"))
        .json(&json!({"action": "get"}))
        .send()
        .await
    {
        if let Ok(mut settings) = resp.json::<Value>().await {
            if let Some(obj) = settings.as_object_mut() {
                obj.insert("CacheSize".to_string(), json!(cache_bytes));
                obj.insert("ReaderReadAHead".to_string(), json!(95));
                obj.insert("PreloadCache".to_string(), json!(preload_pct));
                obj.insert("ConnectionsLimit".to_string(), json!(60));
                obj.insert("UseDisk".to_string(), json!(cfg.torrserve_use_disk));
                obj.insert("RemoveCacheOnDrop".to_string(), json!(!cfg.torrserve_use_disk));
                if cfg.torrserve_use_disk {
                    let _ = std::fs::create_dir_all(&save_dir);
                    obj.insert("TorrentsSavePath".to_string(), json!(save_dir.to_string_lossy().to_string()));
                }
                let _ = client
                    .post(format!("{base}/settings"))
                    .json(&json!({"action": "set", "sets": settings}))
                    .send()
                    .await;
            }
        }
    }
}

pub fn stream_url(cfg: &AppConfig, magnet: &str, file_index: i32) -> String {
    let base = cfg.torrserve_url.trim_end_matches('/');
    format!(
        "{base}/stream?link={}&index={file_index}&play",
        urlencoding::encode(magnet)
    )
}

pub fn extract_magnet_hash(magnet: &str) -> Option<String> {
    let lower = magnet.to_lowercase();
    let idx = lower.find("xt=urn:btih:")?;
    let rest = &magnet[idx + "xt=urn:btih:".len()..];
    let hash = rest.split('&').next()?.trim();
    if hash.is_empty() {
        None
    } else {
        Some(hash.to_string())
    }
}

pub async fn remove_torrent_cache(client: &Client, cfg: &AppConfig, magnet: &str) {
    let Some(hash) = extract_magnet_hash(magnet) else { return };
    let base = cfg.torrserve_url.trim_end_matches('/');
    logger::log(&format!("Removing TorrServer cache for hash {hash}"));
    let _ = client
        .post(format!("{base}/torrents"))
        .json(&json!({"action": "rem", "hash": hash}))
        .send()
        .await;
}

pub async fn remove_torrent_cache_by_hash(client: &Client, root: &Path, cfg: &AppConfig, hash: &str) {
    let h = hash.trim();
    if h.is_empty() {
        return;
    }
    let base = cfg.torrserve_url.trim_end_matches('/');
    logger::log(&format!("Removing TorrServer + disk cache for hash {h}"));
    let _ = client
        .post(format!("{base}/torrents"))
        .json(&json!({"action": "rem", "hash": h}))
        .send()
        .await;
    let save_dir = effective_cache_dir(root, cfg);
    let candidate = save_dir.join(h);
    if candidate.is_dir() {
        let _ = std::fs::remove_dir_all(&candidate);
    } else if candidate.is_file() {
        let _ = std::fs::remove_file(&candidate);
    }
    let lower_cand = save_dir.join(h.to_lowercase());
    if lower_cand.is_dir() {
        let _ = std::fs::remove_dir_all(&lower_cand);
    } else if lower_cand.is_file() {
        let _ = std::fs::remove_file(&lower_cand);
    }
}

fn dir_or_file_size(p: &Path) -> u64 {
    if p.is_file() {
        return std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    }
    if p.is_dir() {
        let mut total = 0u64;
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                total = total.saturating_add(dir_or_file_size(&e.path()));
            }
        }
        return total;
    }
    0
}

#[derive(Debug, Clone, Default)]
pub struct TorrServeListEntry {
    pub hash: String,
    pub title: String,
    pub disk_bytes: u64,
}

pub async fn list_torrents_cache(client: &Client, root: &Path, cfg: &AppConfig) -> Vec<TorrServeListEntry> {
    let base = cfg.torrserve_url.trim_end_matches('/');
    let save_dir = effective_cache_dir(root, cfg);
    let mut out: Vec<TorrServeListEntry> = Vec::new();
    if let Ok(resp) = client
        .post(format!("{base}/torrents"))
        .json(&json!({"action": "list"}))
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(Value::Array(arr)) = resp.json::<Value>().await {
                for item in arr {
                    let hash = item.get("hash").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    if hash.is_empty() {
                        continue;
                    }
                    let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let loaded = item.get("loaded_size").and_then(|v| v.as_u64()).unwrap_or(0);
                    let on_disk = dir_or_file_size(&save_dir.join(&hash))
                        .max(dir_or_file_size(&save_dir.join(hash.to_lowercase())));
                    let disk_bytes = on_disk.max(loaded);
                    out.push(TorrServeListEntry {
                        hash,
                        title,
                        disk_bytes,
                    });
                }
            }
        }
    }
    // Fallback/merge: scan disk cache directory directly so cached torrents show up
    // immediately at startup even before TorrServer finishes booting.
    if let Ok(rd) = std::fs::read_dir(&save_dir) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.len() >= 32
                && name.chars().all(|c| c.is_ascii_hexdigit())
                && !out.iter().any(|e| e.hash.eq_ignore_ascii_case(&name))
            {
                let disk_bytes = dir_or_file_size(&entry.path());
                if disk_bytes > 0 {
                    out.push(TorrServeListEntry {
                        hash: name.to_uppercase(),
                        title: String::new(),
                        disk_bytes,
                    });
                }
            }
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct TorrentFile {
    pub id: i32,
    pub path: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Default)]
pub struct TorrentLiveInfo {
    pub stat_string: String,
    pub download_speed: f64,
    pub active_peers: i64,
    pub total_peers: i64,
    pub files: Vec<TorrentFile>,
}

fn extract_btih(magnet: &str) -> Option<String> {
    let lower = magnet.to_lowercase();
    let idx = lower.find("xt=urn:btih:")?;
    let rest = &magnet[idx + 12..];
    let hash: String = rest.chars().take_while(|c| *c != '&').collect();
    if hash.is_empty() { None } else { Some(hash) }
}

pub async fn fetch_torrent_status(client: &Client, cfg: &AppConfig, magnet: &str) -> Option<TorrentLiveInfo> {
    let base = cfg.torrserve_url.trim_end_matches('/');
    let req_body = if let Some(h) = extract_btih(magnet) {
        json!({ "action": "get", "hash": h })
    } else {
        json!({ "action": "add", "link": magnet, "save_to_db": cfg.torrserve_use_disk })
    };
    let resp = client.post(format!("{base}/torrents")).json(&req_body).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val = resp.json::<Value>().await.ok()?;
    let stat_string = val
        .get("stat_string")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let download_speed = val.get("download_speed").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let active_peers = val.get("active_peers").and_then(|v| v.as_i64()).unwrap_or(0);
    let total_peers = val.get("total_peers").and_then(|v| v.as_i64()).unwrap_or(0);
    let mut files: Vec<TorrentFile> = val
        .get("file_stats")
        .and_then(|f| f.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let id = item.get("id").and_then(|x| x.as_i64())? as i32;
                    let path = item.get("path").and_then(|x| x.as_str())?.to_string();
                    let size_bytes = item.get("length").and_then(|x| x.as_u64()).unwrap_or(0);
                    if is_video_file(&path) {
                        Some(TorrentFile { id, path, size_bytes })
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Some(TorrentLiveInfo {
        stat_string,
        download_speed,
        active_peers,
        total_peers,
        files,
    })
}

fn is_video_file(path: &str) -> bool {
    let lower = path.to_lowercase();
    [".mkv", ".mp4", ".avi", ".mov", ".m4v", ".ts", ".webm"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

pub async fn fetch_torrent_files(client: &Client, cfg: &AppConfig, magnet: &str) -> Vec<TorrentFile> {
    let base = cfg.torrserve_url.trim_end_matches('/');
    let payload = json!({
        "action": "add",
        "link": magnet,
        "save_to_db": cfg.torrserve_use_disk
    });
    let mut hash_str = String::new();
    for attempt in 0..6 {
        let req_body = if attempt == 0 || hash_str.is_empty() {
            payload.clone()
        } else {
            json!({
                "action": "get",
                "hash": hash_str
            })
        };
        if let Ok(resp) = client.post(format!("{base}/torrents")).json(&req_body).send().await {
            if resp.status().is_success() {
                if let Ok(val) = resp.json::<Value>().await {
                    if hash_str.is_empty() {
                        if let Some(h) = val.get("hash").and_then(|v| v.as_str()) {
                            hash_str = h.to_string();
                        }
                    }
                    let mut files: Vec<TorrentFile> = val
                        .get("file_stats")
                        .and_then(|f| f.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|item| {
                                    let id = item.get("id").and_then(|x| x.as_i64())? as i32;
                                    let path = item.get("path").and_then(|x| x.as_str())?.to_string();
                                    let size_bytes = item.get("length").and_then(|x| x.as_u64()).unwrap_or(0);
                                    if is_video_file(&path) {
                                        Some(TorrentFile { id, path, size_bytes })
                                    } else {
                                        None
                                    }
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    if !files.is_empty() {
                        files.sort_by(|a, b| a.path.cmp(&b.path));
                        logger::log(&format!(
                            "TorrServe file_stats (attempt {}): {} video files",
                            attempt + 1,
                            files.len()
                        ));
                        return files;
                    }
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(450)).await;
    }
    logger::log("TorrServe file_stats: 0 video files after retries");
    Vec::new()
}

pub fn try_match_episode_file(files: &[TorrentFile], season: i32, episode: i32) -> Option<(i32, String)> {
    if files.is_empty() {
        return None;
    }
    if files.len() == 1 && episode <= 1 {
        return Some((files[0].id, files[0].path.clone()));
    }

    let s2 = format!("{season:02}");
    let e2 = format!("{episode:02}");
    let patterns = [
        format!("s{s2}e{e2}"),
        format!("s{season}e{e2}"),
        format!("s{s2}e{episode}"),
        format!("{season}x{e2}"),
        format!("{s2}x{e2}"),
        format!("e{e2}"),
        format!(" {e2} "),
        format!(".{e2}."),
        format!("_{e2}_"),
        format!("-{e2}-"),
        format!("серия {episode}"),
        format!("{episode} серия"),
    ];

    for f in files {
        let lower = f.path.to_lowercase();
        if patterns.iter().any(|p| lower.contains(p)) {
            return Some((f.id, f.path.clone()));
        }
    }

    // Fallback: pick by 1-based index if season pack is ordered
    let idx = (episode.max(1) as usize).saturating_sub(1);
    files.get(idx).map(|f| (f.id, f.path.clone()))
}

pub fn shutdown() {
    if let Ok(mut guard) = TORRSERVE_PROC.lock() {
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
        }
    }
}

pub async fn download_torrserve(client: &Client, root: &Path) -> Result<(), String> {
    let bin_dir = root.join("bin");
    std::fs::create_dir_all(&bin_dir).map_err(|e| e.to_string())?;
    let rel = client
        .get("https://api.github.com/repos/YouROK/TorrServer/releases/latest")
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json::<Value>()
        .await
        .map_err(|e| e.to_string())?;

    let assets = rel
        .get("assets")
        .and_then(|a| a.as_array())
        .ok_or_else(|| "Не найден список файлов релиза TorrServer".to_string())?;

    let dl_url = assets
        .iter()
        .find_map(|a| {
            let name = a.get("name")?.as_str()?.to_lowercase();
            if name.contains("windows") && name.contains("amd64") && name.ends_with(".exe") {
                a.get("browser_download_url")?.as_str().map(|s| s.to_string())
            } else {
                None
            }
        })
        .ok_or_else(|| "Не найден Windows amd64 бинарник TorrServer".to_string())?;

    let bytes = client
        .get(&dl_url)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .bytes()
        .await
        .map_err(|e| e.to_string())?;

    let dest = bin_dir.join("TorrServer.exe");
    let tmp = bin_dir.join("TorrServer.exe.part");
    std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
    Ok(())
}

pub async fn download_libmpv(client: &Client, root: &Path) -> Result<(), String> {
    let bin_dir = root.join("bin");
    std::fs::create_dir_all(&bin_dir).map_err(|e| e.to_string())?;
    let rel = client
        .get("https://api.github.com/repos/shinchiro/mpv-winbuild-cmake/releases/latest")
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json::<Value>()
        .await
        .map_err(|e| e.to_string())?;

    let assets = rel
        .get("assets")
        .and_then(|a| a.as_array())
        .ok_or_else(|| "Не найден список файлов релиза mpv".to_string())?;

    let dl_url = assets
        .iter()
        .find_map(|a| {
            let name = a.get("name")?.as_str()?;
            if name.starts_with("mpv-dev-x86_64-") && name.ends_with(".7z") && !name.contains("v3") {
                a.get("browser_download_url")?.as_str().map(|s| s.to_string())
            } else {
                None
            }
        })
        .ok_or_else(|| "Не найден архив mpv-dev-x86_64".to_string())?;

    let bytes = client
        .get(&dl_url)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .bytes()
        .await
        .map_err(|e| e.to_string())?;

    let archive = bin_dir.join("mpv-dev.7z");
    std::fs::write(&archive, &bytes).map_err(|e| e.to_string())?;

    let mut cmd = Command::new("tar");
    cmd.args([
        "-xf",
        &archive.to_string_lossy(),
        "-C",
        &bin_dir.to_string_lossy(),
        "libmpv-2.dll",
    ]);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let status = cmd.status().map_err(|e| format!("Ошибка распаковки tar: {e}"))?;
    let _ = std::fs::remove_file(&archive);

    if !status.success() || !bin_dir.join("libmpv-2.dll").exists() {
        return Err("Не удалось извлечь libmpv-2.dll из архива".to_string());
    }
    Ok(())
}
