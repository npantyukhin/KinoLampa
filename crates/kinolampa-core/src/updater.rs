use serde::Deserialize;
use std::path::Path;

const RELEASES_LATEST_URL: &str = "https://api.github.com/repos/npantyukhin/KinoLampa/releases/latest";
const RELEASES_WEB_LATEST_URL: &str = "https://github.com/npantyukhin/KinoLampa/releases/latest";
const RELEASES_DL_PREFIX: &str = "/npantyukhin/KinoLampa/releases/download/";
const DEV_NEWS_URL: &str = "https://gist.githubusercontent.com/npantyukhin/a1603ec36b6c1370b83e98ba88e55f34/raw/news.json";

#[derive(Debug, Clone, Deserialize)]
pub struct DevNewsItem {
    pub id: String,
    #[serde(default)]
    pub date: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
}

pub async fn fetch_dev_news(client: &reqwest::Client) -> Vec<DevNewsItem> {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let url = format!("{DEV_NEWS_URL}?t={ts}");
    let Ok(resp) = client
        .get(&url)
        .header("User-Agent", "Kinolampa-Updater")
        .header("Cache-Control", "no-cache")
        .send()
        .await
    else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    resp.json::<Vec<DevNewsItem>>().await.unwrap_or_default()
}

#[derive(Debug, Clone)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    pub size: u64,
}

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag: String,
    pub notes: String,
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

fn parse_version(raw: &str) -> (u64, u64, u64, u8, u64) {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let (core, pre) = match trimmed.split_once('-') {
        Some((c, p)) => (c, p),
        None => (trimmed, ""),
    };
    let mut nums = core.split('.').map(|s| s.parse::<u64>().unwrap_or(0));
    let maj = nums.next().unwrap_or(0);
    let min = nums.next().unwrap_or(0);
    let pat = nums.next().unwrap_or(0);

    if pre.is_empty() {
        return (maj, min, pat, 3, 0);
    }
    let pre_low = pre.to_ascii_lowercase();
    let rank = if pre_low.starts_with("beta") {
        2
    } else if pre_low.starts_with("alpha") {
        1
    } else {
        0
    };
    let pre_num = pre_low
        .split('.')
        .find_map(|part| part.parse::<u64>().ok())
        .or_else(|| {
            let digits: String = pre_low.chars().skip_while(|c| !c.is_ascii_digit()).collect();
            if digits.is_empty() { None } else { digits.parse::<u64>().ok() }
        })
        .unwrap_or(0);
    (maj, min, pat, rank, pre_num)
}

/// Returns true if `latest` is strictly newer than `current`.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    parse_version(latest) > parse_version(current)
}

fn extract_release_notes_from_html(page_html: &str) -> String {
    let marker = "markdown-body my-3\">";
    let Some(start_idx) = page_html.find(marker) else {
        return String::new();
    };
    let rest = &page_html[start_idx + marker.len()..];
    // Find the closing </div> of markdown-body (tracking nested <div>)
    let mut depth = 1usize;
    let mut end_idx = rest.len();
    let mut pos = 0usize;
    while pos < rest.len() {
        let next_open = rest[pos..].find("<div");
        let next_close = rest[pos..].find("</div>");
        match (next_open, next_close) {
            (Some(o), Some(c)) if o < c => {
                depth += 1;
                pos += o + 4;
            }
            (_, Some(c)) => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    end_idx = pos + c;
                    break;
                }
                pos += c + 6;
            }
            _ => break,
        }
    }

    let raw = &rest[..end_idx]
        .replace("<li>", "\n• ")
        .replace("</li>", "")
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("</p>", "\n")
        .replace("</h3>", "\n")
        .replace("</h2>", "\n")
        .replace("</h1>", "\n");

    let mut plain = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => plain.push(ch),
            _ => {}
        }
    }

    let decoded = plain
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ");

    decoded
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

