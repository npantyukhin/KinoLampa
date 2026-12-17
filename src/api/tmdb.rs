use crate::config::AppConfig;
use crate::models::{EpisodeItem, MediaCard, MediaDetails};
use reqwest::Client;
use serde_json::Value;

const IMG_W500: &str = "https://image.tmdb.org/t/p/w500";
const IMG_ORIG: &str = "https://image.tmdb.org/t/p/w1280";

async fn tmdb_get(client: &Client, cfg: &AppConfig, path: &str, extra_params: &[(&str, &str)]) -> Result<Value, String> {
    let key = cfg.tmdb_api_key.trim();
    if key.is_empty() {
        return Err("Не указан TMDB API Key в настройках".to_string());
    }
    let mut url = format!(
        "https://api.themoviedb.org/3{}?api_key={}&language={}",
        path,
        urlencoding::encode(key),
        urlencoding::encode(&cfg.language)
    );
    for (k, v) in extra_params {
        if !v.is_empty() {
            url.push('&');
            url.push_str(k);
            url.push('=');
            url.push_str(&urlencoding::encode(v));
        }
    }
    let resp = client.get(&url).send().await.map_err(|e| {
        let msg = format!("{e:?}");
        crate::logger::log(&format!("TMDB request failed ({path}): {msg}"));
        msg
    })?;
    if !resp.status().is_success() {
        let msg = format!("TMDB HTTP {}", resp.status());
        crate::logger::log(&msg);
        return Err(msg);
    }
    resp.json::<Value>().await.map_err(|e| e.to_string())
}

