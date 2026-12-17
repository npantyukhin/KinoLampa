use crate::config::AppConfig;
use crate::models::{EpisodeItem, MediaCard, MediaDetails, PersonCredit, PersonDetails};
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
        source: "tmdb".to_string(),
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

pub async fn fetch_fresh_releases(
    client: &Client,
    cfg: &AppConfig,
    media_type: &str,
) -> Result<Vec<MediaCard>, String> {
    let path = format!("/trending/{media_type}/week");
    let val = tmdb_get(client, cfg, &path, &[("page", "1")]).await?;
    let mut items: Vec<MediaCard> = parse_cards(&val, media_type)
        .into_iter()
        .filter(|c| !c.poster_url.is_empty() && c.rating_tmdb >= 5.5)
        .collect();
    if items.is_empty() {
        items = parse_cards(&val, media_type);
    }
    Ok(items)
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
    let val = tmdb_get(
        client,
        cfg,
        &path,
        &[
            ("append_to_response", "credits,external_ids,images"),
            ("include_image_language", "ru,en,null"),
        ],
    )
    .await?;
    let mut card = parse_card(&val, media_type).ok_or_else(|| "Не удалось разобрать карточку".to_string())?;
    let poster_file = val.get("poster_path").and_then(|v| v.as_str()).unwrap_or("");
    let backdrop_file = val.get("backdrop_path").and_then(|v| v.as_str()).unwrap_or("");
    if backdrop_file.is_empty() || backdrop_file == poster_file {
        card.backdrop_url.clear();
        if let Some(arr) = val.pointer("/images/backdrops").and_then(|v| v.as_array()) {
            let best_alt = arr
                .iter()
                .filter_map(|b| {
                    let fp = b.get("file_path").and_then(|p| p.as_str())?;
                    let w = b.get("width").and_then(|x| x.as_i64()).unwrap_or(0);
                    let h = b.get("height").and_then(|x| x.as_i64()).unwrap_or(0);
                    if fp.is_empty() || fp == poster_file {
                        None
                    } else {
                        Some((w > h, fp))
                    }
                })
                .max_by_key(|(wide, _)| *wide);
            if let Some((_, alt)) = best_alt {
                card.backdrop_url = format!("{IMG_ORIG}{alt}");
            }
        }
    }

    let runtime = val
        .get("runtime")
        .and_then(|v| v.as_i64())
        .or_else(|| {
            val.get("episode_run_time")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|v| v.as_i64())
        })
        .filter(|&m| m > 0)
        .map(|m| {
            let h = m / 60;
            let rem = m % 60;
            if h > 0 {
                format!("{h:02}:{rem:02}")
            } else {
                format!("{m} мин")
            }
        })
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

    let tagline = val
        .get("tagline")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    let release_date = val
        .get("release_date")
        .or_else(|| val.get("first_air_date"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let budget = val
        .get("budget")
        .and_then(|v| v.as_i64())
        .filter(|&b| b > 0)
        .map(|b| {
            let s = b.to_string();
            let mut rev = String::new();
            for (i, ch) in s.chars().rev().enumerate() {
                if i > 0 && i % 3 == 0 {
                    rev.push(' ');
                }
                rev.push(ch);
            }
            format!("$ {}", rev.chars().rev().collect::<String>())
        })
        .unwrap_or_default();

    let countries = val
        .get("production_countries")
        .and_then(|c| c.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.get("name").and_then(|n| n.as_str()).map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    let mut crew_people: Vec<PersonCredit> = Vec::new();
    let mut seen_crew = std::collections::HashSet::new();
    let mut director = String::new();
    if let Some(arr) = val.pointer("/credits/crew").and_then(|c| c.as_array()) {
        for x in arr {
            let job = x.get("job").and_then(|j| j.as_str()).unwrap_or("");
            let role_ru = match job {
                "Director" => "Режиссёр",
                "Screenplay" | "Writer" => "Сценарий",
                "Producer" => "Продюсер",
                "Original Music Composer" => "Композитор",
                _ => continue,
            };
            let pid = x.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            let Some(name) = x.get("name").and_then(|n| n.as_str()) else { continue };
            if job == "Director" && director.is_empty() {
                director = name.to_string();
            }
            if !seen_crew.insert((pid, role_ru)) {
                continue;
            }
            let photo_url = x
                .get("profile_path")
                .and_then(|p| p.as_str())
                .map(|p| format!("https://image.tmdb.org/t/p/w185{p}"))
                .unwrap_or_default();
            crew_people.push(PersonCredit {
                id: pid,
                name: name.to_string(),
                role: role_ru.to_string(),
                photo_url,
            });
            if crew_people.len() >= 10 {
                break;
            }
        }
    }

    let mut cast_people: Vec<PersonCredit> = Vec::new();
    let cast = val
        .pointer("/credits/cast")
        .and_then(|c| c.as_array())
        .map(|arr| {
            arr.iter()
                .take(18)
                .filter_map(|x| {
                    let pid = x.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                    let name = x.get("name").and_then(|n| n.as_str())?.to_string();
                    let role = x.get("character").and_then(|n| n.as_str()).unwrap_or("").to_string();
                    let photo_url = x
                        .get("profile_path")
                        .and_then(|p| p.as_str())
                        .map(|p| format!("https://image.tmdb.org/t/p/w185{p}"))
                        .unwrap_or_default();
                    cast_people.push(PersonCredit {
                        id: pid,
                        name: name.clone(),
                        role,
                        photo_url,
                    });
                    Some(name)
                })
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
        tagline,
        release_date,
        budget,
        countries,
        crew_people,
        cast_people,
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

pub async fn fetch_person_details(
    client: &Client,
    cfg: &AppConfig,
    person_id: i64,
) -> Result<PersonDetails, String> {
    let path = format!("/person/{person_id}");
    let val = tmdb_get(client, cfg, &path, &[("append_to_response", "combined_credits")]).await?;
    let name = val.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let birthday = val.get("birthday").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let place_of_birth = val.get("place_of_birth").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let biography = val.get("biography").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let photo_url = val
        .get("profile_path")
        .and_then(|p| p.as_str())
        .map(|p| format!("https://image.tmdb.org/t/p/w300{p}"))
        .unwrap_or_default();

    let mut seen = std::collections::HashSet::new();
    let mut ranked: Vec<(f64, MediaCard)> = Vec::new();
    for section in ["/combined_credits/cast", "/combined_credits/crew"] {
        if let Some(arr) = val.pointer(section).and_then(|v| v.as_array()) {
            for item in arr {
                let mtype = item.get("media_type").and_then(|v| v.as_str()).unwrap_or("movie");
                if mtype != "movie" && mtype != "tv" {
                    continue;
                }
                if let Some(c) = parse_card(item, mtype) {
                    if c.poster_url.is_empty() || !seen.insert((c.media_type.clone(), c.id)) {
                        continue;
                    }
                    let pop = item.get("popularity").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    ranked.push((pop, c));
                }
            }
        }
    }
    ranked.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let credits = ranked.into_iter().take(30).map(|(_, c)| c).collect();

    Ok(PersonDetails {
        id: person_id,
        name,
        birthday,
        place_of_birth,
        biography,
        photo_url,
        credits,
    })
}

#[derive(Debug, Clone)]
pub struct TvEpisodeAlert {
    pub id: i64,
    pub title: String,
    pub season: i32,
    pub episode: i32,
    pub ep_name: String,
    pub air_date: String,
    pub ended: bool,
}

pub async fn fetch_tv_latest_episode(
    client: &Client,
    cfg: &AppConfig,
    tv_id: i64,
) -> Result<Option<TvEpisodeAlert>, String> {
    if tv_id <= 0 {
        return Ok(None);
    }
    let val = tmdb_get(client, cfg, &format!("/tv/{tv_id}"), &[]).await?;
    let status = val.get("status").and_then(|v| v.as_str()).unwrap_or("");
    let ended = status.eq_ignore_ascii_case("Ended") || status.eq_ignore_ascii_case("Canceled");
    let title = val
        .get("name")
        .or_else(|| val.get("original_name"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let Some(ep) = val.get("last_episode_to_air") else {
        return Ok(None);
    };
    let season = ep.get("season_number").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
    let episode = ep.get("episode_number").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
    let air_date = ep.get("air_date").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let ep_name = ep.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if season <= 0 || episode <= 0 || air_date.is_empty() {
        return Ok(None);
    }
    Ok(Some(TvEpisodeAlert {
        id: tv_id,
        title,
        season,
        episode,
        ep_name,
        air_date,
        ended,
    }))
}