async fn fetch_latest_release_web(client: &reqwest::Client) -> Result<ReleaseInfo, String> {
    let resp = client
        .get(RELEASES_WEB_LATEST_URL)
        .header("User-Agent", "Kinolampa-Updater")
        .send()
        .await
        .map_err(|e| format!("Ошибка сети: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("GitHub HTTP {}", resp.status()));
    }

    let final_url = resp.url().as_str().to_string();
    let tag = final_url
        .split("/releases/tag/")
        .nth(1)
        .map(|s| s.split(['?', '#']).next().unwrap_or(s).trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Не удалось определить тег последнего релиза".to_string())?;

    let page_html = resp.text().await.unwrap_or_default();
    let notes = extract_release_notes_from_html(&page_html);

    let expanded_url = format!("https://github.com/npantyukhin/KinoLampa/releases/expanded_assets/{tag}");
    let exp_resp = client
        .get(&expanded_url)
        .header("User-Agent", "Kinolampa-Updater")
        .send()
        .await
        .map_err(|e| format!("Ошибка сети: {e}"))?;

    let html = if exp_resp.status().is_success() {
        exp_resp.text().await.unwrap_or_default()
    } else {
        page_html
    };

    let mut assets = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for part in html.split(RELEASES_DL_PREFIX).skip(1) {
        let rel = part
            .split(['"', '\'', '<', '>', ' ', '\n', '\r'])
            .next()
            .unwrap_or("");
        if rel.is_empty() {
            continue;
        }
        let Some((_, filename)) = rel.rsplit_once('/') else {
            continue;
        };
        if filename.is_empty() || !seen.insert(rel.to_string()) {
            continue;
        }
        assets.push(ReleaseAsset {
            name: filename.to_string(),
            download_url: format!("https://github.com{RELEASES_DL_PREFIX}{rel}"),
            size: 0,
        });
    }

    let version = tag.trim().trim_start_matches(['v', 'V']).to_string();
    Ok(ReleaseInfo {
        version,
        tag,
        notes,
        assets,
    })
}

pub async fn fetch_latest_release(client: &reqwest::Client) -> Result<ReleaseInfo, String> {
    if let Ok(resp) = client
        .get(RELEASES_LATEST_URL)
        .header("User-Agent", "Kinolampa-Updater")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(gh) = resp.json::<GhRelease>().await {
                let version = gh.tag_name.trim().trim_start_matches(['v', 'V']).to_string();
                let assets = gh
                    .assets
                    .into_iter()
                    .map(|a| ReleaseAsset {
                        name: a.name,
                        download_url: a.browser_download_url,
                        size: a.size,
                    })
                    .collect();

                return Ok(ReleaseInfo {
                    version,
                    tag: gh.tag_name,
                    notes: gh.body,
                    assets,
                });
            }
        }
    }

    fetch_latest_release_web(client).await
}

pub fn pick_windows_asset(release: &ReleaseInfo) -> Option<&ReleaseAsset> {
    release
        .assets
        .iter()
        .filter(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
        .max_by_key(|a| {
            let n = a.name.to_ascii_lowercase();
            if n.contains("setup") {
                3
            } else if n.contains("kinolampa") {
                2
            } else {
                1
            }
        })
}

pub fn pick_android_asset<'a>(release: &'a ReleaseInfo, arch: &str) -> Option<&'a ReleaseAsset> {
    release
        .assets
        .iter()
        .filter(|a| a.name.to_ascii_lowercase().ends_with(".apk"))
        .max_by_key(|a| {
            let n = a.name.to_ascii_lowercase();
            if arch == "aarch64" && (n.contains("arm64") || n.contains("v8a") || n.contains("64")) {
                4
            } else if arch == "arm" && (n.contains("armv7") || n.contains("armeabi") || n.contains("32")) {
                4
            } else if n.contains("universal") {
                3
            } else if !n.contains("arm64") && !n.contains("armv7") && !n.contains("armeabi") {
                2
            } else {
                1
            }
        })
}

pub async fn download_asset(client: &reqwest::Client, url: &str, dest: &Path) -> Result<(), String> {
    download_asset_with_progress(client, url, dest, |_, _| {}).await
}

pub async fn download_asset_with_progress<F>(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u64, Option<u64>),
{
    use std::io::Write;

    if let Some(parent) = dest.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let dl_client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(15))
        .read_timeout(std::time::Duration::from_secs(30))
        .build()
        .unwrap_or_else(|_| client.clone());

    let mut resp = dl_client
        .get(url)
        .header("User-Agent", "Kinolampa-Updater")
        .send()
        .await
        .map_err(|e| format!("Ошибка загрузки: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("HTTP {} при скачивании обновления", resp.status()));
    }

    let total = resp.content_length();
    let file = std::fs::File::create(dest)
        .map_err(|e| format!("Ошибка создания {}: {e}", dest.display()))?;
    let mut writer = std::io::BufWriter::new(file);
    let mut downloaded: u64 = 0;
    let mut last_report = std::time::Instant::now();
    on_progress(0, total);

    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Ошибка чтения файла: {e}"))?
    {
        writer
            .write_all(&chunk)
            .map_err(|e| format!("Ошибка записи {}: {e}", dest.display()))?;
        downloaded += chunk.len() as u64;
        if last_report.elapsed() >= std::time::Duration::from_millis(120) {
            last_report = std::time::Instant::now();
            on_progress(downloaded, total);
        }
    }
    writer
        .flush()
        .map_err(|e| format!("Ошибка сохранения {}: {e}", dest.display()))?;
    on_progress(downloaded, total);
    Ok(())
}
