use crate::models::MediaCard;
use reqwest::Client;
use serde_json::{json, Value};
use std::collections::HashMap;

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

#[derive(Debug, Clone, Default)]
pub struct CubBookmarks {
    pub favs: Vec<MediaCard>,
    pub wath: Vec<MediaCard>,
    pub hist: Vec<MediaCard>,
    pub id_map: HashMap<(String, i64), Vec<i64>>,
}

pub async fn cub_fetch_bookmarks(
    client: &Client,
    token: &str,
    profile_id: Option<i64>,
) -> Result<CubBookmarks, String> {
    let tok = token.trim();
    if tok.is_empty() {
        return Ok(CubBookmarks::default());
    }
    for base in CUB_BASES {
        let url = format!("{base}/api/bookmarks/all?full=1");
        let mut req = client.get(&url).header("token", tok);
        if let Some(pid) = profile_id.filter(|&id| id > 0) {
            req = req.header("profile", pid.to_string());
        }
        if let Ok(resp) = req.send().await {
            if resp.status().is_success() {
                if let Ok(val) = resp.json::<Value>().await {
                    let mut out = CubBookmarks::default();
                    if let Some(arr) = val.get("bookmarks").and_then(|b| b.as_array()) {
                        let mut sorted: Vec<&Value> = arr.iter().collect();
                        sorted.sort_by(|a, b| {
                            let ta = a.get("time").and_then(|v| v.as_i64()).unwrap_or(0);
                            let tb = b.get("time").and_then(|v| v.as_i64()).unwrap_or(0);
                            let ia = a.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                            let ib = b.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                            tb.cmp(&ta).then_with(|| ib.cmp(&ia))
                        });
                        for item in sorted {
                            let bid = item.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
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
                                    if btype == "history" || btype == "viewed" || btype == "continued" {
                                        if bid > 0 {
                                            out.id_map.entry(("history".to_string(), card.id)).or_default().push(bid);
                                        }
                                        if !out.hist.iter().any(|c: &MediaCard| c.id == card.id && c.media_type == card.media_type) {
                                            out.hist.push(card);
                                        }
                                    } else if btype == "wath" {
                                        if bid > 0 {
                                            out.id_map.entry(("wath".to_string(), card.id)).or_default().push(bid);
                                        }
                                        if !out.wath.iter().any(|c: &MediaCard| c.id == card.id && c.media_type == card.media_type) {
                                            out.wath.push(card);
                                        }
                                    } else if btype == "book" || btype == "like" || btype == "scheduled" {
                                        if bid > 0 {
                                            out.id_map.entry(("book".to_string(), card.id)).or_default().push(bid);
                                        }
                                        if !out.favs.iter().any(|c: &MediaCard| c.id == card.id && c.media_type == card.media_type) {
                                            out.favs.push(card);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    return Ok(out);
                }
            }
        }
    }
    Err("Не удалось получить закладки CUB".to_string())
}

pub async fn cub_add_bookmark(
    client: &Client,
    token: &str,
    profile_id: Option<i64>,
    btype: &str,
    card: &MediaCard,
) -> Result<i64, String> {
    let tok = token.trim();
    if tok.is_empty() {
        return Ok(0);
    }
    let poster_path = card
        .poster_url
        .strip_prefix("https://image.tmdb.org/t/p/w500")
        .or_else(|| card.poster_url.strip_prefix("https://image.tmdb.org/t/p/w342"))
        .unwrap_or(&card.poster_url);
    let date_val = if card.year.is_empty() {
        String::new()
    } else {
        format!("{}-01-01", card.year)
    };
    let mut data_obj = json!({
        "id": card.id,
        "poster_path": poster_path,
        "overview": card.overview,
        "vote_average": card.rating_tmdb,
        "source": "tmdb",
    });
    if card.media_type == "tv" {
        data_obj["name"] = json!(card.title);
        data_obj["original_name"] = json!(card.original_title);
        data_obj["first_air_date"] = json!(date_val);
        data_obj["number_of_seasons"] = json!(1);
    } else {
        data_obj["title"] = json!(card.title);
        data_obj["original_title"] = json!(card.original_title);
        data_obj["release_date"] = json!(date_val);
    }
    let data_str = data_obj.to_string();
    let cid_str = card.id.to_string();

    for base in CUB_BASES {
        let url = format!("{base}/api/bookmarks/add");
        let mut req = client
            .post(&url)
            .header("token", tok)
            .form(&[("type", btype), ("card_id", &cid_str), ("data", &data_str)]);
        if let Some(pid) = profile_id.filter(|&id| id > 0) {
            req = req.header("profile", pid.to_string());
        }
        if let Ok(resp) = req.send().await {
            if resp.status().is_success() {
                if let Ok(val) = resp.json::<Value>().await {
                    if val.get("error").and_then(|v| v.as_bool()) == Some(true) {
                        let msg = val.get("text").and_then(|v| v.as_str()).unwrap_or("Ошибка CUB");
                        return Err(msg.to_string());
                    }
                    let bid = val.pointer("/bookmark/id").and_then(|v| v.as_i64()).unwrap_or(0);
                    return Ok(bid);
                }
                return Ok(0);
            }
        }
    }
    Err("Не удалось отправить закладку в CUB".to_string())
}

pub async fn cub_remove_bookmark(
    client: &Client,
    token: &str,
    profile_id: Option<i64>,
    btype: &str,
    card_id: i64,
    known_ids: Vec<i64>,
) -> Result<(), String> {
    let tok = token.trim();
    if tok.is_empty() {
        return Ok(());
    }
    let mut ids_to_remove = known_ids;
    if ids_to_remove.is_empty() {
        if let Ok(bm) = cub_fetch_bookmarks(client, tok, profile_id).await {
            if let Some(found) = bm.id_map.get(&(btype.to_string(), card_id)) {
                ids_to_remove = found.clone();
            }
        }
    }
    if ids_to_remove.is_empty() {
        return Ok(());
    }
    for bid in ids_to_remove {
        let bid_str = bid.to_string();
        for base in CUB_BASES {
            let url = format!("{base}/api/bookmarks/remove");
            let mut req = client.post(&url).header("token", tok).form(&[
                ("type", btype),
                ("id", &bid_str),
                ("method", "id"),
            ]);
            if let Some(pid) = profile_id.filter(|&id| id > 0) {
                req = req.header("profile", pid.to_string());
            }
            if let Ok(resp) = req.send().await {
                if resp.status().is_success() {
                    break;
                }
            }
        }
    }
    Ok(())
}

fn parse_cub_card(v: &Value) -> Option<MediaCard> {
    let id = v.get("id")?.as_i64()?;
    let seasons_count = v.get("number_of_seasons").and_then(|x| x.as_i64()).unwrap_or(0);
    let has_first_air = v
        .get("first_air_date")
        .and_then(|x| x.as_str())
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    let has_tv = seasons_count > 0 || has_first_air;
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
        .and_then(|x| {
            x.as_str()
                .map(|s| s.to_string())
                .or_else(|| x.as_i64().map(|n| n.to_string()))
        })
        .unwrap_or_default();
    let year = date.chars().take(4).collect::<String>();
    let poster_url = v
        .get("poster_path")
        .and_then(|p| p.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| v.get("img").and_then(|p| p.as_str()).filter(|s| !s.is_empty()))
        .map(|p| {
            if p.starts_with("http") {
                p.to_string()
            } else {
                format!("https://image.tmdb.org/t/p/w500{p}")
            }
        })
        .unwrap_or_default();
    let mut backdrop_url = v
        .get("backdrop_path")
        .and_then(|p| p.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            v.get("background_image")
                .and_then(|p| p.as_str())
                .filter(|s| !s.is_empty())
        })
        .map(|p| {
            if p.starts_with("http") {
                p.to_string()
            } else {
                format!("https://image.tmdb.org/t/p/w1280{p}")
            }
        })
        .unwrap_or_default();
    let poster_name = poster_url.rsplit('/').next().unwrap_or("");
    let backdrop_name = backdrop_url.rsplit('/').next().unwrap_or("");
    if backdrop_url == poster_url || (!poster_name.is_empty() && poster_name == backdrop_name) {
        backdrop_url.clear();
    }

    let source = v
        .get("source")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .trim()
        .to_lowercase();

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
        source,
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

pub async fn fetch_top_fire(client: &Client, media_type: &str, page: u32) -> Result<Vec<MediaCard>, String> {
    let p = page.max(1);
    let val = cub_get_json(client, &format!("top/fire/{media_type}?page={p}")).await?;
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

pub async fn fetch_collections(client: &Client, page: u32) -> Result<Vec<MediaCard>, String> {
    let p = page.max(1);
    let val = cub_get_json(client, &format!("collections/list?page={p}&category=all")).await?;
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
            source: "cub".to_string(),
        });
    }
    Ok(out)
}

pub async fn fetch_collection_items(client: &Client, col_id: i64, page: u32) -> Result<Vec<MediaCard>, String> {
    let p = page.max(1);
    let val = cub_get_json(client, &format!("collections/view/{col_id}?page={p}")).await?;
    let arr = val
        .get("results")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for item in arr {
        if let Some(c) = parse_cub_card(&item) {
            out.push(c);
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
        match client
            .get(&url)
            .header("token", tok)
            .timeout(std::time::Duration::from_secs(35))
            .send()
            .await
        {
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

#[derive(Debug, Clone)]
pub struct CubProfile {
    pub id: i64,
    pub name: String,
    pub icon: String,
    pub main: bool,
}

pub async fn fetch_profiles(client: &Client, token: &str) -> Result<Vec<CubProfile>, String> {
    let val = cub_get_authed_json(client, token, "profiles/all").await?;
    let arr = val
        .get("profiles")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for p in arr {
        let id = p.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        if id == 0 {
            continue;
        }
        let name = p
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Профиль")
            .to_string();
        let icon = p
            .get("icon")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let main = p
            .get("main")
            .and_then(|v| v.as_bool().or_else(|| v.as_i64().map(|n| n != 0)))
            .unwrap_or(false);
        out.push(CubProfile { id, name, icon, main });
    }
    Ok(out)
}

pub async fn fetch_active_profile_id(client: &Client, token: &str) -> Result<i64, String> {
    let val = cub_get_authed_json(client, token, "users/get").await?;
    Ok(val
        .pointer("/user/profile")
        .and_then(|v| v.as_i64())
        .unwrap_or(0))
}

pub async fn set_active_profile(client: &Client, token: &str, profile_id: i64) -> Result<(), String> {
    let tok = token.trim();
    if tok.is_empty() {
        return Err("Подключите аккаунт CUB в Настройках".to_string());
    }
    let mut last_err = "Не удалось подключиться к CUB".to_string();
    for base in CUB_BASES {
        let url = format!("{base}/api/profiles/active");
        match client
            .post(&url)
            .header("token", tok)
            .form(&[("id", profile_id)])
            .send()
            .await
        {
            Ok(resp) => {
                let st = resp.status();
                if st.is_success() {
                    return Ok(());
                }
                if let Ok(val) = resp.json::<Value>().await {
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
