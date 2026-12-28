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

pub struct JacRedSearchResult {
    pub items: Vec<TorrentItem>,
    pub server_statuses: Vec<(String, bool, usize)>,
}

#[derive(Debug, Clone)]
pub struct JacRedPingResult {
    pub url: String,
    pub alive: bool,
    pub latency_ms: u64,
}

/// Pings all configured JacRed servers in parallel (3.5s timeout each)
/// and returns them sorted: alive servers first by lowest latency, then dead ones.
pub async fn ping_jacred_servers(client: &Client, urls: &[String]) -> Vec<JacRedPingResult> {
    let mut handles = Vec::new();
    for raw in urls {
        let base = raw.trim().trim_end_matches('/').to_string();
        if base.is_empty() {
            continue;
        }
        let c = client.clone();
        handles.push(tokio::spawn(async move {
            let probe_url = format!("{base}/api/v1.0/torrents?search=matrix");
            let t0 = std::time::Instant::now();
            let alive = match tokio::time::timeout(
                std::time::Duration::from_millis(3500),
                c.get(&probe_url).send(),
            )
            .await
            {
                Ok(Ok(resp)) => resp.status().is_success(),
                _ => false,
            };
            let latency_ms = t0.elapsed().as_millis() as u64;
            JacRedPingResult {
                url: base,
                alive,
                latency_ms,
            }
        }));
    }

    let mut results = Vec::new();
    for h in handles {
        if let Ok(r) = h.await {
            results.push(r);
        }
    }
    results.sort_by(|a, b| {
        b.alive
            .cmp(&a.alive)
            .then_with(|| a.latency_ms.cmp(&b.latency_ms))
    });
    let summary: Vec<String> = results
        .iter()
        .map(|r| {
            if r.alive {
                format!("{}({}ms)", r.url, r.latency_ms)
            } else {
                format!("{}(down)", r.url)
            }
        })
        .collect();
    crate::logger::log(&format!("JacRed startup ping: {}", summary.join(", ")));
    results
}

