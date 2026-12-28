use crate::config::AppConfig;
use crate::models::MediaCard;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct KpDetails {
    pub kp_id: i64,
    pub rating_kp: Option<f64>,
    pub vote_count: Option<i64>,
    pub age_limit: String,
    pub countries: String,
    pub slogan: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct KpAward {
    pub name: String,
    pub win: bool,
    pub year: i32,
    pub nomination: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct KpFact {
    pub text: String,
    pub kind: String, // "FACT" | "BLOOPER"
    pub spoiler: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct KpImage {
    pub image_url: String,
    pub preview_url: String,
    pub kind: String, // "STILL" | "POSTER"
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct KpSequel {
    pub kp_id: i64,
    pub title: String,
    pub poster_url: String,
    pub relation: String, // "SEQUEL" | "PREQUEL" | "SIMILAR"
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct KpExtras {
    pub awards: Vec<KpAward>,
    pub wins_count: i32,
    pub noms_count: i32,
    pub facts: Vec<KpFact>,
    pub images: Vec<KpImage>,
    pub sequels: Vec<KpSequel>,
}

static KP_DETAILS_CACHE: LazyLock<Mutex<HashMap<String, KpDetails>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static KP_EXTRAS_CACHE: LazyLock<Mutex<HashMap<i64, KpExtras>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static KP_TOP_CACHE: LazyLock<Mutex<HashMap<String, Vec<MediaCard>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn format_age_limit(raw: Option<&str>) -> String {
    let Some(s) = raw else { return String::new() };
    if let Some(rest) = s.strip_prefix("age") {
        if !rest.is_empty() {
            return format!("{rest}+");
        }
    }
    String::new()
}

pub async fn fetch_kp_details(
    client: &Client,
    cfg: &AppConfig,
    imdb_id: &str,
    title: &str,
    year: &str,
) -> Option<KpDetails> {
    let key = cfg.kinopoisk_api_key.trim();
    if key.is_empty() {
        return None;
    }

    let cache_key = format!("{imdb_id}|{title}|{year}");
    if let Ok(c) = KP_DETAILS_CACHE.lock() {
        if let Some(hit) = c.get(&cache_key) {
            return Some(hit.clone());
        }
    }

    let mut kp_id: Option<i64> = None;

    if !imdb_id.is_empty() {
        let url = format!(
            "https://kinopoiskapiunofficial.tech/api/v2.2/films?imdbId={}",
            urlencoding::encode(imdb_id)
        );
        if let Ok(resp) = client.get(&url).header("X-API-KEY", key).send().await {
            if resp.status().is_success() {
                if let Ok(val) = resp.json::<Value>().await {
                    if let Some(id) = val.pointer("/items/0/kinopoiskId").and_then(|v| v.as_i64()) {
                        kp_id = Some(id);
                    }
                }
            }
        }
    }

    if kp_id.is_none() && !title.is_empty() {
        let url = format!(
            "https://kinopoiskapiunofficial.tech/api/v2.1/films/search-by-keyword?keyword={}&page=1",
            urlencoding::encode(title)
        );
        if let Ok(resp) = client.get(&url).header("X-API-KEY", key).send().await {
            if resp.status().is_success() {
                if let Ok(val) = resp.json::<Value>().await {
                    if let Some(arr) = val.get("films").and_then(|f| f.as_array()) {
                        for item in arr {
                            let item_year = item.get("year").and_then(|y| y.as_str()).unwrap_or("");
                            if year.is_empty() || item_year == year {
                                if let Some(id) = item.get("filmId").and_then(|v| v.as_i64()) {
                                    kp_id = Some(id);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let id = kp_id?;
    let detail_url = format!("https://kinopoiskapiunofficial.tech/api/v2.2/films/{id}");
    let resp = client.get(&detail_url).header("X-API-KEY", key).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let v = resp.json::<Value>().await.ok()?;

    let rating_kp = v.get("ratingKinopoisk").and_then(|x| x.as_f64()).filter(|&r| r > 0.0);
    let vote_count = v.get("ratingKinopoiskVoteCount").and_then(|x| x.as_i64()).filter(|&n| n > 0);
    let age_limit = format_age_limit(v.get("ratingAgeLimits").and_then(|x| x.as_str()));
    let countries = v
        .get("countries")
        .and_then(|c| c.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.get("country").and_then(|s| s.as_str()))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let slogan = v
        .get("slogan")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();

    let det = KpDetails {
        kp_id: id,
        rating_kp,
        vote_count,
        age_limit,
        countries,
        slogan,
    };

    if let Ok(mut c) = KP_DETAILS_CACHE.lock() {
        c.insert(cache_key, det.clone());
    }
    crate::logger::log(&format!("KP details loaded for kp_id={id}: rating={rating_kp:?}"));
    Some(det)
}

#[allow(dead_code)]
pub async fn fetch_kp_similars(client: &Client, cfg: &AppConfig, kp_id: i64, media_type: &str) -> Vec<MediaCard> {
    let key = cfg.kinopoisk_api_key.trim();
    if key.is_empty() || kp_id <= 0 {
        return Vec::new();
    }
    let url = format!("https://kinopoiskapiunofficial.tech/api/v2.2/films/{kp_id}/similars");
    let Ok(resp) = client.get(&url).header("X-API-KEY", key).send().await else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(val) = resp.json::<Value>().await else {
        return Vec::new();
    };
    let Some(arr) = val.get("items").and_then(|i| i.as_array()) else {
        return Vec::new();
    };

    arr.iter()
        .take(12)
        .filter_map(|v| {
            let id = v.get("filmId").and_then(|x| x.as_i64())?;
            let title = v
                .get("nameRu")
                .or_else(|| v.get("nameEn"))
                .or_else(|| v.get("nameOriginal"))
                .and_then(|x| x.as_str())?
                .to_string();
            let orig = v
                .get("nameEn")
                .or_else(|| v.get("nameOriginal"))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let poster = v
                .get("posterUrlPreview")
                .or_else(|| v.get("posterUrl"))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            Some(MediaCard {
                id: -id, // negative ID marks a KP item to resolve to TMDB on click
                media_type: media_type.to_string(),
                title,
                original_title: orig,
                year: String::new(),
                rating_tmdb: 0.0,
                rating_kp: None,
                poster_url: poster,
                backdrop_url: String::new(),
                overview: String::new(),
                source: "kp".to_string(),
            })
        })
        .collect()
}

pub async fn fetch_kp_top250(client: &Client, cfg: &AppConfig, media_type: &str, page: u32) -> Result<Vec<MediaCard>, String> {
    let key = cfg.kinopoisk_api_key.trim();
    if key.is_empty() {
        return Err("Добавьте ключ Кинопоиска в Настройках".to_string());
    }

    let col_type = if media_type == "tv" {
        "TOP_250_TV_SHOWS"
    } else {
        "TOP_250_MOVIES"
    };
    let cache_key = format!("{col_type}:{page}");

    if let Ok(c) = KP_TOP_CACHE.lock() {
        if let Some(hit) = c.get(&cache_key) {
            return Ok(hit.clone());
        }
    }

    let url = format!("https://kinopoiskapiunofficial.tech/api/v2.2/films/collections?type={col_type}&page={page}");
    let resp = client
        .get(&url)
        .header("X-API-KEY", key)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("Кинопоиск HTTP {}", resp.status()));
    }
    let val = resp.json::<Value>().await.map_err(|e| e.to_string())?;
    let arr = val
        .get("items")
        .and_then(|i| i.as_array())
        .cloned()
        .unwrap_or_default();

    let cards: Vec<MediaCard> = arr
        .iter()
        .filter_map(|v| {
            let id = v.get("kinopoiskId").and_then(|x| x.as_i64())?;
            let title = v
                .get("nameRu")
                .or_else(|| v.get("nameOriginal"))
                .and_then(|x| x.as_str())?
                .to_string();
            let orig = v.get("nameOriginal").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let year = v
                .get("year")
                .and_then(|x| x.as_i64())
                .map(|y| y.to_string())
                .unwrap_or_default();
            let rating = v.get("ratingKinopoisk").and_then(|x| x.as_f64()).unwrap_or(0.0);
            let poster = v
                .get("posterUrlPreview")
                .or_else(|| v.get("posterUrl"))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            Some(MediaCard {
                id: -id, // negative ID -> resolves to TMDB on click
                media_type: media_type.to_string(),
                title,
                original_title: orig,
                year,
                rating_tmdb: rating,
                rating_kp: Some(rating),
                poster_url: poster,
                backdrop_url: String::new(),
                overview: String::new(),
                source: "kp".to_string(),
            })
        })
        .collect();

    if !cards.is_empty() {
        if let Ok(mut c) = KP_TOP_CACHE.lock() {
            c.insert(cache_key, cards.clone());
        }
    }
    Ok(cards)
}

fn strip_html_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&laquo;", "«")
        .replace("&raquo;", "»")
        .replace("&mdash;", "—")
        .replace("&ndash;", "–")
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

async fn kp_get_json(client: &Client, key: &str, url: &str) -> Option<Value> {
    let resp = client.get(url).header("X-API-KEY", key).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().await.ok()
}

pub async fn fetch_kp_extras(client: &Client, cfg: &AppConfig, kp_id: i64) -> KpExtras {
    let key = cfg.kinopoisk_api_key.trim();
    if key.is_empty() || kp_id <= 0 {
        return KpExtras::default();
    }
    if let Ok(c) = KP_EXTRAS_CACHE.lock() {
        if let Some(hit) = c.get(&kp_id) {
            return hit.clone();
        }
    }

    let u_awards = format!("https://kinopoiskapiunofficial.tech/api/v2.2/films/{kp_id}/awards");
    let u_facts = format!("https://kinopoiskapiunofficial.tech/api/v2.2/films/{kp_id}/facts");
    let u_stills = format!("https://kinopoiskapiunofficial.tech/api/v2.2/films/{kp_id}/images?type=STILL&page=1");
    let u_posters = format!("https://kinopoiskapiunofficial.tech/api/v2.2/films/{kp_id}/images?type=POSTER&page=1");
    let u_seq = format!("https://kinopoiskapiunofficial.tech/api/v2.1/films/{kp_id}/sequels_and_prequels");

    let (v_aw, v_fa, v_st, v_po, v_sq) = tokio::join!(
        kp_get_json(client, key, &u_awards),
        kp_get_json(client, key, &u_facts),
        kp_get_json(client, key, &u_stills),
        kp_get_json(client, key, &u_posters),
        kp_get_json(client, key, &u_seq),
    );

    let mut extras = KpExtras::default();

    if let Some(val) = v_aw {
        if let Some(arr) = val.get("items").and_then(|x| x.as_array()) {
            let mut grouped: HashMap<(String, i32, bool), Vec<String>> = HashMap::new();
            for item in arr {
                let name = item.get("name").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
                if name.is_empty() {
                    continue;
                }
                let win = item.get("win").and_then(|x| x.as_bool()).unwrap_or(false);
                let year = item.get("year").and_then(|x| x.as_i64()).unwrap_or(0) as i32;
                let nom = item.get("nominationName").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
                if win {
                    extras.wins_count += 1;
                } else {
                    extras.noms_count += 1;
                }
                let entry = grouped.entry((name, year, win)).or_default();
                if !nom.is_empty() && !entry.contains(&nom) && entry.len() < 4 {
                    entry.push(nom);
                }
            }
            let mut list: Vec<KpAward> = grouped
                .into_iter()
                .map(|((name, year, win), noms)| KpAward {
                    name,
                    win,
                    year,
                    nomination: noms.join(", "),
                })
                .collect();
            list.sort_by(|a, b| b.win.cmp(&a.win).then_with(|| b.year.cmp(&a.year)));
            list.truncate(16);
            extras.awards = list;
        }
    }

    if let Some(val) = v_fa {
        if let Some(arr) = val.get("items").and_then(|x| x.as_array()) {
            extras.facts = arr
                .iter()
                .filter_map(|item| {
                    let raw = item.get("text").and_then(|x| x.as_str())?;
                    let text = strip_html_tags(raw);
                    if text.is_empty() {
                        return None;
                    }
                    let kind = item.get("type").and_then(|x| x.as_str()).unwrap_or("FACT").to_string();
                    let spoiler = item.get("spoiler").and_then(|x| x.as_bool()).unwrap_or(false);
                    Some(KpFact { text, kind, spoiler })
                })
                .take(24)
                .collect();
        }
    }

    for (val_opt, kind, limit) in [(v_st, "STILL", 10usize), (v_po, "POSTER", 6usize)] {
        if let Some(val) = val_opt {
            if let Some(arr) = val.get("items").and_then(|x| x.as_array()) {
                for item in arr.iter().take(limit) {
                    let image_url = item.get("imageUrl").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    let preview_url = item.get("previewUrl").and_then(|x| x.as_str()).unwrap_or(&image_url).to_string();
                    if !image_url.is_empty() {
                        extras.images.push(KpImage {
                            image_url,
                            preview_url,
                            kind: kind.to_string(),
                        });
                    }
                }
            }
        }
    }

    if let Some(val) = v_sq {
        if let Some(arr) = val.as_array() {
            extras.sequels = arr
                .iter()
                .filter_map(|item| {
                    let id = item.get("filmId").and_then(|x| x.as_i64())?;
                    let title = item
                        .get("nameRu")
                        .or_else(|| item.get("nameOriginal"))
                        .or_else(|| item.get("nameEn"))
                        .and_then(|x| x.as_str())?
                        .to_string();
                    let poster_url = item
                        .get("posterUrlPreview")
                        .or_else(|| item.get("posterUrl"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    let rel = match item.get("relationType").and_then(|x| x.as_str()).unwrap_or("") {
                        "SEQUEL" => "Сиквел",
                        "PREQUEL" => "Приквел",
                        "REMAKE" => "Ремейк",
                        _ => "Связанный",
                    }
                    .to_string();
                    Some(KpSequel {
                        kp_id: id,
                        title,
                        poster_url,
                        relation: rel,
                    })
                })
                .take(10)
                .collect();
        }
    }

    if let Ok(mut c) = KP_EXTRAS_CACHE.lock() {
        c.insert(kp_id, extras.clone());
    }
    extras
}

/// Maps a Kinopoisk award name to one of the vector icon kinds in Slint UI.
pub fn award_icon_kind(name: &str) -> &'static str {
    let low = name.to_lowercase();
    if low.contains("оскар") || low.contains("oscar") || low.contains("academy award") {
        "oscar"
    } else if low.contains("bafta") || low.contains("британск") {
        "bafta"
    } else if low.contains("спутник") || low.contains("satellite") {
        "sputnik"
    } else if low.contains("канн")
        || low.contains("венеци")
        || low.contains("берлин")
        || low.contains("пальм")
        || low.contains("льв")
        || low.contains("медвед")
        || low.contains("фестивал")
        || low.contains("совет")
    {
        "laurel"
    } else {
        "trophy"
    }
}
