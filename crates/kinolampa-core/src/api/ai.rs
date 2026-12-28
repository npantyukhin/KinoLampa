use crate::api::tmdb;
use crate::config::AppConfig;
use crate::models::MediaCard;
use reqwest::Client;
use serde::Deserialize;
use std::collections::HashSet;

const BOT_BASE: &str = "https://kinolampa-bot.npantyukhin.workers.dev";

#[derive(Debug, Deserialize)]
struct BotAiResponse {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    items: Vec<BotAiItem>,
    #[serde(default)]
    error: String,
}

#[derive(Debug, Deserialize)]
struct BotAiItem {
    #[serde(default)]
    title: String,
    #[serde(default)]
    original_title: String,
    #[serde(default)]
    year: Option<i64>,
    #[serde(default, rename = "type")]
    media_type: String,
}

fn bot_http1_client() -> Client {
    Client::builder()
        .http1_only()
        .timeout(std::time::Duration::from_secs(25))
        .user_agent("Kinolampa-AI/1.0")
        .build()
        .unwrap_or_else(|_| Client::new())
}

async fn resolve_ai_items_in_tmdb(
    tmdb_client: &Client,
    cfg: &AppConfig,
    items: Vec<BotAiItem>,
    exclude: Option<&HashSet<(String, i64)>>,
) -> Vec<MediaCard> {
    let mut handles = Vec::new();
    for item in items.into_iter().take(15) {
        let c = tmdb_client.clone();
        let cfg_c = cfg.clone();
        handles.push(tokio::spawn(async move {
            let q = if !item.original_title.trim().is_empty() {
                item.original_title.trim().to_string()
            } else {
                item.title.trim().to_string()
            };
            if q.is_empty() {
                return None;
            }
            let res = tmdb::search_multi(&c, &cfg_c, &q, 1).await.ok()?;
            let want_type = if item.media_type == "tv" { "tv" } else { "movie" };
            let want_year = item.year.map(|y| y.to_string()).unwrap_or_default();
            let picked = res
                .iter()
                .find(|m| {
                    !m.poster_url.is_empty()
                        && m.media_type == want_type
                        && (want_year.is_empty() || m.year == want_year)
                })
                .or_else(|| res.iter().find(|m| !m.poster_url.is_empty() && m.media_type == want_type))
                .or_else(|| res.iter().find(|m| !m.poster_url.is_empty()))?;
            Some(picked.clone())
        }));
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for h in handles {
        if let Ok(Some(card)) = h.await {
            let key = (card.media_type.clone(), card.id);
            if let Some(ex) = exclude {
                if ex.contains(&key) {
                    continue;
                }
            }
            if seen.insert(key) {
                out.push(card);
            }
        }
    }
    out
}

pub async fn ai_search_bot(
    tmdb_client: &Client,
    cfg: &AppConfig,
    query: &str,
) -> Result<Vec<MediaCard>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let http1 = bot_http1_client();
    let body = serde_json::json!({
        "query": q,
        "limit": 12
    });
    let resp = http1
        .post(format!("{BOT_BASE}/ai/search"))
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Ошибка сети AI: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("AI-сервер вернул HTTP {}", resp.status()));
    }
    let parsed: BotAiResponse = resp
        .json()
        .await
        .map_err(|e| format!("Ошибка разбора ответа AI: {e}"))?;
    if !parsed.ok {
        let msg = if parsed.error.is_empty() { "unknown" } else { &parsed.error };
        return Err(format!("AI-поиск: {msg}"));
    }
    Ok(resolve_ai_items_in_tmdb(tmdb_client, cfg, parsed.items, None).await)
}

pub async fn ai_recommend_pool(
    tmdb_client: &Client,
    cfg: &AppConfig,
    seeds: &[String],
    exclude_titles: &[String],
    exclude_ids: &HashSet<(String, i64)>,
) -> Vec<MediaCard> {
    if seeds.is_empty() {
        return Vec::new();
    }
    let http1 = bot_http1_client();
    let body = serde_json::json!({
        "seeds": seeds,
        "exclude": exclude_titles,
        "limit": 8
    });
    let Ok(resp) = http1
        .post(format!("{BOT_BASE}/ai/recommend"))
        .json(&body)
        .send()
        .await
    else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(parsed) = resp.json::<BotAiResponse>().await else {
        return Vec::new();
    };
    if !parsed.ok || parsed.items.is_empty() {
        return Vec::new();
    }
    resolve_ai_items_in_tmdb(tmdb_client, cfg, parsed.items, Some(exclude_ids)).await
}

pub async fn ai_recommend_bot(
    tmdb_client: &Client,
    cfg: &AppConfig,
    seeds: &[String],
    exclude_titles: &[String],
    exclude_ids: &HashSet<(String, i64)>,
) -> Option<MediaCard> {
    let cards = ai_recommend_pool(tmdb_client, cfg, seeds, exclude_titles, exclude_ids).await;
    if cards.is_empty() {
        return None;
    }
    let top_n = cards.len().min(5);
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as usize)
        .unwrap_or(0);
    Some(cards[seed % top_n].clone())
}