fn parse_card(item: &Value, default_type: &str) -> Option<MediaCard> {
    let id = item.get("id")?.as_i64()?;
    let mtype = item
        .get("media_type")
        .and_then(|v| v.as_str())
        .unwrap_or(default_type)
        .to_string();
    if mtype != "movie" && mtype != "tv" {
        return None;
    }

    let title = item
        .get("title")
        .or_else(|| item.get("name"))
        .or_else(|| item.get("original_title"))
        .or_else(|| item.get("original_name"))
        .and_then(|v| v.as_str())
        .unwrap_or("Без названия")
        .to_string();

    let original_title = item
        .get("original_title")
        .or_else(|| item.get("original_name"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let date_str = item
        .get("release_date")
        .or_else(|| item.get("first_air_date"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let year = date_str.chars().take(4).collect::<String>();

    let rating_tmdb = item
        .get("vote_average")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);

    let poster_url = item
        .get("poster_path")
        .and_then(|v| v.as_str())
        .map(|p| format!("{IMG_W500}{p}"))
        .unwrap_or_default();

    let backdrop_url = item
        .get("backdrop_path")
        .and_then(|v| v.as_str())
        .map(|p| format!("{IMG_ORIG}{p}"))
        .unwrap_or_default();

    let overview = item
        .get("overview")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    Some(MediaCard {
        id,
        media_type: mtype,
        title,
        original_title,
        year,
        rating_tmdb,
        rating_kp: None,
        poster_url,
        backdrop_url,
        overview,
    })
}

fn parse_cards(val: &Value, default_type: &str) -> Vec<MediaCard> {
    val.get("results")
        .and_then(|r| r.as_array())
        .map(|arr| arr.iter().filter_map(|v| parse_card(v, default_type)).collect())
        .unwrap_or_default()
}

pub async fn fetch_home_rows(client: &Client, cfg: &AppConfig) -> Result<Vec<(String, Vec<MediaCard>)>, String> {
    let (r_trend, r_new_m, r_top_m, r_top_tv) = tokio::join!(
        tmdb_get(client, cfg, "/trending/movie/week", &[("page", "1")]),
        tmdb_get(client, cfg, "/discover/movie", &[("sort_by", "primary_release_date.desc"), ("vote_count.gte", "40"), ("page", "1")]),
        tmdb_get(client, cfg, "/discover/movie", &[("sort_by", "vote_average.desc"), ("vote_count.gte", "1500"), ("page", "1")]),
        tmdb_get(client, cfg, "/discover/tv", &[("sort_by", "vote_average.desc"), ("vote_count.gte", "400"), ("page", "1")]),
    );

    let mut rows = Vec::new();
    if let Ok(v) = r_trend {
        rows.push(("В тренде сейчас".to_string(), parse_cards(&v, "movie")));
    } else if let Err(e) = r_trend {
        return Err(e);
    }
    if let Ok(v) = r_new_m {
        rows.push(("Свежие новинки".to_string(), parse_cards(&v, "movie")));
    }
    if let Ok(v) = r_top_m {
        rows.push(("Лучшие по рейтингу".to_string(), parse_cards(&v, "movie")));
    }
    if let Ok(v) = r_top_tv {
        rows.push(("Сериалы с высоким рейтингом".to_string(), parse_cards(&v, "tv")));
    }
    Ok(rows)
}

pub async fn fetch_discover(
    client: &Client,
    cfg: &AppConfig,
    media_type: &str,
    sort_by: &str,
    genre_id: &str,
    origin: &str,
    page: u32,
) -> Result<Vec<MediaCard>, String> {
    let page_s = page.to_string();
    let actual_sort = if sort_by == "newest" {
        if media_type == "movie" {
            "primary_release_date.desc"
        } else {
            "first_air_date.desc"
        }
    } else {
        sort_by
    };
    let vote_min = if !origin.is_empty() {
        "10"
    } else if sort_by == "newest" {
        if media_type == "movie" { "30" } else { "15" }
    } else if sort_by == "vote_average.desc" {
        "500"
    } else {
        "100"
    };
    let path = format!("/discover/{media_type}");
    let val = tmdb_get(
        client,
        cfg,
        &path,
        &[
            ("sort_by", actual_sort),
            ("vote_count.gte", vote_min),
            ("with_genres", genre_id),
            ("with_origin_country", origin),
            ("page", &page_s),
        ],
    )
    .await?;
    Ok(parse_cards(&val, media_type))
}

pub async fn search_multi(client: &Client, cfg: &AppConfig, query: &str, page: u32) -> Result<Vec<MediaCard>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let page_s = page.to_string();
    let val = tmdb_get(client, cfg, "/search/multi", &[("query", q), ("page", &page_s)]).await?;
    Ok(parse_cards(&val, "movie"))
}

pub async fn fetch_details(client: &Client, cfg: &AppConfig, media_type: &str, id: i64) -> Result<MediaDetails, String> {
    let path = format!("/{media_type}/{id}");
    let val = tmdb_get(client, cfg, &path, &[("append_to_response", "credits,external_ids")]).await?;
    let card = parse_card(&val, media_type).ok_or_else(|| "Не удалось разобрать карточку".to_string())?;

    let runtime = val
        .get("runtime")
        .and_then(|v| v.as_i64())
        .map(|m| format!("{m} мин"))
        .unwrap_or_default();

    let genres = val
        .get("genres")
        .and_then(|g| g.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.get("name").and_then(|n| n.as_str()).map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    let director = val
        .pointer("/credits/crew")
        .and_then(|c| c.as_array())
        .and_then(|arr| {
            arr.iter().find_map(|x| {
                if x.get("job").and_then(|j| j.as_str()) == Some("Director") {
                    x.get("name").and_then(|n| n.as_str()).map(|s| s.to_string())
                } else {
                    None
                }
            })
        })
        .unwrap_or_default();

    let cast = val
        .pointer("/credits/cast")
        .and_then(|c| c.as_array())
        .map(|arr| {
            arr.iter()
                .take(8)
                .filter_map(|x| x.get("name").and_then(|n| n.as_str()).map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    let imdb_id = val
        .pointer("/external_ids/imdb_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let seasons: Vec<i32> = if media_type == "tv" {
        val.get("seasons")
            .and_then(|s| s.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.get("season_number").and_then(|n| n.as_i64()))
                    .filter(|&n| n > 0)
                    .map(|n| n as i32)
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let episodes = if media_type == "tv" && !seasons.is_empty() {
        fetch_season_episodes(client, cfg, id, seasons[0]).await.unwrap_or_default()
    } else {
        Vec::new()
    };

    let mut collection_parts = Vec::new();
    let mut collection_title = String::new();
    if media_type == "movie" {
        if let Some(col_id) = val.pointer("/belongs_to_collection/id").and_then(|v| v.as_i64()) {
            let col_path = format!("/collection/{col_id}");
            if let Ok(col_val) = tmdb_get(client, cfg, &col_path, &[]).await {
                if let Some(parts) = col_val.get("parts").and_then(|p| p.as_array()) {
                    let mut dated: Vec<(String, MediaCard)> = parts
                        .iter()
                        .filter_map(|p| {
                            let release = p.get("release_date").and_then(|d| d.as_str()).unwrap_or("9999-99-99").to_string();
                            parse_card(p, "movie").map(|c| (release, c))
                        })
                        .collect();
                    dated.sort_by(|a, b| a.0.cmp(&b.0));
                    collection_parts = dated.into_iter().map(|(_, c)| c).collect();
                    if !collection_parts.is_empty() {
                        collection_title = "Сиквелы и части по порядку".to_string();
                    }
                }
            }
        }
    }

    if collection_parts.is_empty() {
        let rec_path = format!("/{media_type}/{id}/recommendations");
        if let Ok(rec_val) = tmdb_get(client, cfg, &rec_path, &[("page", "1")]).await {
            collection_parts = parse_cards(&rec_val, media_type);
            if !collection_parts.is_empty() {
                collection_title = "Рекомендации TMDB".to_string();
            }
        }
    }

    Ok(MediaDetails {
        card,
        runtime,
        genres,
        director,
        cast,
        imdb_id,
        seasons,
        episodes,
        collection_parts,
        collection_title,
    })
}

pub async fn fetch_season_episodes(
    client: &Client,
    cfg: &AppConfig,
    tv_id: i64,
    season_num: i32,
) -> Result<Vec<EpisodeItem>, String> {
    let path = format!("/tv/{tv_id}/season/{season_num}");
    let val = tmdb_get(client, cfg, &path, &[]).await?;
    let eps = val
        .get("episodes")
        .and_then(|e| e.as_array())
        .map(|arr| {
            arr.iter()
                .map(|ep| EpisodeItem {
                    season: season_num,
                    episode: ep.get("episode_number").and_then(|n| n.as_i64()).unwrap_or(1) as i32,
                    title: ep
                        .get("name")
                        .and_then(|n| n.as_str())
                        .unwrap_or("Серия")
                        .to_string(),
                    overview: ep
                        .get("overview")
                        .and_then(|n| n.as_str())
                        .unwrap_or("")
                        .to_string(),
                    air_date: ep
                        .get("air_date")
                        .and_then(|n| n.as_str())
                        .unwrap_or("")
                        .to_string(),
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(eps)
}
