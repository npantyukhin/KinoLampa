use crate::models::MediaCard;
use reqwest::Client;
use serde_json::{json, Value};

const CUB_BASES: [&str; 3] = ["https://cub.black", "https://cub.red", "https://cub.rip"];

pub async fn cub_signin(client: &Client, email: &str, password: &str) -> Result<String, String> {
    let payload = json!({
        "email": email.trim(),
        "password": password,
    });
    for base in CUB_BASES {
        let url = format!("{base}/api/users/signin");
        if let Ok(resp) = client.post(&url).json(&payload).send().await {
            if let Ok(val) = resp.json::<Value>().await {
                if let Some(token) = val.pointer("/user/token").and_then(|t| t.as_str()) {
                    if !token.is_empty() {
                        return Ok(token.to_string());
                    }
                }
                if let Some(msg) = val.get("text").and_then(|t| t.as_str()) {
                    return Err(msg.to_string());
                }
            }
        }
    }
    Err("Не удалось подключиться к CUB".to_string())
}

pub async fn cub_fetch_bookmarks(client: &Client, token: &str) -> Result<(Vec<MediaCard>, Vec<MediaCard>), String> {
    let tok = token.trim();
    if tok.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    for base in CUB_BASES {
        let url = format!("{base}/api/bookmarks/all?full=1");
        if let Ok(resp) = client.get(&url).header("token", tok).send().await {
            if resp.status().is_success() {
                if let Ok(val) = resp.json::<Value>().await {
                    let mut favs = Vec::new();
                    let mut hist = Vec::new();
                    if let Some(arr) = val.get("bookmarks").and_then(|b| b.as_array()) {
                        for item in arr {
                            let btype = item.get("type").and_then(|t| t.as_str()).unwrap_or("");
                            let data_val = item.get("data").and_then(|d| {
                                if let Some(s) = d.as_str() {
                                    serde_json::from_str::<Value>(s).ok()
                                } else {
                                    Some(d.clone())
                                }
                            });
                            if let Some(card_v) = data_val {
                                if let Some(card) = parse_cub_card(&card_v) {
                                    if btype == "history" {
                                        hist.push(card);
                                    } else if btype == "book" || btype == "like" || btype == "wath" {
                                        if !favs.iter().any(|c: &MediaCard| c.id == card.id && c.media_type == card.media_type) {
                                            favs.push(card);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    return Ok((favs, hist));
                }
            }
        }
    }
    Err("Не удалось получить закладки CUB".to_string())
}

fn parse_cub_card(v: &Value) -> Option<MediaCard> {
    let id = v.get("id")?.as_i64()?;
    let has_tv = v.get("number_of_seasons").is_some() || v.get("first_air_date").is_some();
    let media_type = if has_tv { "tv" } else { "movie" }.to_string();
    let title = v
        .get("title")
        .or_else(|| v.get("name"))
        .and_then(|x| x.as_str())
        .unwrap_or("Без названия")
        .to_string();
    let original_title = v
        .get("original_title")
        .or_else(|| v.get("original_name"))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let date = v
        .get("release_date")
        .or_else(|| v.get("first_air_date"))
        .and_then(|x| x.as_str())
        .unwrap_or("");
    let year = date.chars().take(4).collect::<String>();
    let poster_url = v
        .get("poster_path")
        .and_then(|p| p.as_str())
        .map(|p| {
            if p.starts_with("http") {
                p.to_string()
            } else {
                format!("https://image.tmdb.org/t/p/w500{p}")
            }
        })
        .unwrap_or_default();
    let backdrop_url = v
        .get("backdrop_path")
        .and_then(|p| p.as_str())
        .map(|p| {
            if p.starts_with("http") {
                p.to_string()
            } else {
                format!("https://image.tmdb.org/t/p/w1280{p}")
            }
        })
        .unwrap_or_default();

    Some(MediaCard {
        id,
        media_type,
        title,
        original_title,
        year,
        rating_tmdb: v.get("vote_average").and_then(|x| x.as_f64()).unwrap_or(0.0),
        rating_kp: None,
        poster_url,
        backdrop_url,
        overview: v.get("overview").and_then(|x| x.as_str()).unwrap_or("").to_string(),
    })
}

async fn cub_get_json(client: &Client, path: &str) -> Result<Value, String> {
    let mut last_err = "Не удалось подключиться к CUB".to_string();
    for base in CUB_BASES {
        let url = format!("{base}/api/{path}");
        match client.get(&url).send().await {
            Ok(resp) if resp.status().is_success() => match resp.json::<Value>().await {
                Ok(v) => return Ok(v),
                Err(e) => last_err = format!("JSON {url}: {e}"),
            },
            Ok(resp) => last_err = format!("HTTP {} {url}", resp.status()),
            Err(e) => last_err = format!("Net {url}: {e}"),
        }
    }
    Err(last_err)
}

pub async fn fetch_releases(client: &Client) -> Result<Vec<MediaCard>, String> {
    let val = cub_get_json(client, "relises/all").await?;
    let arr = val
        .get("relises")
        .or_else(|| val.get("results"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for item in arr {
        if let Some(mut c) = parse_cub_card(&item) {
            if !c.poster_url.is_empty() {
                c.media_type = "movie".to_string();
                out.push(c);
            }
        }
    }
    Ok(out)
}

pub async fn fetch_top_fire(client: &Client, media_type: &str) -> Result<Vec<MediaCard>, String> {
    let val = cub_get_json(client, &format!("top/fire/{media_type}")).await?;
    let arr = val
        .get("results")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for item in arr {
        if let Some(mut c) = parse_cub_card(&item) {
            if !c.poster_url.is_empty() {
                c.media_type = media_type.to_string();
                out.push(c);
            }
        }
    }
    Ok(out)
}

pub async fn fetch_collections(client: &Client) -> Result<Vec<MediaCard>, String> {
    let val = cub_get_json(client, "collections/list?page=1").await?;
    let arr = val
        .get("results")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for item in arr {
        let Some(id) = item.get("id").and_then(|x| x.as_i64()) else { continue };
        let title = item
            .get("title")
            .and_then(|x| x.as_str())
            .unwrap_or("Коллекция")
            .to_string();
        let count = item.get("items_count").and_then(|x| x.as_i64()).unwrap_or(0);
        let bd = item
            .get("backdrop_path")
            .and_then(|x| x.as_str())
            .unwrap_or("");
        let img_url = if bd.starts_with("http") {
            bd.to_string()
        } else if !bd.is_empty() {
            format!("https://image.tmdb.org/t/p/w500{bd}")
        } else {
            String::new()
        };
        out.push(MediaCard {
            id,
            media_type: "collection".to_string(),
            title,
            original_title: String::new(),
            year: if count > 0 { format!("{count} шт.") } else { String::new() },
            rating_tmdb: 0.0,
            rating_kp: None,
            poster_url: img_url.clone(),
            backdrop_url: img_url,
            overview: String::new(),
        });
    }
    Ok(out)
}

pub async fn fetch_collection_items(client: &Client, col_id: i64) -> Result<Vec<MediaCard>, String> {
    let val = cub_get_json(client, &format!("collections/view/{col_id}")).await?;
    let arr = val
        .get("results")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for item in arr {
        if let Some(c) = parse_cub_card(&item) {
            if !c.poster_url.is_empty() {
                out.push(c);
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Clone)]
pub struct CubDeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval: u64,
}

#[derive(Debug, Clone)]
pub enum CubPollResult {
    Pending,
    SlowDown(u64),
    Approved { token: String, email: String },
    Rejected(String),
}

pub async fn request_device_code(client: &Client) -> Result<CubDeviceCode, String> {
    let mut last_err = "Не удалось подключиться к CUB".to_string();
    for base in CUB_BASES {
        let url = format!("{base}/api/device/code");
        match client.post(&url).send().await {
            Ok(resp) => {
                if let Ok(val) = resp.json::<Value>().await {
                    if val.get("secuses").and_then(|v| v.as_bool()) == Some(true) {
                        let device_code = val.get("device_code").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let user_code = val.get("user_code").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let verification_uri = val
                            .get("verification_uri")
                            .and_then(|v| v.as_str())
                            .unwrap_or("https://cub.black/activate")
                            .to_string();
                        let interval = val.get("interval").and_then(|v| v.as_u64()).unwrap_or(5).max(3);
                        if !device_code.is_empty() && !user_code.is_empty() {
                            return Ok(CubDeviceCode {
                                device_code,
                                user_code,
                                verification_uri,
                                interval,
                            });
                        }
                    }
                    if let Some(msg) = val.get("text").and_then(|v| v.as_str()) {
                        last_err = msg.to_string();
                    }
                }
            }
            Err(e) => last_err = format!("Ошибка сети: {e}"),
        }
    }
    Err(last_err)
}

pub async fn poll_device_token(client: &Client, device_code: &str) -> Result<CubPollResult, String> {
    let payload = json!({ "device_code": device_code });
    for base in CUB_BASES {
        let url = format!("{base}/api/device/token");
        if let Ok(resp) = client.post(&url).json(&payload).send().await {
            if let Ok(val) = resp.json::<Value>().await {
                let status = val.get("status").and_then(|v| v.as_str()).unwrap_or("");
                if status == "pending" {
                    return Ok(CubPollResult::Pending);
                }
                if status == "slow_down" {
                    let iv = val.get("interval").and_then(|v| v.as_u64()).unwrap_or(8);
                    return Ok(CubPollResult::SlowDown(iv));
                }
                if status == "approved" {
                    let token = val.get("token").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let email = val.get("email").and_then(|v| v.as_str()).unwrap_or("CUB").to_string();
                    if !token.is_empty() {
                        return Ok(CubPollResult::Approved { token, email });
                    }
                }
                let code = val.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
                if code == 803 {
                    return Ok(CubPollResult::Rejected("Вход отклонён пользователем".to_string()));
                }
                if code == 804 {
                    return Ok(CubPollResult::Rejected("Код истёк, запросите новый".to_string()));
                }
            }
        }
    }
    Ok(CubPollResult::Pending)
}

async fn cub_get_authed_json(client: &Client, token: &str, path: &str) -> Result<Value, String> {
    let tok = token.trim();
    if tok.is_empty() {
        return Err("Подключите аккаунт CUB в Настройках".to_string());
    }
    let mut last_err = "Не удалось подключиться к CUB".to_string();
    for base in CUB_BASES {
        let url = format!("{base}/api/{path}");
        match client.get(&url).header("token", tok).send().await {
            Ok(resp) => {
                let st = resp.status();
                if let Ok(val) = resp.json::<Value>().await {
                    let code = val.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
                    if code == 600 {
                        return Err("Превышена квота AI-запросов CUB".to_string());
                    }
                    if code == 347 {
                        return Err("AI не смог подобрать фильмы, попробуйте другой запрос".to_string());
                    }
                    if code == 345 {
                        return Err("Запрос слишком длинный (до 100 символов)".to_string());
                    }
                    if st.is_success() {
                        return Ok(val);
                    }
                    if let Some(msg) = val.get("text").and_then(|v| v.as_str()) {
                        last_err = msg.to_string();
                    } else {
                        last_err = format!("HTTP {st}");
                    }
                } else {
                    last_err = format!("HTTP {st}");
                }
            }
            Err(e) => last_err = format!("Ошибка сети: {e}"),
        }
    }
    Err(last_err)
}

pub async fn ai_search(client: &Client, token: &str, query: &str) -> Result<Vec<MediaCard>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let encoded = urlencoding::encode(q);
    let val = cub_get_authed_json(client, token, &format!("ai/search/{encoded}")).await?;
    let arr = val
        .get("results")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for item in arr {
        if let Some(mut c) = parse_cub_card(&item) {
            if let Some(mt) = item.get("media_type").and_then(|v| v.as_str()) {
                if mt == "movie" || mt == "tv" {
                    c.media_type = mt.to_string();
                }
            }
            if !c.poster_url.is_empty() {
                out.push(c);
            }
        }
    }
    Ok(out)
}

pub async fn ai_recommend(
    client: &Client,
    token: &str,
    id: i64,
    media_type: &str,
) -> Result<Vec<MediaCard>, String> {
    let mtype = if media_type == "tv" { "tv" } else { "movie" };
    let val = cub_get_authed_json(client, token, &format!("ai/generate/recommend/{id}/{mtype}")).await?;
    let arr = val
        .get("results")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for item in arr {
        if let Some(mut c) = parse_cub_card(&item) {
            if let Some(mt) = item.get("media_type").and_then(|v| v.as_str()) {
                if mt == "movie" || mt == "tv" {
                    c.media_type = mt.to_string();
                }
            } else {
                c.media_type = mtype.to_string();
            }
            if !c.poster_url.is_empty() {
                out.push(c);
            }
        }
    }
    Ok(out)
}
