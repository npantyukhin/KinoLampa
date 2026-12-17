use crate::config::AppConfig;
use reqwest::Client;
use serde_json::{json, Value};

pub async fn is_alive(client: &Client, cfg: &AppConfig) -> bool {
    let base = cfg.torrserve_url.trim_end_matches('/');
    if let Ok(resp) = client.get(format!("{base}/echo")).send().await {
        return resp.status().is_success();
    }
    false
}

/// Configure TorrServer cache mode (RAM or Disk) and cleanup policy.
pub async fn configure_ram_buffer(client: &Client, cfg: &AppConfig) {
    let base = cfg.torrserve_url.trim_end_matches('/');
    let cache_bytes = cfg.torrserve_cache_mb.clamp(128, 4096) * 1024 * 1024;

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
                obj.insert("PreloadCache".to_string(), json!(50));
                obj.insert("UseDisk".to_string(), json!(cfg.torrserve_use_disk));
                obj.insert("RemoveCacheOnDrop".to_string(), json!(!cfg.torrserve_use_disk));
                if cfg.torrserve_use_disk && !cfg.torrserve_save_path.trim().is_empty() {
                    let _ = std::fs::create_dir_all(cfg.torrserve_save_path.trim());
                    obj.insert("TorrentsSavePath".to_string(), json!(cfg.torrserve_save_path.trim()));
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
    crate::logger::log(&format!("Removing TorrServer cache for hash {hash}"));
    let _ = client
        .post(format!("{base}/torrents"))
        .json(&json!({"action": "rem", "hash": hash}))
        .send()
        .await;
}

#[derive(Debug, Clone)]
pub struct TorrentFile {
    pub id: i32,
    pub path: String,
}

fn is_video_file(path: &str) -> bool {
    let lower = path.to_lowercase();
    [".mkv", ".mp4", ".avi", ".mov", ".m4v", ".ts", ".webm"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

pub async fn fetch_torrent_files_with_progress<F>(
    client: &Client,
    cfg: &AppConfig,
    magnet: &str,
    max_attempts: usize,
    mut on_attempt: F,
) -> Vec<TorrentFile>
where
    F: FnMut(usize, usize) + Send,
{
    let base = cfg.torrserve_url.trim_end_matches('/');
    let payload = json!({
        "action": "add",
        "link": magnet,
        "save_to_db": false
    });
    let mut hash_str = String::new();
    let total = max_attempts.max(1);
    for attempt in 0..total {
        on_attempt(attempt + 1, total);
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
                                    if is_video_file(&path) {
                                        Some(TorrentFile { id, path })
                                    } else {
                                        None
                                    }
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    if !files.is_empty() {
                        files.sort_by(|a, b| a.path.cmp(&b.path));
                        crate::logger::log(&format!(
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
    crate::logger::log("TorrServe file_stats: 0 video files after retries");
    Vec::new()
}

pub async fn fetch_torrent_files(client: &Client, cfg: &AppConfig, magnet: &str) -> Vec<TorrentFile> {
    fetch_torrent_files_with_progress(client, cfg, magnet, 6, |_, _| {}).await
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

    let idx = (episode.max(1) as usize).saturating_sub(1);
    files.get(idx).map(|f| (f.id, f.path.clone()))
}
