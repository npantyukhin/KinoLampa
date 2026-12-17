use crate::config::AppConfig;
use crate::models::TorrentItem;
use reqwest::Client;
use serde_json::Value;
use std::collections::HashSet;

fn format_size(bytes: Option<f64>, size_name: Option<&str>) -> String {
    if let Some(s) = size_name {
        if !s.trim().is_empty() {
            return s.to_string();
        }
    }
    if let Some(b) = bytes {
        if b > 0.0 {
            let gb = b / (1024.0 * 1024.0 * 1024.0);
            if gb >= 1.0 {
                return format!("{gb:.2} GB");
            }
            let mb = b / (1024.0 * 1024.0);
            return format!("{mb:.0} MB");
        }
    }
    "?".to_string()
}

fn detect_quality(title: &str, raw_q: Option<&Value>) -> String {
    let lower = title.to_lowercase();
    if lower.contains("2160p") || lower.contains("4k") || lower.contains("uhd") {
        return "4K".to_string();
    }
    if let Some(v) = raw_q {
        if let Some(n) = v.as_i64() {
            if n >= 2160 {
                return "4K".to_string();
            }
            if n > 0 {
                return format!("{n}p");
            }
        } else if let Some(s) = v.as_str() {
            if !s.is_empty() {
                return if s.chars().all(|c| c.is_ascii_digit()) {
                    format!("{s}p")
                } else {
                    s.to_string()
                };
            }
        }
    }
    if lower.contains("1080p") {
        "1080p".to_string()
    } else if lower.contains("720p") {
        "720p".to_string()
    } else {
        "HD".to_string()
    }
}

fn parse_jacred_v1(arr: &[Value]) -> Vec<TorrentItem> {
    arr.iter()
        .filter_map(|v| {
            let magnet = v.get("magnet").and_then(|m| m.as_str())?.to_string();
            if magnet.is_empty() {
                return None;
            }
            let title = v.get("title").and_then(|t| t.as_str()).unwrap_or("Торрент").to_string();
            let quality = detect_quality(&title, v.get("quality"));
            let size = format_size(
                v.get("size").and_then(|s| s.as_f64()),
                v.get("sizeName").and_then(|s| s.as_str()),
            );
            let voices = v
                .get("voices")
                .and_then(|vs| vs.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();

            Some(TorrentItem {
                title,
                magnet,
                quality,
                size,
                seeders: v.get("sid").and_then(|s| s.as_i64()).unwrap_or(0),
                peers: v.get("pir").and_then(|p| p.as_i64()).unwrap_or(0),
                tracker: v.get("tracker").and_then(|t| t.as_str()).unwrap_or("JacRed").to_string(),
                voices,
            })
        })
        .collect()
}

fn parse_jackett_v2(val: &Value) -> Vec<TorrentItem> {
    let Some(arr) = val.get("Results").and_then(|r| r.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|v| {
            let mut magnet = v
                .get("MagnetUri")
                .or_else(|| v.get("Link"))
                .and_then(|m| m.as_str())
                .unwrap_or("")
                .to_string();
            if magnet.is_empty() {
                if let Some(ih) = v.get("InfoHash").and_then(|h| h.as_str()) {
                    if ih.len() == 40 {
                        magnet = format!("magnet:?xt=urn:btih:{}", ih.to_lowercase());
                    }
                }
            }
            if magnet.is_empty() {
                return None;
            }
            let title = v.get("Title").and_then(|t| t.as_str()).unwrap_or("Торрент").to_string();
            let quality = detect_quality(&title, None);
            let size = format_size(v.get("Size").and_then(|s| s.as_f64()), None);
            Some(TorrentItem {
                title,
                magnet,
                quality,
                size,
                seeders: v.get("Seeders").and_then(|s| s.as_i64()).unwrap_or(0),
                peers: v.get("Peers").and_then(|p| p.as_i64()).unwrap_or(0),
                tracker: v
                    .get("Tracker")
                    .or_else(|| v.get("TrackerId"))
                    .and_then(|t| t.as_str())
                    .unwrap_or("JacRed")
                    .to_string(),
                voices: String::new(),
            })
        })
        .collect()
}

pub async fn search_torrents(
    client: &Client,
    cfg: &AppConfig,
    title: &str,
    orig_title: &str,
    year: &str,
    media_type: &str,
) -> Vec<TorrentItem> {
    let mut queries = Vec::new();
    if !title.is_empty() && !year.is_empty() && media_type == "movie" {
        queries.push(format!("{title} {year}"));
    }
    if !title.is_empty() {
        queries.push(title.to_string());
    }
    if !orig_title.is_empty() && orig_title.to_lowercase() != title.to_lowercase() {
        if !year.is_empty() && media_type == "movie" {
            queries.push(format!("{orig_title} {year}"));
        } else {
            queries.push(orig_title.to_string());
        }
    }

    let mut found = Vec::new();
    for base_url in &cfg.jacred_urls {
        let base = base_url.trim_end_matches('/');
        for q in &queries {
            let url = format!("{base}/api/v1.0/torrents?search={}", urlencoding::encode(q));
            if let Ok(resp) = client.get(&url).send().await {
                if resp.status().is_success() {
                    if let Ok(val) = resp.json::<Value>().await {
                        if let Some(arr) = val.as_array() {
                            let parsed = parse_jacred_v1(arr);
                            if !parsed.is_empty() {
                                found = parsed;
                                break;
                            }
                        }
                    }
                }
            }
        }
        if !found.is_empty() {
            break;
        }
        for q in &queries {
            let url = format!("{base}/api/v2.0/indexers/all/results?Query={}", urlencoding::encode(q));
            if let Ok(resp) = client.get(&url).send().await {
                if resp.status().is_success() {
                    if let Ok(val) = resp.json::<Value>().await {
                        let parsed = parse_jackett_v2(&val);
                        if !parsed.is_empty() {
                            found = parsed;
                            break;
                        }
                    }
                }
            }
        }
        if !found.is_empty() {
            break;
        }
    }

    let mut seen = HashSet::new();
    found.retain(|item| seen.insert(item.magnet.clone()));
    found.sort_by(|a, b| b.seeders.cmp(&a.seeders));
    found.truncate(60);
    crate::logger::log(&format!("JacRed search for '{title}' -> {} torrents", found.len()));
    found
}