fn normalize_match_str(s: &str) -> String {
    s.to_lowercase()
        .replace('ё', "е")
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn title_exact_rank(tor_title: &str, query_title: &str, orig_title: &str) -> u8 {
    let t_low = tor_title.trim().to_lowercase();
    let t_norm = normalize_match_str(tor_title);
    for q in [query_title, orig_title] {
        let q_low = q.trim().to_lowercase();
        if q_low.is_empty() {
            continue;
        }
        if let Some(rest) = t_low.strip_prefix(&q_low) {
            let trimmed = rest.trim_start();
            if trimmed.is_empty()
                || trimmed.starts_with('(')
                || trimmed.starts_with('[')
                || trimmed.starts_with('/')
                || trimmed.starts_with('-')
                || trimmed.starts_with("сезон")
                || trimmed.starts_with("season")
                || trimmed.starts_with("s0")
                || trimmed.starts_with("s1")
                || trimmed.starts_with("s2")
            {
                return 0;
            }
            return 1;
        }
    }
    for q in [query_title, orig_title] {
        let q_norm = normalize_match_str(q);
        if !q_norm.is_empty() && t_norm.contains(&q_norm) {
            return 2;
        }
    }
    3
}

fn year_match_rank(tor_title: &str, year: &str) -> u8 {
    let Ok(target_y) = year.trim().parse::<i32>() else {
        return 1;
    };
    if !(1900..=2100).contains(&target_y) {
        return 1;
    }
    let mut found_years = Vec::new();
    let mut cur = String::new();
    for ch in tor_title.chars() {
        if ch.is_ascii_digit() {
            cur.push(ch);
        } else {
            if cur.len() == 4 {
                if let Ok(y) = cur.parse::<i32>() {
                    if (1920..=2035).contains(&y) {
                        found_years.push(y);
                    }
                }
            }
            cur.clear();
        }
    }
    if cur.len() == 4 {
        if let Ok(y) = cur.parse::<i32>() {
            if (1920..=2035).contains(&y) {
                found_years.push(y);
            }
        }
    }
    if found_years.is_empty() {
        return 1;
    }
    if found_years.iter().any(|&y| (y - target_y).abs() <= 1) {
        0
    } else {
        2
    }
}

/// Returns true when the torrent title plausibly matches the requested title and year.
pub fn torrent_matches_media(tor_title: &str, title: &str, orig_title: &str, year: &str) -> bool {
    let tr = title_exact_rank(tor_title, title, orig_title);
    if tr >= 3 {
        return false;
    }
    year_match_rank(tor_title, year) != 2
}

fn season_match_rank(tor_title: &str, season: i32) -> u8 {
    if season <= 0 {
        return 1;
    }
    let low = tor_title.to_lowercase();
    let s2 = format!("{season:02}");
    let target_pats = [
        format!("s{s2}"),
        format!("s{season}e"),
        format!("s{season} "),
        format!("сезон: {season}"),
        format!("сезон {season}"),
        format!("{season} сезон"),
        format!("season {season}"),
        format!("сезоны: 1-"),
        format!("сезоны 1-"),
        "все сезоны".to_string(),
        "complete".to_string(),
    ];
    if target_pats.iter().any(|p| low.contains(p)) {
        return 0;
    }
    // Check if another specific season is mentioned (e.g. "сезон: 2" or "s02")
    for other in 1..=30 {
        if other == season {
            continue;
        }
        let o2 = format!("{other:02}");
        if low.contains(&format!("s{o2}"))
            || low.contains(&format!("сезон: {other}"))
            || low.contains(&format!("сезон {other}"))
            || low.contains(&format!("{other} сезон"))
            || low.contains(&format!("season {other}"))
        {
            return 2;
        }
    }
    1
}

async fn query_single_jacred(client: &Client, base_url: &str, queries: &[String]) -> (bool, Vec<TorrentItem>) {
    let base = base_url.trim_end_matches('/');
    let mut any_ok = false;
    for q in queries {
        let url = format!("{base}/api/v1.0/torrents?search={}", urlencoding::encode(q));
        match client.get(&url).send().await {
            Ok(resp) => {
                if resp.status().is_success() {
                    any_ok = true;
                    if let Ok(val) = resp.json::<Value>().await {
                        if let Some(arr) = val.as_array() {
                            let parsed = parse_jacred_v1(arr);
                            if !parsed.is_empty() {
                                return (true, parsed);
                            }
                        }
                    }
                }
            }
            Err(_) => return (false, Vec::new()),
        }
    }
    for q in queries {
        let url = format!("{base}/api/v2.0/indexers/all/results?Query={}", urlencoding::encode(q));
        match client.get(&url).send().await {
            Ok(resp) => {
                if resp.status().is_success() {
                    any_ok = true;
                    if let Ok(val) = resp.json::<Value>().await {
                        let parsed = parse_jackett_v2(&val);
                        if !parsed.is_empty() {
                            return (true, parsed);
                        }
                    }
                }
            }
            Err(_) => return (any_ok, Vec::new()),
        }
    }
    (any_ok, Vec::new())
}

pub async fn search_torrents_with_opts(
    client: &Client,
    cfg: &AppConfig,
    title: &str,
    orig_title: &str,
    year: &str,
    media_type: &str,
    season: i32,
    server_filter: &str,
    custom_query: &str,
) -> JacRedSearchResult {
    let mut queries = Vec::new();
    let custom = custom_query.trim();
    if !custom.is_empty() {
        queries.push(custom.to_string());
    } else {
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
    }

    let targets: Vec<String> = if server_filter.is_empty() || server_filter == "all" {
        let enabled: Vec<String> = cfg
            .jacred_urls
            .iter()
            .filter(|u| !cfg.jacred_disabled_urls.iter().any(|d| d.eq_ignore_ascii_case(u)))
            .cloned()
            .collect();
        if enabled.is_empty() {
            cfg.jacred_urls.clone()
        } else {
            enabled
        }
    } else {
        vec![server_filter.to_string()]
    };

    let mut handles = Vec::new();
    for base_url in targets {
        let c = client.clone();
        let qs = queries.clone();
        handles.push(tokio::spawn(async move {
            let res = tokio::time::timeout(
                std::time::Duration::from_secs(7),
                query_single_jacred(&c, &base_url, &qs),
            )
            .await;
            let (ok, items) = res.unwrap_or((false, Vec::new()));
            (base_url, ok, items)
        }));
    }

    let mut found = Vec::new();
    let mut server_statuses = Vec::new();
    for h in handles {
        if let Ok((base_url, ok, items)) = h.await {
            let cnt = items.len();
            server_statuses.push((base_url, ok, cnt));
            found.extend(items);
        }
    }

    let mut seen = HashSet::new();
    found.retain(|item| seen.insert(item.magnet.clone()));

    let sort_title = if !custom.is_empty() { custom } else { title };
    found.sort_by(|a, b| {
        let ra = title_exact_rank(&a.title, sort_title, orig_title);
        let rb = title_exact_rank(&b.title, sort_title, orig_title);
        ra.cmp(&rb)
            .then_with(|| year_match_rank(&a.title, year).cmp(&year_match_rank(&b.title, year)))
            .then_with(|| {
                if media_type == "tv" {
                    season_match_rank(&a.title, season).cmp(&season_match_rank(&b.title, season))
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| b.seeders.cmp(&a.seeders))
            .then_with(|| b.peers.cmp(&a.peers))
    });
    found.truncate(200);
    crate::logger::log(&format!("JacRed search for '{sort_title}' -> {} torrents", found.len()));
    JacRedSearchResult {
        items: found,
        server_statuses,
    }
}

pub async fn search_torrents(
    client: &Client,
    cfg: &AppConfig,
    title: &str,
    orig_title: &str,
    year: &str,
    media_type: &str,
) -> Vec<TorrentItem> {
    search_torrents_with_opts(client, cfg, title, orig_title, year, media_type, 0, "all", "")
        .await
        .items
}
