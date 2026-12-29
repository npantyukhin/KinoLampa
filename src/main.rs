#![windows_subsystem = "windows"]

mod player;
mod torrent;
mod voice;

use kinolampa_core::api;
use kinolampa_core::config::{
    app_root_dir, load_cache, load_config, load_library, save_cache, save_config, save_library,
    AppConfig, CacheEntry, LocalCache, LocalLibrary, WatchProgress,
};
use kinolampa_core::logger;
use kinolampa_core::models::{self, MediaCard, TorrentItem};
use crate::player::mpv_player::{launch_external_vlc, MpvPlayer};
use crate::torrent::torrserve;
use slint::{Color, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

slint::include_modules!();

struct AppState {
    root: PathBuf,
    cfg: AppConfig,
    lib: LocalLibrary,
    client: reqwest::Client,
    rt: tokio::runtime::Runtime,
    mpv: Option<Arc<MpvPlayer>>,
    img_cache: HashMap<String, SharedPixelBuffer<Rgba8Pixel>>,
    current_torrents: Vec<TorrentItem>,
    current_detail_card: Option<MediaCard>,
    audio_track_ids: Vec<(i64, String)>,
    sub_track_ids: Vec<(i64, String)>,
    last_player_activity: Instant,
    grid_cards: Vec<MediaCard>,
    catalog_mode: String,
    catalog_mtype: String,
    catalog_sort: String,
    catalog_genre: String,
    catalog_origin: String,
    catalog_query: String,
    catalog_page: u32,
    catalog_col_id: i64,
    active_play_key: String,
    active_play_magnet: String,
    active_play_tor_title: String,
    active_play_file_name: String,
    active_play_file_idx: i32,
    pending_seek_sec: Option<f64>,
    trending_cards: Vec<MediaCard>,
    selected_season: i32,
    selected_episode: i32,
    active_play_mtype: String,
    active_series_files: Vec<torrserve::TorrentFile>,
    last_banner_text: String,
    last_banner_at: Instant,
    pending_series_track_apply: bool,
    pending_cache_cleanup_magnet: Option<String>,
    in_collection_view: bool,
    collections_cache: Vec<MediaCard>,
    catalog_cache: HashMap<String, Vec<MediaCard>>,
    details_cache: HashMap<String, (models::MediaDetails, Option<api::kinopoisk::KpDetails>)>,
    person_cache: HashMap<i64, models::PersonDetails>,
    ai_rec_cache: HashMap<String, Vec<MediaCard>>,
    sidebar_rec: Option<MediaCard>,
    sidebar_rec_pool: Vec<MediaCard>,
    sidebar_rec_idx: usize,
    sidebar_rec_sig: u64,
    prev_page_title: String,
    cub_favs_cache: Vec<MediaCard>,
    cub_wath_cache: Vec<MediaCard>,
    cub_hist_cache: Vec<MediaCard>,
    cub_favs_shown: usize,
    cub_wath_shown: usize,
    cub_hist_shown: usize,
    cub_active_profile_id: i64,
    cub_profiles_cache: Vec<api::cub::CubProfile>,
    player_logs: Vec<String>,
    last_torrserve_stat: String,
    last_mpv_cache_msg: String,
    player_poll_gen: u64,
    player_bitrate_history: Vec<f64>,
    last_torrserve_speed_mbps: f64,
    cub_bookmark_ids: HashMap<(String, i64), Vec<i64>>,
    disk_cache: LocalCache,
    voice_cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
    detail_stack: Vec<MediaCard>,
    skip_detail_push: bool,
    jacred_ranked_urls: Vec<String>,
}

fn same_image_file(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    let fa = a.rsplit('/').next().unwrap_or("");
    let fb = b.rsplit('/').next().unwrap_or("");
    !fa.is_empty() && fa == fb
}

fn persist_collections_cache(st: &mut AppState, items: Vec<MediaCard>) {
    st.collections_cache = items.clone();
    st.disk_cache.collections = Some(CacheEntry::new(items));
    let _ = save_cache(&st.root, &st.disk_cache);
}

fn persist_catalog_cache(st: &mut AppState, key: String, items: Vec<MediaCard>) {
    st.catalog_cache.insert(key.clone(), items.clone());
    st.disk_cache.catalogs.insert(key, CacheEntry::new(items));
    let _ = save_cache(&st.root, &st.disk_cache);
}

fn persist_details_cache(
    st: &mut AppState,
    key: String,
    val: (models::MediaDetails, Option<api::kinopoisk::KpDetails>),
) {
    st.details_cache.insert(key.clone(), val.clone());
    if st.disk_cache.details.len() > 80 {
        st.disk_cache.details.clear();
    }
    st.disk_cache.details.insert(key, CacheEntry::new(val));
    let _ = save_cache(&st.root, &st.disk_cache);
}

fn persist_person_cache(st: &mut AppState, pid: i64, val: models::PersonDetails) {
    st.person_cache.insert(pid, val.clone());
    if st.disk_cache.persons.len() > 60 {
        st.disk_cache.persons.clear();
    }
    st.disk_cache.persons.insert(pid, CacheEntry::new(val));
    let _ = save_cache(&st.root, &st.disk_cache);
}

fn persist_ai_rec_cache(st: &mut AppState, key: String, items: Vec<MediaCard>) {
    st.ai_rec_cache.insert(key.clone(), items.clone());
    if st.disk_cache.ai_recs.len() > 40 {
        st.disk_cache.ai_recs.clear();
    }
    st.disk_cache.ai_recs.insert(key, CacheEntry::new(items));
    let _ = save_cache(&st.root, &st.disk_cache);
}

fn merged_favorites(st: &AppState) -> Vec<MediaCard> {
    let mut out = st.lib.favorites.clone();
    for c in &st.cub_favs_cache {
        if !out.iter().any(|x| x.id == c.id && x.media_type == c.media_type) {
            out.push(c.clone());
        }
    }
    out
}

fn merged_watch_later(st: &AppState) -> Vec<MediaCard> {
    let mut out = st.lib.watch_later.clone();
    for c in &st.cub_wath_cache {
        if !out.iter().any(|x| x.id == c.id && x.media_type == c.media_type) {
            out.push(c.clone());
        }
    }
    out
}

fn show_watch_later_page(w: &MainWindow, st_arc: &Arc<Mutex<AppState>>) {
    let (slice, can_more) = {
        let mut st = st_arc.lock().unwrap();
        let all = merged_watch_later(&st);
        let limit = st.cub_wath_shown.max(20);
        let total = all.len();
        let slice: Vec<MediaCard> = all.into_iter().take(limit).collect();
        st.grid_cards = slice.clone();
        (slice, total > limit)
    };
    show_grid_cards(w, st_arc, "Смотреть позже", slice, can_more);
}

fn merged_history(st: &AppState) -> Vec<MediaCard> {
    let mut out = st.lib.history.clone();
    for c in &st.cub_hist_cache {
        if !out.iter().any(|x| x.id == c.id && x.media_type == c.media_type) {
            out.push(c.clone());
        }
    }
    out
}

fn show_favorites_page(w: &MainWindow, st_arc: &Arc<Mutex<AppState>>) {
    let (slice, can_more) = {
        let mut st = st_arc.lock().unwrap();
        let all = merged_favorites(&st);
        let limit = st.cub_favs_shown.max(20);
        let total = all.len();
        let slice: Vec<MediaCard> = all.into_iter().take(limit).collect();
        st.grid_cards = slice.clone();
        (slice, total > limit)
    };
    show_grid_cards(w, st_arc, "Избранное", slice, can_more);
}

fn show_history_page(w: &MainWindow, st_arc: &Arc<Mutex<AppState>>) {
    let (slice, can_more) = {
        let mut st = st_arc.lock().unwrap();
        let all = merged_history(&st);
        let limit = st.cub_hist_shown.max(20);
        let total = all.len();
        let slice: Vec<MediaCard> = all.into_iter().take(limit).collect();
        st.grid_cards = slice.clone();
        (slice, total > limit)
    };
    show_grid_cards(w, st_arc, "История просмотров", slice, can_more);
}

fn rating_color(r: f64) -> Color {
    if r >= 7.0 {
        Color::from_rgb_u8(16, 185, 129)
    } else if r >= 5.0 {
        Color::from_rgb_u8(107, 114, 128)
    } else if r > 0.0 {
        Color::from_rgb_u8(239, 68, 68)
    } else {
        Color::from_rgb_u8(55, 65, 81)
    }
}

fn to_card_data(card: &MediaCard, poster: Image) -> CardData {
    CardData {
        id: card.id as i32,
        media_type: SharedString::from(card.media_type.as_str()),
        title: SharedString::from(card.title.as_str()),
        original_title: SharedString::from(card.original_title.as_str()),
        year: SharedString::from(card.year.as_str()),
        rating: SharedString::from(if card.rating_tmdb > 0.0 {
            format!("{:.1}", card.rating_tmdb)
        } else {
            String::new()
        }),
        rating_color: rating_color(card.rating_tmdb),
        poster,
        overview: SharedString::from(card.overview.as_str()),
        progress_label: SharedString::new(),
        progress_pct: 0.0,
    }
}

fn to_card_data_with_progress(
    card: &MediaCard,
    poster: Image,
    progress_map: &HashMap<String, WatchProgress>,
) -> CardData {
    let mut cd = to_card_data(card, poster);
    let key = format!("{}:{}", card.media_type, card.id);
    if let Some(p) = progress_map.get(&key) {
        if p.duration_sec > 1.0 && p.position_sec > 0.0 {
            cd.progress_pct = (p.position_sec / p.duration_sec).clamp(0.0, 1.0) as f32;
            let time_str = format!("{} / {}", format_time(p.position_sec), format_time(p.duration_sec));
            if card.media_type == "tv" && p.season > 0 && p.episode > 0 {
                cd.progress_label = SharedString::from(format!("S{}E{} • {}", p.season, p.episode, time_str));
            } else {
                cd.progress_label = SharedString::from(time_str);
            }
        } else if card.media_type == "tv" && p.season > 0 && p.episode > 0 {
            cd.progress_label = SharedString::from(format!("Сезон {} • Серия {}", p.season, p.episode));
        }
    }
    cd
}

fn url_cache_path(img_dir: &Path, url: &str) -> PathBuf {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in url.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    img_dir.join(format!("{hash:016x}.img"))
}

fn decode_image_bytes(bytes: &[u8], is_backdrop: bool) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let dyn_img = image::load_from_memory(bytes).ok()?;
    let resized = if !is_backdrop && (dyn_img.width() > 380 || dyn_img.height() > 380) {
        dyn_img.thumbnail(380, 380)
    } else {
        dyn_img
    };
    let rgba = resized.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(rgba.as_raw(), w, h))
}

async fn download_image_buf(
    client: &reqwest::Client,
    url: &str,
    img_dir: &Path,
) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    if url.is_empty() {
        return None;
    }
    let is_backdrop = url.contains("/w1280/");
    let cache_file = url_cache_path(img_dir, url);
    if let Ok(meta) = std::fs::metadata(&cache_file) {
        let fresh = meta
            .modified()
            .ok()
            .and_then(|m| m.elapsed().ok())
            .map(|d| d.as_secs() < 7 * 24 * 3600)
            .unwrap_or(false);
        if fresh {
            if let Ok(bytes) = std::fs::read(&cache_file) {
                if let Some(buf) = decode_image_bytes(&bytes, is_backdrop) {
                    return Some(buf);
                }
            }
        }
    }
    let mut candidates = vec![url.to_string()];
    if url.starts_with("https://image.tmdb.org/") {
        candidates.push(url.replacen("https://image.tmdb.org/", "https://imagetmdb.com/", 1));
        candidates.push(url.replacen("https://image.tmdb.org/", "https://nl.imagetmdb.com/", 1));
    }
    for cand in candidates {
        let Ok(resp) = client.get(&cand).send().await else { continue };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(bytes) = resp.bytes().await else { continue };
        if let Some(buf) = decode_image_bytes(&bytes, is_backdrop) {
            let _ = std::fs::create_dir_all(img_dir);
            let _ = std::fs::write(&cache_file, &bytes);
            return Some(buf);
        }
    }
    None
}

async fn fetch_images_batch(
    client: &reqwest::Client,
    urls: Vec<String>,
    state: &Arc<Mutex<AppState>>,
) -> HashMap<String, SharedPixelBuffer<Rgba8Pixel>> {
    let mut missing = Vec::new();
    let mut out = HashMap::new();
    let img_dir = {
        let st = state.lock().unwrap();
        for u in urls {
            if u.is_empty() {
                continue;
            }
            if let Some(buf) = st.img_cache.get(&u) {
                out.insert(u, buf.clone());
            } else if !missing.contains(&u) {
                missing.push(u);
            }
        }
        st.root.join("cache").join("images")
    };

    let mut handles = Vec::new();
    for u in missing {
        let c = client.clone();
        let d = img_dir.clone();
        handles.push(tokio::spawn(async move {
            let buf = download_image_buf(&c, &u, &d).await;
            (u, buf)
        }));
    }

    let mut newly_fetched = Vec::new();
    for h in handles {
        if let Ok((u, Some(buf))) = h.await {
            out.insert(u.clone(), buf.clone());
            newly_fetched.push((u, buf));
        }
    }

    if !newly_fetched.is_empty() {
        let mut st = state.lock().unwrap();
        if st.img_cache.len() > 600 {
            st.img_cache.clear();
        }
        for (u, buf) in newly_fetched {
            st.img_cache.insert(u, buf);
        }
    }
    out
}

fn format_time(sec: f64) -> String {
    let total = sec.max(0.0) as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

fn fix_mojibake(s: &str) -> String {
    if !s.contains('Р') && !s.contains('С') {
        return s.to_string();
    }
    let mut bytes = Vec::with_capacity(s.len());
    for ch in s.chars() {
        let code = ch as u32;
        if code <= 0x7F {
            bytes.push(code as u8);
        } else if (0x0410..=0x044F).contains(&code) {
            bytes.push((code - 0x0410 + 0xC0) as u8);
        } else {
            let b = match ch {
                'Ё' => Some(0xA8),
                'ё' => Some(0xB8),
                'Ђ' => Some(0x80),
                'Ѓ' => Some(0x81),
                '‚' => Some(0x82),
                'ѓ' => Some(0x83),
                '„' => Some(0x84),
                '…' => Some(0x85),
                '†' => Some(0x86),
                '‡' => Some(0x87),
                '€' => Some(0x88),
                '‰' => Some(0x89),
                'Љ' => Some(0x8A),
                '‹' => Some(0x8B),
                'Њ' => Some(0x8C),
                'Ќ' => Some(0x8D),
                'Ћ' => Some(0x8E),
                'Џ' => Some(0x8F),
                'ђ' => Some(0x90),
                '‘' => Some(0x91),
                '’' => Some(0x92),
                '“' => Some(0x93),
                '”' => Some(0x94),
                '•' => Some(0x95),
                '–' => Some(0x96),
                '—' => Some(0x97),
                '™' => Some(0x99),
                'љ' => Some(0x9A),
                '›' => Some(0x9B),
                'њ' => Some(0x9C),
                'ќ' => Some(0x9D),
                'ћ' => Some(0x9E),
                'џ' => Some(0x9F),
                ' ' => Some(0xA0),
                'Ў' => Some(0xA1),
                'ў' => Some(0xA2),
                'Ј' => Some(0xA3),
                '¤' => Some(0xA4),
                'Ґ' => Some(0xA5),
                '¦' => Some(0xA6),
                '§' => Some(0xA7),
                '©' => Some(0xA9),
                'Є' => Some(0xAA),
                '«' => Some(0xAB),
                '¬' => Some(0xAC),
                '®' => Some(0xAE),
                'Ї' => Some(0xAF),
                '°' => Some(0xB0),
                '±' => Some(0xB1),
                'І' => Some(0xB2),
                'і' => Some(0xB3),
                'ґ' => Some(0xB4),
                'µ' => Some(0xB5),
                '¶' => Some(0xB6),
                '·' => Some(0xB7),
                '№' => Some(0xB9),
                'є' => Some(0xBA),
                '»' => Some(0xBB),
                'ј' => Some(0xBC),
                'Ѕ' => Some(0xBD),
                'ѕ' => Some(0xBE),
                'ї' => Some(0xBF),
                _ => None,
            };
            if let Some(byte) = b {
                bytes.push(byte);
            } else {
                return s.to_string();
            }
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| s.to_string())
}

fn format_bytes_human(b: u64) -> String {
    if b >= 1024 * 1024 * 1024 {
        format!("{:.2} ГБ", b as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if b >= 1024 * 1024 {
        format!("{:.1} МБ", b as f64 / (1024.0 * 1024.0))
    } else if b > 0 {
        format!("{} КБ", b / 1024)
    } else {
        "0 МБ".to_string()
    }
}

fn refresh_cache_status_async(win: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let weak = win.as_weak();
    let st_arc = Arc::clone(state);
    let (rt_handle, client, root, cfg) = {
        let st = st_arc.lock().unwrap();
        (st.rt.handle().clone(), st.client.clone(), st.root.clone(), st.cfg.clone())
    };
    rt_handle.spawn(async move {
        let entries = torrserve::list_torrents_cache(&client, &root, &cfg).await;
        let saved_meta = {
            let st = st_arc.lock().unwrap();
            st.lib.cached_items.clone()
        };
        let mut total_bytes: u64 = 0;
        let mut ui_items: Vec<CacheItemData> = Vec::new();
        for e in &entries {
            total_bytes = total_bytes.saturating_add(e.disk_bytes);
            let meta = saved_meta
                .iter()
                .find(|m| m.hash.eq_ignore_ascii_case(&e.hash));
            let (key, title, subtitle) = if let Some(m) = meta {
                let sub = if m.media_type == "tv" && m.season > 0 && m.episode > 0 {
                    format!("Сериал • S{:02}E{:02}", m.season, m.episode)
                } else if m.media_type == "tv" {
                    "Сериал".to_string()
                } else {
                    "Фильм".to_string()
                };
                (m.key.clone(), m.title.clone(), sub)
            } else {
                let t = if e.title.trim().is_empty() {
                    e.hash.clone()
                } else {
                    fix_mojibake(e.title.trim())
                };
                (String::new(), t, "Торрент в кэше".to_string())
            };
            ui_items.push(CacheItemData {
                key: SharedString::from(key.as_str()),
                hash: SharedString::from(e.hash.as_str()),
                title: SharedString::from(title.as_str()),
                subtitle: SharedString::from(subtitle.as_str()),
                size_label: SharedString::from(format_bytes_human(e.disk_bytes)),
            });
        }
        let summary = if ui_items.is_empty() {
            "Кэш: пусто".to_string()
        } else {
            format!("Кэш: {} шт. • {}", ui_items.len(), format_bytes_human(total_bytes))
        };
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(w) = weak.upgrade() {
                w.set_cache_summary(SharedString::from(summary.as_str()));
                w.set_cache_items(ModelRc::new(VecModel::from(ui_items)));
            }
        });
    });
}

fn push_player_log(st_arc: &Arc<Mutex<AppState>>, w: &MainWindow, msg: &str, update_status: bool) {
    let ts = {
        let secs = kinolampa_core::config::now_unix_secs().rem_euclid(86400);
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        let s = secs % 60;
        format!("{h:02}:{m:02}:{s:02}")
    };
    let line = format!("[{ts}] {msg}");
    let lines_ui: Vec<SharedString> = {
        let mut st = st_arc.lock().unwrap();
        st.player_logs.push(line);
        if st.player_logs.len() > 80 {
            let drain = st.player_logs.len() - 80;
            st.player_logs.drain(..drain);
        }
        st.player_logs.iter().map(|l| SharedString::from(l.as_str())).collect()
    };
    w.set_player_log_lines(ModelRc::new(VecModel::from(lines_ui)));
    if update_status {
        w.set_player_status(SharedString::from(msg));
    }
}

fn sync_settings_to_ui(win: &MainWindow, cfg: &AppConfig) {
    win.set_app_version(SharedString::from(env!("CARGO_PKG_VERSION")));
    win.set_cfg_tmdb_key(SharedString::from(cfg.tmdb_api_key.as_str()));
    win.set_cfg_kp_key(SharedString::from(cfg.kinopoisk_api_key.as_str()));
    win.set_cfg_cub_email(SharedString::from(cfg.cub_email.as_str()));
    win.set_cfg_cub_token(SharedString::from(cfg.cub_token.as_str()));
    win.set_cfg_torrserve_url(SharedString::from(cfg.torrserve_url.as_str()));
    win.set_cfg_cache_mb(SharedString::from(cfg.torrserve_cache_mb.to_string()));
    win.set_cfg_torrserve_use_disk(cfg.torrserve_use_disk);
    win.set_cfg_torrserve_save_path(SharedString::from(cfg.torrserve_save_path.as_str()));
    win.set_cfg_torrserve_remove_on_drop(cfg.torrserve_remove_on_drop);
    win.set_cfg_vlc_path(SharedString::from(cfg.vlc_path.as_str()));
    win.set_use_external_player(cfg.use_external_player_only);
    win.set_cfg_watched_threshold(cfg.watched_threshold_pct);
    win.set_cfg_seek_step(cfg.seek_step_sec);
    win.set_cfg_auto_next_ep(cfg.auto_next_episode);
    win.set_cfg_default_quality(SharedString::from(cfg.default_quality.as_str()));
    win.set_cfg_hide_zero_seeds(cfg.hide_zero_seeds);
    win.set_cfg_pref_audio(SharedString::from(cfg.pref_audio_lang.as_str()));
    win.set_cfg_default_subs(cfg.default_subs_enabled);
    win.set_cfg_timeout_sec(SharedString::from(cfg.timeout_sec.to_string()));
    win.set_cfg_log_level(SharedString::from(cfg.log_level.as_str()));
    win.set_cfg_auto_report(cfg.auto_report_crashes);
    let jurls: Vec<SharedString> = cfg.jacred_urls.iter().map(|u| SharedString::from(u.as_str())).collect();
    win.set_cfg_jacred_urls(ModelRc::new(VecModel::from(jurls)));
    sync_jacred_items_ui(win, cfg);
}

fn sync_jacred_items_ui(win: &MainWindow, cfg: &AppConfig) {
    let mut items: Vec<JacredConfigItem> = cfg
        .jacred_urls
        .iter()
        .map(|u| JacredConfigItem {
            url: SharedString::from(u.as_str()),
            enabled: true,
        })
        .collect();
    for u in &cfg.jacred_disabled_urls {
        if !cfg.jacred_urls.iter().any(|x| x.eq_ignore_ascii_case(u)) {
            items.push(JacredConfigItem {
                url: SharedString::from(u.as_str()),
                enabled: false,
            });
        }
    }
    win.set_cfg_jacred_items(ModelRc::new(VecModel::from(items)));
}

fn push_search_history(win: &MainWindow, state: &Arc<Mutex<AppState>>, query: &str) {
    let q = query.trim().to_string();
    if q.is_empty() {
        return;
    }
    let list: Vec<SharedString> = {
        let mut st = state.lock().unwrap();
        st.lib.search_history.retain(|x| !x.eq_ignore_ascii_case(&q));
        st.lib.search_history.insert(0, q);
        st.lib.search_history.truncate(8);
        let _ = save_library(&st.root, &st.lib);
        st.lib.search_history.iter().map(|s| SharedString::from(s.as_str())).collect()
    };
    win.set_search_history(ModelRc::new(VecModel::from(list)));
}

fn load_home_async(win: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let weak = win.as_weak();
    let st_arc = Arc::clone(state);

    let (rt_handle, client, cfg_rec, cached_rec, continue_items, fav_items, rec_seeds, rec_excl_titles, rec_excl_ids, rec_sig) = {
        let st = state.lock().unwrap();
        let wl = merged_watch_later(&st);
        let fav_all = merged_favorites(&st);
        let hist_all = merged_history(&st);
        let mut exclude_ids = std::collections::HashSet::new();
        let mut exclude_titles = Vec::new();
        let mut seeds = Vec::new();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        use std::hash::{Hash, Hasher};
        for c in hist_all.iter().chain(wl.iter()).chain(fav_all.iter()) {
            let k = (c.media_type.clone(), c.id);
            if exclude_ids.insert(k) {
                c.media_type.hash(&mut hasher);
                c.id.hash(&mut hasher);
                let label = if c.year.is_empty() {
                    c.title.clone()
                } else {
                    format!("{} ({})", c.title, c.year)
                };
                if !c.title.trim().is_empty() {
                    if seeds.len() < 8 {
                        seeds.push(label.clone());
                    }
                    if exclude_titles.len() < 150 {
                        exclude_titles.push(label);
                    }
                }
            }
        }
        let sig = hasher.finish();
        let cached = if st.sidebar_rec.is_some() && st.sidebar_rec_sig == sig {
            st.sidebar_rec.clone()
        } else {
            None
        };
        let favs: Vec<MediaCard> = wl.into_iter().take(10).collect();
        (
            st.rt.handle().clone(),
            st.client.clone(),
            st.cfg.clone(),
            cached,
            st.lib.history.iter().take(6).cloned().collect::<Vec<_>>(),
            favs,
            seeds,
            exclude_titles,
            exclude_ids,
            sig,
        )
    };

    // Show Home cards immediately (using cached images where available) without waiting for AI sidebar rec
    {
        let (cont_cards, fav_cards, rec_card_opt) = {
            let st = st_arc.lock().unwrap();
            let cont: Vec<CardData> = continue_items
                .iter()
                .take(6)
                .map(|c| {
                    let p = st.img_cache.get(&c.poster_url).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                    to_card_data_with_progress(c, p, &st.lib.progress)
                })
                .collect();
            let favs: Vec<CardData> = fav_items
                .iter()
                .map(|c| {
                    let p = st.img_cache.get(&c.poster_url).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                    to_card_data(c, p)
                })
                .collect();
            let rec = cached_rec.as_ref().map(|r| {
                let rp = st.img_cache.get(&r.poster_url).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                to_card_data(r, rp)
            });
            (cont, favs, rec)
        };
        win.set_continue_items(ModelRc::new(VecModel::from(cont_cards)));
        win.set_home_favorites(ModelRc::new(VecModel::from(fav_cards)));
        if let Some(rc) = rec_card_opt {
            win.set_sidebar_rec_card(rc);
        }
        win.set_is_loading(false);
        win.set_status_banner(SharedString::from(""));
    }

    // Task 1: Load posters for Continue Watching + Bookmarks immediately
    {
        let weak_cards = weak.clone();
        let st_cards = Arc::clone(&st_arc);
        let client_cards = client.clone();
        let cont_c = continue_items.clone();
        let fav_c = fav_items.clone();
        rt_handle.spawn(async move {
            let mut urls = Vec::new();
            for c in &cont_c {
                if !c.poster_url.is_empty() {
                    urls.push(c.poster_url.clone());
                }
            }
            for c in &fav_c {
                if !c.poster_url.is_empty() {
                    urls.push(c.poster_url.clone());
                }
            }
            if urls.is_empty() {
                return;
            }
            let imgs = fetch_images_batch(&client_cards, urls, &st_cards).await;
            let progress_snap = st_cards.lock().unwrap().lib.progress.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = weak_cards.upgrade() {
                    let cont_cards: Vec<CardData> = cont_c
                        .iter()
                        .take(6)
                        .map(|c| {
                            let p = imgs.get(&c.poster_url).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                            to_card_data_with_progress(c, p, &progress_snap)
                        })
                        .collect();
                    w.set_continue_items(ModelRc::new(VecModel::from(cont_cards)));

                    let fav_cards: Vec<CardData> = fav_c
                        .iter()
                        .map(|c| {
                            let p = imgs.get(&c.poster_url).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                            to_card_data(c, p)
                        })
                        .collect();
                    w.set_home_favorites(ModelRc::new(VecModel::from(fav_cards)));
                }
            });
        });
    }

    // Task 2: Load AI sidebar recommendation independently in background
    rt_handle.spawn(async move {
        let sidebar_rec = if let Some(r) = cached_rec {
            Some(r)
        } else {
            let ai_pool = api::ai::ai_recommend_pool(
                &client,
                &cfg_rec,
                &rec_seeds,
                &rec_excl_titles,
                &rec_excl_ids,
            )
            .await;
            let chosen = if !ai_pool.is_empty() {
                let first = ai_pool[0].clone();
                let mut st = st_arc.lock().unwrap();
                st.sidebar_rec_pool = ai_pool;
                st.sidebar_rec_idx = 0;
                Some(first)
            } else {
                let cached_rels = st_arc.lock().unwrap().catalog_cache.get("cub:movies").cloned();
                let rels = if let Some(cr) = cached_rels {
                    cr
                } else {
                    let fetched = api::cub::fetch_releases(&client).await.unwrap_or_default();
                    if !fetched.is_empty() {
                        persist_catalog_cache(&mut st_arc.lock().unwrap(), "cub:movies".to_string(), fetched.clone());
                    }
                    fetched
                };
                let good: Vec<MediaCard> = rels.iter().filter(|c| c.rating_tmdb >= 7.0).cloned().collect();
                let pool = if !good.is_empty() { good } else { rels };
                if !pool.is_empty() {
                    let seed = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.subsec_nanos() as usize)
                        .unwrap_or(0);
                    let pick = pool[seed % pool.len()].clone();
                    let mut st = st_arc.lock().unwrap();
                    st.sidebar_rec_pool = pool;
                    st.sidebar_rec_idx = seed % st.sidebar_rec_pool.len();
                    Some(pick)
                } else {
                    None
                }
            };
            if let Some(ref c) = chosen {
                let mut st = st_arc.lock().unwrap();
                st.sidebar_rec = Some(c.clone());
                st.sidebar_rec_sig = rec_sig;
            }
            chosen
        };

        if let Some(ref rec) = sidebar_rec {
            let urls = if rec.poster_url.is_empty() {
                Vec::new()
            } else {
                vec![rec.poster_url.clone()]
            };
            let imgs = fetch_images_batch(&client, urls, &st_arc).await;
            let rec_c = rec.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = weak.upgrade() {
                    let rp = imgs.get(&rec_c.poster_url).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                    w.set_sidebar_rec_card(to_card_data(&rec_c, rp));
                }
            });
        }
    });
}

fn parse_ymd_days(s: &str) -> Option<i64> {
    let mut it = s.split('-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let d: i64 = it.next()?.parse().ok()?;
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = y_adj - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146097 + doe - 719468)
}

fn check_new_episodes_async(win: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let weak = win.as_weak();
    let st_arc = Arc::clone(state);
    let (rt_handle, client, cfg, series_ids, seen_keys, watched_map, progress_map) = {
        let st = state.lock().unwrap();
        let mut ids: Vec<i64> = Vec::new();
        for c in merged_favorites(&st)
            .into_iter()
            .chain(merged_watch_later(&st))
            .chain(merged_history(&st).into_iter().take(12))
        {
            if c.media_type == "tv"
                && c.id > 0
                && (c.source.is_empty() || c.source == "tmdb" || c.source == "cub")
                && !ids.contains(&c.id)
            {
                ids.push(c.id);
                if ids.len() >= 18 {
                    break;
                }
            }
        }
        (
            st.rt.handle().clone(),
            st.client.clone(),
            st.cfg.clone(),
            ids,
            st.lib.seen_episode_keys.clone(),
            st.lib.watched_episodes.clone(),
            st.lib.progress.clone(),
        )
    };

    win.set_notifs_loading(true);

    rt_handle.spawn(async move {
        let mut handles = Vec::new();
        for tid in series_ids {
            let c = client.clone();
            let cf = cfg.clone();
            handles.push(tokio::spawn(async move {
                api::tmdb::fetch_tv_latest_episode(&c, &cf, tid).await.ok().flatten()
            }));
        }

        let today_days = kinolampa_core::config::now_unix_secs() / 86400;
        let mut alerts = Vec::new();
        for h in handles {
            if let Ok(Some(al)) = h.await {
                let Some(air_days) = parse_ymd_days(&al.air_date) else { continue };
                let age = today_days - air_days;
                if !(0..=30).contains(&age) {
                    continue;
                }
                let key = format!("tv:{}", al.id);
                let ep_code = format!("S{}E{}", al.season, al.episode);
                let already_watched = watched_map
                    .get(&key)
                    .map(|v| v.iter().any(|x| x == &ep_code))
                    .unwrap_or(false)
                    || progress_map
                        .get(&key)
                        .map(|p| p.season > al.season || (p.season == al.season && p.episode > al.episode))
                        .unwrap_or(false);
                if already_watched {
                    continue;
                }
                alerts.push(al);
            }
        }
        alerts.sort_by(|a, b| b.air_date.cmp(&a.air_date));
        let dev_news = kinolampa_core::updater::fetch_dev_news(&client).await;
        let (seen_news, seen_keys) = {
            let st = st_arc.lock().unwrap();
            (st.cfg.seen_news_ids.clone(), st.lib.seen_episode_keys.clone())
        };

        let _ = slint::invoke_from_event_loop(move || {
            if let Some(w) = weak.upgrade() {
                w.set_notifs_loading(false);
                let mut any_unread = false;
                let mut ui_list: Vec<EpisodeNotifData> = dev_news
                    .into_iter()
                    .filter(|dn| !seen_news.iter().any(|s| s == &dn.id))
                    .map(|dn| {
                        any_unread = true;
                        EpisodeNotifData {
                            id: 0,
                            kind: SharedString::from("dev"),
                            title: SharedString::from(dn.title),
                            episode_label: SharedString::default(),
                            body: SharedString::from(dn.body),
                            air_date: SharedString::from(dn.date),
                            ep_key: SharedString::from(format!("dev:{}", dn.id)),
                            unread: true,
                        }
                    })
                    .collect();

                for al in alerts {
                    let ep_key = format!("{}:S{:02}E{:02}", al.id, al.season, al.episode);
                    if seen_keys.iter().any(|s| s == &ep_key) {
                        continue;
                    }
                    any_unread = true;
                    let ep_lbl = if al.ep_name.is_empty() {
                        format!("Сезон {} • Серия {}", al.season, al.episode)
                    } else {
                        format!("S{:02}E{:02} — {}", al.season, al.episode, al.ep_name)
                    };
                    ui_list.push(EpisodeNotifData {
                        id: al.id as i32,
                        kind: SharedString::from("ep"),
                        title: SharedString::from(al.title),
                        episode_label: SharedString::from(ep_lbl),
                        body: SharedString::default(),
                        air_date: SharedString::from(al.air_date),
                        ep_key: SharedString::from(ep_key),
                        unread: true,
                    });
                }
                w.set_has_unread_notifs(any_unread);
                w.set_episode_notifs(ModelRc::new(VecModel::from(ui_list)));
                let _ = st_arc;
            }
        });
    });
}

fn show_grid_cards(
    win: &MainWindow,
    state: &Arc<Mutex<AppState>>,
    title: &str,
    cards: Vec<MediaCard>,
    can_load_more: bool,
) {
    let weak = win.as_weak();
    let st_arc = Arc::clone(state);
    let title_s = title.to_string();
    let (rt_handle, client) = {
        let st = state.lock().unwrap();
        (st.rt.handle().clone(), st.client.clone())
    };

    rt_handle.spawn(async move {
        let urls: Vec<String> = cards.iter().map(|c| c.poster_url.clone()).collect();
        let imgs = fetch_images_batch(&client, urls, &st_arc).await;
        let progress_snap = st_arc.lock().unwrap().lib.progress.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(w) = weak.upgrade() {
                let slint_cards: Vec<CardData> = cards
                    .iter()
                    .map(|c| {
                        let p = imgs.get(&c.poster_url).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                        to_card_data_with_progress(c, p, &progress_snap)
                    })
                    .collect();
                w.set_grid_title(SharedString::from(title_s));
                w.set_grid_items(ModelRc::new(VecModel::from(slint_cards)));
                w.set_grid_can_load_more(can_load_more);
                w.set_is_loading(false);
                w.set_status_banner(SharedString::from(""));
            }
        });
    });
}

fn main() {
    let root = app_root_dir();
    logger::init(&root);
    logger::install_panic_hook(&root);
    let cfg = load_config(&root);
    logger::set_level(if cfg.log_level.eq_ignore_ascii_case("debug") {
        logger::LogLevel::Debug
    } else {
        logger::LogLevel::Info
    });
    logger::log(&format!("Root: {}, has_tmdb_key: {}", root.display(), !cfg.tmdb_api_key.trim().is_empty()));
    let lib = load_library(&root);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed to create tokio runtime");
    let client = api::http_client(cfg.timeout_sec);
    if cfg.auto_report_crashes {
        let c_crash = client.clone();
        let r_crash = root.clone();
        rt.spawn(async move {
            let _ = logger::send_pending_crash(&c_crash, "https://kinolampa-bot.npantyukhin.workers.dev", &r_crash).await;
        });
    }
    let mpv = MpvPlayer::new(&root).ok();
    let disk_cache = load_cache(&root);
    let init_cols = disk_cache
        .collections
        .as_ref()
        .map(|e| e.data.clone())
        .unwrap_or_default();
    let init_cats: HashMap<String, Vec<MediaCard>> = disk_cache
        .catalogs
        .iter()
        .map(|(k, v)| (k.clone(), v.data.clone()))
        .collect();
    let init_dets: HashMap<String, (models::MediaDetails, Option<api::kinopoisk::KpDetails>)> = disk_cache
        .details
        .iter()
        .map(|(k, v)| (k.clone(), v.data.clone()))
        .collect();
    let init_pers: HashMap<i64, models::PersonDetails> = disk_cache
        .persons
        .iter()
        .map(|(k, v)| (*k, v.data.clone()))
        .collect();
    let init_ai: HashMap<String, Vec<MediaCard>> = disk_cache
        .ai_recs
        .iter()
        .map(|(k, v)| (k.clone(), v.data.clone()))
        .collect();

    let state = Arc::new(Mutex::new(AppState {
        root: root.clone(),
        cfg: cfg.clone(),
        lib,
        client: client.clone(),
        rt,
        mpv,
        img_cache: HashMap::new(),
        current_torrents: Vec::new(),
        current_detail_card: None,
        audio_track_ids: Vec::new(),
        sub_track_ids: Vec::new(),
        last_player_activity: Instant::now(),
        grid_cards: Vec::new(),
        catalog_mode: "discover".to_string(),
        catalog_mtype: "movie".to_string(),
        catalog_sort: "popularity.desc".to_string(),
        catalog_genre: String::new(),
        catalog_origin: String::new(),
        catalog_query: String::new(),
        catalog_page: 1,
        catalog_col_id: 0,
        active_play_key: String::new(),
        active_play_magnet: String::new(),
        active_play_tor_title: String::new(),
        active_play_file_name: String::new(),
        active_play_file_idx: 1,
        pending_seek_sec: None,
        trending_cards: Vec::new(),
        selected_season: 1,
        selected_episode: 1,
        active_play_mtype: "movie".to_string(),
        active_series_files: Vec::new(),
        last_banner_text: String::new(),
        last_banner_at: Instant::now(),
        pending_series_track_apply: false,
        pending_cache_cleanup_magnet: None,
        in_collection_view: false,
        collections_cache: init_cols,
        catalog_cache: init_cats,
        details_cache: init_dets,
        person_cache: init_pers,
        ai_rec_cache: init_ai,
        sidebar_rec: None,
        sidebar_rec_pool: Vec::new(),
        sidebar_rec_idx: 0,
        sidebar_rec_sig: 0,
        prev_page_title: "Главная".to_string(),
        cub_favs_cache: Vec::new(),
        cub_wath_cache: Vec::new(),
        cub_hist_cache: Vec::new(),
        cub_favs_shown: 20,
        cub_wath_shown: 20,
        cub_hist_shown: 20,
        cub_active_profile_id: cfg.cub_profile_id,
        cub_profiles_cache: Vec::new(),
        cub_bookmark_ids: HashMap::new(),
        disk_cache,
        voice_cancel: None,
        detail_stack: Vec::new(),
        skip_detail_push: false,
        player_logs: Vec::new(),
        last_torrserve_stat: String::new(),
        last_mpv_cache_msg: String::new(),
        player_poll_gen: 0,
        player_bitrate_history: Vec::new(),
        last_torrserve_speed_mbps: 0.0,
        jacred_ranked_urls: cfg.jacred_urls.clone(),
    }));

    let win = MainWindow::new().expect("Failed to create MainWindow");
    sync_settings_to_ui(&win, &cfg);

    // Background startup ping of all JacRed servers to rank by lowest latency
    {
        let st_ping = Arc::clone(&state);
        let (rt_p, client_p, urls_p) = {
            let st = st_ping.lock().unwrap();
            let disabled = &st.cfg.jacred_disabled_urls;
            let active: Vec<String> = st
                .cfg
                .jacred_urls
                .iter()
                .filter(|u| !disabled.iter().any(|d| d.eq_ignore_ascii_case(u)))
                .cloned()
                .collect();
            (st.rt.handle().clone(), st.client.clone(), active)
        };
        rt_p.spawn(async move {
            let pings = api::jacred::ping_jacred_servers(&client_p, &urls_p).await;
            let ranked: Vec<String> = pings.iter().map(|r| r.url.clone()).collect();
            if !ranked.is_empty() {
                st_ping.lock().unwrap().jacred_ranked_urls = ranked;
            }
        });
    }
    win.set_search_history(ModelRc::new(VecModel::from(
        state
            .lock()
            .unwrap()
            .lib
            .search_history
            .iter()
            .map(|s| SharedString::from(s.as_str()))
            .collect::<Vec<_>>(),
    )));

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_refresh_sidebar_rec(move || {
            let Some(w) = weak.upgrade() else { return };
            let (next_card, rt_handle, client_c) = {
                let mut st = st_arc.lock().unwrap();
                if st.sidebar_rec_pool.is_empty() {
                    return;
                }
                st.sidebar_rec_idx = (st.sidebar_rec_idx + 1) % st.sidebar_rec_pool.len();
                let pick = st.sidebar_rec_pool[st.sidebar_rec_idx].clone();
                st.sidebar_rec = Some(pick.clone());
                (pick, st.rt.handle().clone(), st.client.clone())
            };
            let url = next_card.poster_url.clone();
            if url.is_empty() {
                w.set_sidebar_rec_card(to_card_data(&next_card, Image::default()));
                return;
            }
            let cached = st_arc.lock().unwrap().img_cache.get(&url).cloned();
            if let Some(buf) = cached {
                w.set_sidebar_rec_card(to_card_data(&next_card, Image::from_rgba8(buf)));
                return;
            }
            w.set_sidebar_rec_card(to_card_data(&next_card, Image::default()));
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            rt_handle.spawn(async move {
                let imgs = fetch_images_batch(&client_c, vec![url.clone()], &st2).await;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        let img = imgs.get(&url).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                        w2.set_sidebar_rec_card(to_card_data(&next_card, img));
                    }
                });
            });
        });
    }

    // Center window on primary monitor
    #[cfg(windows)]
    {
        if let Ok(lib_u32) = unsafe { libloading::Library::new("user32.dll") } {
            type FnGetSystemMetrics = unsafe extern "system" fn(i32) -> i32;
            if let Ok(gsm) = unsafe { lib_u32.get::<FnGetSystemMetrics>(b"GetSystemMetrics\0") } {
                let sw = unsafe { gsm(0) };
                let sh = unsafe { gsm(1) };
                let sf = win.window().scale_factor();
                let ww = (1360.0 * sf) as i32;
                let wh = (860.0 * sf) as i32;
                if sw > ww && sh > wh {
                    win.window().set_position(slint::PhysicalPosition::new((sw - ww) / 2, (sh - wh) / 2));
                }
            }
        }
    }

    // Check missing components on startup
    let has_torr = root.join("bin").join("TorrServer.exe").exists();
    let has_mpv = root.join("bin").join("libmpv-2.dll").exists();
    win.set_has_torrserver(has_torr);
    win.set_has_libmpv(has_mpv);
    win.set_use_external_player(cfg.use_external_player_only);
    if !cfg.first_run_done {
        win.set_show_setup_modal(true);
    }

    win.on_open_url(|url| {
        let u = url.to_string();
        if u.starts_with("https://") || u.starts_with("http://") {
            let _ = std::process::Command::new("cmd")
                .args(["/C", "start", "", &u])
                .spawn();
        }
    });

    // Start TorrServe in background
    {
        let weak = win.as_weak();
        let st_c = Arc::clone(&state);
        let (rt_handle, client_c, root_c, cfg_c) = {
            let st = state.lock().unwrap();
            (st.rt.handle().clone(), st.client.clone(), st.root.clone(), st.cfg.clone())
        };
        rt_handle.spawn(async move {
            let alive = torrserve::ensure_running(&client_c, &root_c, &cfg_c).await.is_ok();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = weak.upgrade() {
                    w.set_torrserve_alive(alive);
                    if alive {
                        refresh_cache_status_async(&w, &st_c);
                    }
                }
            });
        });
    }

    load_home_async(&win, &state);
    refresh_cache_status_async(&win, &state);

    // Hover Hero update for Trending row
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_hover_hero(move |card| {
            let Some(w) = weak.upgrade() else { return };
            if w.get_hero_card().id == card.id {
                return;
            }
            w.set_hero_card(card.clone());
            let id = card.id as i64;
            let (backdrop_url, cached_buf, rt_handle, client_c) = {
                let st = st_arc.lock().unwrap();
                let url = st
                    .trending_cards
                    .iter()
                    .find(|c| c.id == id)
                    .map(|c| c.backdrop_url.clone())
                    .unwrap_or_default();
                let buf = st.img_cache.get(&url).cloned();
                (url, buf, st.rt.handle().clone(), st.client.clone())
            };
            if let Some(buf) = cached_buf {
                w.set_hero_backdrop(Image::from_rgba8(buf));
            } else if !backdrop_url.is_empty() {
                let weak2 = weak.clone();
                let st2 = Arc::clone(&st_arc);
                rt_handle.spawn(async move {
                    let imgs = fetch_images_batch(&client_c, vec![backdrop_url.clone()], &st2).await;
                    if let Some(buf) = imgs.get(&backdrop_url).cloned() {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                if w2.get_hero_card().id == id as i32 {
                                    w2.set_hero_backdrop(Image::from_rgba8(buf));
                                }
                            }
                        });
                    }
                });
            }
        });
    }

    // Navigation
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_navigate(move |tab| {
            let Some(w) = weak.upgrade() else { return };
            let cur = w.get_active_tab().to_string();
            let tab_s = tab.to_string();
            if cur != tab_s && cur != "player" && cur != "details" {
                w.set_previous_tab(SharedString::from(cur.as_str()));
            }
            w.set_active_tab(tab.clone());
            w.set_grid_scroll_y(0.0);
            {
                let mut st = st_arc.lock().unwrap();
                st.in_collection_view = false;
                if tab_s != "details" && tab_s != "player" && tab_s != "person" {
                    st.detail_stack.clear();
                }
            }
            let title_label = match tab_s.as_str() {
                "home" => "Главная",
                "movies" => "Фильмы",
                "series" => "Сериалы",
                "collections" => "Коллекции",
                "favorites" => "Избранное",
                "watch_later" => "Смотреть позже",
                "history" => "История просмотров",
                "search" => "Поиск",
                "settings" => "Настройки",
                _ => "Kinolampa",
            };
            w.set_page_title(SharedString::from(title_label));
            if tab_s == "search" || tab_s == "settings" {
                w.set_is_loading(false);
            }
            if tab_s == "movies"
                || tab_s == "series"
                || tab_s == "collections"
                || tab_s == "favorites"
                || tab_s == "watch_later"
                || tab_s == "history"
            {
                w.set_grid_title(SharedString::from(title_label));
                w.set_grid_items(ModelRc::default());
                w.set_grid_can_load_more(false);
                w.set_is_loading(true);
            }
            if tab_s == "home" {
                load_home_async(&w, &st_arc);
            } else if tab_s == "movies" {
                w.set_catalog_sort(SharedString::from("newest"));
                w.set_catalog_origin(SharedString::from(""));
                w.set_catalog_genre(SharedString::from(""));
                let cached = st_arc.lock().unwrap().catalog_cache.get("cub:movies").cloned();
                if let Some(cached) = cached {
                    st_arc.lock().unwrap().grid_cards = cached.clone();
                    show_grid_cards(&w, &st_arc, "Релизы фильмов", cached, false);
                    return;
                }
                w.set_is_loading(true);
                let weak2 = weak.clone();
                let st2 = Arc::clone(&st_arc);
                let (rt_handle, client_c, cfg_c) = {
                    let st = st_arc.lock().unwrap();
                    (st.rt.handle().clone(), st.client.clone(), st.cfg.clone())
                };
                rt_handle.spawn(async move {
                    let items = match api::cub::fetch_releases(&client_c).await {
                        Ok(v) if !v.is_empty() => v,
                        _ => api::tmdb::fetch_fresh_releases(&client_c, &cfg_c, "movie").await.unwrap_or_default(),
                    };
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w2) = weak2.upgrade() {
                            {
                                let mut st = st2.lock().unwrap();
                                persist_catalog_cache(&mut st, "cub:movies".to_string(), items.clone());
                                st.grid_cards = items.clone();
                            }
                            show_grid_cards(&w2, &st2, "Релизы фильмов", items, false);
                        }
                    });
                });
            } else if tab_s == "series" {
                w.set_catalog_sort(SharedString::from("popularity.desc"));
                w.set_catalog_origin(SharedString::from(""));
                w.set_catalog_genre(SharedString::from(""));
                {
                    let mut st = st_arc.lock().unwrap();
                    st.catalog_mode = "cub_series".to_string();
                    st.catalog_page = 1;
                }
                let cached = st_arc.lock().unwrap().catalog_cache.get("cub:series").cloned();
                if let Some(cached) = cached {
                    let pages = ((cached.len() as u32) / 20).max(1);
                    let mut st = st_arc.lock().unwrap();
                    st.catalog_page = pages;
                    st.grid_cards = cached.clone();
                    drop(st);
                    let can_more = cached.len() >= 15;
                    show_grid_cards(&w, &st_arc, "Топ сериалов", cached, can_more);
                    return;
                }
                w.set_is_loading(true);
                let weak2 = weak.clone();
                let st2 = Arc::clone(&st_arc);
                let (rt_handle, client_c, cfg_c) = {
                    let st = st_arc.lock().unwrap();
                    (st.rt.handle().clone(), st.client.clone(), st.cfg.clone())
                };
                rt_handle.spawn(async move {
                    let items = match api::cub::fetch_top_fire(&client_c, "tv", 1).await {
                        Ok(v) if !v.is_empty() => v,
                        _ => api::tmdb::fetch_fresh_releases(&client_c, &cfg_c, "tv").await.unwrap_or_default(),
                    };
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w2) = weak2.upgrade() {
                            let can_more = items.len() >= 15;
                            {
                                let mut st = st2.lock().unwrap();
                                persist_catalog_cache(&mut st, "cub:series".to_string(), items.clone());
                                st.grid_cards = items.clone();
                            }
                            show_grid_cards(&w2, &st2, "Топ сериалов", items, can_more);
                        }
                    });
                });
            } else if tab_s == "collections" {
                {
                    let mut st = st_arc.lock().unwrap();
                    st.catalog_mode = "cub_collections".to_string();
                    st.catalog_page = 1;
                }
                let cached = st_arc.lock().unwrap().collections_cache.clone();
                if !cached.is_empty() {
                    let pages = ((cached.len() as u32) / 20).max(1);
                    let mut st = st_arc.lock().unwrap();
                    st.catalog_page = pages;
                    st.grid_cards = cached.clone();
                    drop(st);
                    let can_more = cached.len() >= 15;
                    show_grid_cards(&w, &st_arc, "Коллекции", cached, can_more);
                    return;
                }
                w.set_is_loading(true);
                let weak2 = weak.clone();
                let st2 = Arc::clone(&st_arc);
                let (rt_handle, client_c) = {
                    let st = st_arc.lock().unwrap();
                    (st.rt.handle().clone(), st.client.clone())
                };
                rt_handle.spawn(async move {
                    if let Ok(items) = api::cub::fetch_collections(&client_c, 1).await {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                let can_more = items.len() >= 15;
                                {
                                    let mut st = st2.lock().unwrap();
                                    persist_collections_cache(&mut st, items.clone());
                                    st.grid_cards = items.clone();
                                }
                                show_grid_cards(&w2, &st2, "Коллекции", items, can_more);
                            }
                        });
                    }
                });
            } else if tab_s == "favorites" {
                st_arc.lock().unwrap().cub_favs_shown = 20;
                show_favorites_page(&w, &st_arc);
            } else if tab_s == "watch_later" {
                st_arc.lock().unwrap().cub_wath_shown = 20;
                show_watch_later_page(&w, &st_arc);
            } else if tab_s == "history" {
                st_arc.lock().unwrap().cub_hist_shown = 20;
                show_history_page(&w, &st_arc);
            }
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_go_back(move || {
            let Some(w) = weak.upgrade() else { return };
            let cur = w.get_active_tab().to_string();
            if cur == "person" {
                w.set_active_tab(SharedString::from("details"));
                w.set_page_title(w.get_detail_card().title);
            } else if cur == "details" {
                let popped = st_arc.lock().unwrap().detail_stack.pop();
                if let Some(prev_card) = popped {
                    let poster = st_arc
                        .lock()
                        .unwrap()
                        .img_cache
                        .get(&prev_card.poster_url)
                        .map(|b| Image::from_rgba8(b.clone()))
                        .unwrap_or_default();
                    let cd = to_card_data(&prev_card, poster);
                    st_arc.lock().unwrap().skip_detail_push = true;
                    w.invoke_open_card(cd);
                    return;
                }
                let prev = w.get_previous_tab().to_string();
                let target = if prev.is_empty() || prev == "details" || prev == "player" {
                    "home"
                } else {
                    prev.as_str()
                };
                let prev_title = st_arc.lock().unwrap().prev_page_title.clone();
                w.set_active_tab(SharedString::from(target));
                if !prev_title.is_empty() {
                    w.set_page_title(SharedString::from(prev_title.as_str()));
                }
            } else if cur == "collections" {
                let cached = {
                    let mut st = st_arc.lock().unwrap();
                    if st.in_collection_view {
                        st.in_collection_view = false;
                        Some(st.collections_cache.clone())
                    } else {
                        None
                    }
                };
                if let Some(cols) = cached {
                    w.set_page_title(SharedString::from("Коллекции"));
                    w.set_grid_scroll_y(0.0);
                    if !cols.is_empty() {
                        st_arc.lock().unwrap().grid_cards = cols.clone();
                        show_grid_cards(&w, &st_arc, "Коллекции", cols, false);
                    } else {
                        w.invoke_navigate(SharedString::from("collections"));
                    }
                } else {
                    w.invoke_navigate(SharedString::from("home"));
                }
            } else if cur != "home" {
                w.invoke_navigate(SharedString::from("home"));
            }
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_open_row_more(move |which| {
            let Some(w) = weak.upgrade() else { return };
            let which_s = which.to_string();
            w.set_previous_tab(SharedString::from("home"));
            w.set_grid_items(ModelRc::default());
            w.set_grid_can_load_more(false);
            w.set_is_loading(true);
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c, cfg_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.cfg.clone())
            };
            if which_s == "collections" {
                w.set_active_tab(SharedString::from("collections"));
                w.set_page_title(SharedString::from("Коллекции"));
                {
                    let mut st = st_arc.lock().unwrap();
                    st.catalog_mode = "cub_collections".to_string();
                    st.catalog_page = 1;
                }
                rt_handle.spawn(async move {
                    if let Ok(items) = api::cub::fetch_collections(&client_c, 1).await {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                let can_more = items.len() >= 15;
                                st2.lock().unwrap().grid_cards = items.clone();
                                show_grid_cards(&w2, &st2, "Все коллекции", items, can_more);
                            }
                        });
                    }
                });
            } else if which_s == "top_series" {
                w.set_active_tab(SharedString::from("series"));
                w.set_page_title(SharedString::from("Топ сериалов"));
                {
                    let mut st = st_arc.lock().unwrap();
                    st.catalog_mode = "cub_series".to_string();
                    st.catalog_page = 1;
                }
                rt_handle.spawn(async move {
                    let items = match api::cub::fetch_top_fire(&client_c, "tv", 1).await {
                        Ok(v) if !v.is_empty() => v,
                        _ => api::tmdb::fetch_fresh_releases(&client_c, &cfg_c, "tv").await.unwrap_or_default(),
                    };
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w2) = weak2.upgrade() {
                            let can_more = items.len() >= 15;
                            st2.lock().unwrap().grid_cards = items.clone();
                            show_grid_cards(&w2, &st2, "Топ сериалов", items, can_more);
                        }
                    });
                });
            } else {
                w.set_active_tab(SharedString::from("movies"));
                w.set_page_title(SharedString::from("Релизы"));
                rt_handle.spawn(async move {
                    let items = match api::cub::fetch_releases(&client_c).await {
                        Ok(v) if !v.is_empty() => v,
                        _ => api::tmdb::fetch_fresh_releases(&client_c, &cfg_c, "movie").await.unwrap_or_default(),
                    };
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w2) = weak2.upgrade() {
                            st2.lock().unwrap().grid_cards = items.clone();
                            show_grid_cards(&w2, &st2, "Релизы", items, false);
                        }
                    });
                });
            }
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_remove_from_history(move |card| {
            let Some(w) = weak.upgrade() else { return };
            let id = card.id as i64;
            let mtype = card.media_type.to_string();
            let key = format!("{mtype}:{id}");
            let (rt_handle, client_c, tok, pid, known_ids) = {
                let mut st = st_arc.lock().unwrap();
                st.lib.history.retain(|h| !(h.id == id && h.media_type == mtype));
                st.cub_hist_cache.retain(|h| !(h.id == id && h.media_type == mtype));
                let known_ids = st.cub_bookmark_ids.remove(&("history".to_string(), id)).unwrap_or_default();
                st.lib.progress.remove(&key);
                st.lib.watched_episodes.remove(&key);
                let _ = save_library(&st.root, &st.lib);
                (
                    st.rt.handle().clone(),
                    st.client.clone(),
                    st.cfg.cub_token.clone(),
                    st.cub_active_profile_id,
                    known_ids,
                )
            };
            if !tok.trim().is_empty() {
                rt_handle.spawn(async move {
                    let _ = api::cub::cub_remove_bookmark(
                        &client_c,
                        &tok,
                        if pid > 0 { Some(pid) } else { None },
                        "history",
                        id,
                        known_ids,
                    )
                    .await;
                });
            }
            if w.get_active_tab() == "history" {
                show_history_page(&w, &st_arc);
            } else {
                load_home_async(&w, &st_arc);
            }
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_remove_from_favorites(move |card| {
            let Some(w) = weak.upgrade() else { return };
            let id = card.id as i64;
            let mtype = card.media_type.to_string();
            let (rt_handle, client_c, tok, pid, known_ids) = {
                let mut st = st_arc.lock().unwrap();
                st.lib.favorites.retain(|f| !(f.id == id && f.media_type == mtype));
                st.cub_favs_cache.retain(|f| !(f.id == id && f.media_type == mtype));
                let known_ids = st.cub_bookmark_ids.remove(&("book".to_string(), id)).unwrap_or_default();
                let _ = save_library(&st.root, &st.lib);
                (
                    st.rt.handle().clone(),
                    st.client.clone(),
                    st.cfg.cub_token.clone(),
                    st.cub_active_profile_id,
                    known_ids,
                )
            };
            if !tok.trim().is_empty() {
                rt_handle.spawn(async move {
                    let _ = api::cub::cub_remove_bookmark(
                        &client_c,
                        &tok,
                        if pid > 0 { Some(pid) } else { None },
                        "book",
                        id,
                        known_ids,
                    )
                    .await;
                });
            }
            show_favorites_page(&w, &st_arc);
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_remove_from_watch_later(move |card| {
            let Some(w) = weak.upgrade() else { return };
            let id = card.id as i64;
            let mtype = card.media_type.to_string();
            let (rt_handle, client_c, tok, pid, known_ids) = {
                let mut st = st_arc.lock().unwrap();
                st.lib.watch_later.retain(|f| !(f.id == id && f.media_type == mtype));
                st.cub_wath_cache.retain(|f| !(f.id == id && f.media_type == mtype));
                let known_ids = st.cub_bookmark_ids.remove(&("wath".to_string(), id)).unwrap_or_default();
                let _ = save_library(&st.root, &st.lib);
                (
                    st.rt.handle().clone(),
                    st.client.clone(),
                    st.cfg.cub_token.clone(),
                    st.cub_active_profile_id,
                    known_ids,
                )
            };
            if !tok.trim().is_empty() {
                rt_handle.spawn(async move {
                    let _ = api::cub::cub_remove_bookmark(
                        &client_c,
                        &tok,
                        if pid > 0 { Some(pid) } else { None },
                        "wath",
                        id,
                        known_ids,
                    )
                    .await;
                });
            }
            show_watch_later_page(&w, &st_arc);
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_start_voice_search(move || {
            let Some(w) = weak.upgrade() else { return };
            if w.get_voice_listening() {
                if let Some(cancel) = st_arc.lock().unwrap().voice_cancel.as_ref() {
                    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                return;
            }
            let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (rt_handle, client_c, root_c) = {
                let mut st = st_arc.lock().unwrap();
                st.voice_cancel = Some(Arc::clone(&cancel));
                (st.rt.handle().clone(), st.client.clone(), st.root.clone())
            };
            w.set_voice_listening(true);
            w.set_search_query(SharedString::from(""));
            w.set_status_banner(SharedString::from(if voice::is_vosk_ready(&root_c) {
                "Слушаю... Назовите фильм или сериал"
            } else {
                "Подготовка голосового поиска Vosk (первый запуск)..."
            }));
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            rt_handle.spawn(async move {
                if !voice::is_vosk_ready(&root_c) {
                    let weak_dl = weak2.clone();
                    let dl_res = voice::ensure_vosk_installed(&client_c, &root_c, |msg| {
                        let m = msg.to_string();
                        let w_dl = weak_dl.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = w_dl.upgrade() {
                                w.set_status_banner(SharedString::from(m));
                            }
                        });
                    })
                    .await;
                    if let Err(e) = dl_res {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = weak2.upgrade() {
                                w.set_voice_listening(false);
                                w.set_status_banner(SharedString::from(e));
                            }
                        });
                        return;
                    }
                    let w_ready = weak2.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = w_ready.upgrade() {
                            w.set_status_banner(SharedString::from("Слушаю... Назовите фильм или сериал"));
                        }
                    });
                }

                let weak_p = weak2.clone();
                let root_rec = root_c.clone();
                let rec_res = tokio::task::spawn_blocking(move || {
                    voice::listen_and_recognize(&root_rec, cancel, |partial| {
                        let p = partial.to_string();
                        let w_p = weak_p.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = w_p.upgrade() {
                                w.set_search_query(SharedString::from(p));
                            }
                        });
                    })
                })
                .await;

                let _ = slint::invoke_from_event_loop(move || {
                    st2.lock().unwrap().voice_cancel = None;
                    if let Some(w) = weak2.upgrade() {
                        w.set_voice_listening(false);
                        match rec_res {
                            Ok(Ok(text)) => {
                                let q = text.trim().to_string();
                                if q.is_empty() {
                                    w.set_status_banner(SharedString::from("Речь не распознана"));
                                } else {
                                    w.set_search_query(SharedString::from(q.as_str()));
                                    w.set_status_banner(SharedString::from(""));
                                    if w.get_search_source() == "ai" {
                                        w.invoke_ai_search_submitted(SharedString::from(q));
                                    } else {
                                        w.invoke_search_submitted(SharedString::from(q));
                                    }
                                }
                            }
                            Ok(Err(e)) => w.set_status_banner(SharedString::from(e)),
                            Err(e) => w.set_status_banner(SharedString::from(format!("Ошибка голоса: {e}"))),
                        }
                    }
                });
            });
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_clear_search_history(move || {
            {
                let mut st = st_arc.lock().unwrap();
                st.lib.search_history.clear();
                let _ = save_library(&st.root, &st.lib);
            }
            if let Some(w) = weak.upgrade() {
                w.set_search_history(ModelRc::default());
            }
        });
    }

    // Catalog / Discover
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_load_catalog(move |mtype, sort, genre, origin, page| {
            let Some(w) = weak.upgrade() else { return };
            w.set_catalog_sort(sort.clone());
            w.set_catalog_genre(genre.clone());
            w.set_catalog_origin(origin.clone());

            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let mtype_s = mtype.to_string();
            let sort_s = sort.to_string();
            let genre_s = genre.to_string();
            let origin_s = origin.to_string();
            let title_s = if sort_s == "kp_top250" {
                if mtype_s == "movie" { "ТОП 250 Фильмов (Кинопоиск)" } else { "ТОП 250 Сериалов (Кинопоиск)" }
            } else if mtype_s == "movie" {
                "Фильмы"
            } else {
                "Сериалы"
            };

            let cache_key = format!("disc:{mtype_s}:{sort_s}:{genre_s}:{origin_s}:{page}");
            if page <= 1 {
                let cached = st_arc.lock().unwrap().catalog_cache.get(&cache_key).cloned();
                if let Some(cached) = cached {
                    let can_more = !cached.is_empty() && cached.len() >= 15;
                    st_arc.lock().unwrap().grid_cards = cached.clone();
                    show_grid_cards(&w, &st_arc, title_s, cached, can_more);
                    return;
                }
            }

            w.set_is_loading(true);
            w.set_status_banner(SharedString::from("Загрузка каталога..."));
            let (rt_handle, client_c, cfg_c) = {
                let mut st = st_arc.lock().unwrap();
                st.catalog_mode = "discover".to_string();
                st.catalog_mtype = mtype_s.clone();
                st.catalog_sort = sort_s.clone();
                st.catalog_genre = genre_s.clone();
                st.catalog_origin = origin_s.clone();
                st.catalog_page = page as u32;
                (st.rt.handle().clone(), st.client.clone(), st.cfg.clone())
            };
            rt_handle.spawn(async move {
                let res = if sort_s == "kp_top250" {
                    api::kinopoisk::fetch_kp_top250(&client_c, &cfg_c, &mtype_s, page as u32).await
                } else {
                    api::tmdb::fetch_discover(&client_c, &cfg_c, &mtype_s, &sort_s, &genre_s, &origin_s, page as u32).await
                };
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        match res {
                            Ok(cards) => {
                                let can_more = !cards.is_empty() && cards.len() >= 15;
                                let combined = {
                                    let mut st = st2.lock().unwrap();
                                    if page <= 1 {
                                        persist_catalog_cache(&mut st, cache_key, cards.clone());
                                        st.grid_cards = cards;
                                    } else {
                                        st.grid_cards.extend(cards);
                                    }
                                    st.grid_cards.clone()
                                };
                                show_grid_cards(&w2, &st2, title_s, combined, can_more && st2.lock().unwrap().grid_cards.len() < 120);
                            }
                            Err(e) => {
                                w2.set_is_loading(false);
                                w2.set_status_banner(SharedString::from(format!("Ошибка: {e}")));
                            }
                        }
                    }
                });
            });
        });
    }

    // Load More (Pagination)
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_load_more(move || {
            let Some(w) = weak.upgrade() else { return };
            let cur_tab = w.get_active_tab().to_string();
            if cur_tab == "favorites" {
                st_arc.lock().unwrap().cub_favs_shown += 20;
                show_favorites_page(&w, &st_arc);
                return;
            }
            if cur_tab == "watch_later" {
                st_arc.lock().unwrap().cub_wath_shown += 20;
                show_watch_later_page(&w, &st_arc);
                return;
            }
            if cur_tab == "history" {
                st_arc.lock().unwrap().cub_hist_shown += 20;
                show_history_page(&w, &st_arc);
                return;
            }
            let (mode, mtype, sort, genre, origin, query, next_page, col_id, rt_handle, client_c, cfg_c) = {
                let mut st = st_arc.lock().unwrap();
                st.catalog_page += 1;
                (
                    st.catalog_mode.clone(),
                    st.catalog_mtype.clone(),
                    st.catalog_sort.clone(),
                    st.catalog_genre.clone(),
                    st.catalog_origin.clone(),
                    st.catalog_query.clone(),
                    st.catalog_page,
                    st.catalog_col_id,
                    st.rt.handle().clone(),
                    st.client.clone(),
                    st.cfg.clone(),
                )
            };
            w.set_is_loading(true);
            let title_s = w.get_grid_title().to_string();
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            rt_handle.spawn(async move {
                let res = if mode == "search" {
                    api::tmdb::search_multi(&client_c, &cfg_c, &query, next_page).await
                } else if mode == "cub_series" {
                    api::cub::fetch_top_fire(&client_c, "tv", next_page).await
                } else if mode == "cub_collections" {
                    api::cub::fetch_collections(&client_c, next_page).await
                } else if mode == "cub_collection_view" {
                    api::cub::fetch_collection_items(&client_c, col_id, next_page).await
                } else if sort == "kp_top250" {
                    api::kinopoisk::fetch_kp_top250(&client_c, &cfg_c, &mtype, next_page).await
                } else {
                    api::tmdb::fetch_discover(&client_c, &cfg_c, &mtype, &sort, &genre, &origin, next_page).await
                };
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        match res {
                            Ok(cards) => {
                                let can_more = if mode == "cub_collection_view" {
                                    !cards.is_empty() && cards.len() >= 10
                                } else {
                                    !cards.is_empty() && cards.len() >= 15
                                };
                                let combined = {
                                    let mut st = st2.lock().unwrap();
                                    let mut added = 0usize;
                                    for c in cards {
                                        if !st.grid_cards.iter().any(|x| x.id == c.id && x.media_type == c.media_type) {
                                            st.grid_cards.push(c);
                                            added += 1;
                                        }
                                    }
                                    let cur = st.grid_cards.clone();
                                    if added > 0 {
                                        if mode == "cub_series" {
                                            persist_catalog_cache(&mut st, "cub:series".to_string(), cur.clone());
                                        } else if mode == "cub_collections" {
                                            persist_collections_cache(&mut st, cur.clone());
                                        } else if mode == "cub_collection_view" {
                                            persist_catalog_cache(&mut st, format!("col:{col_id}"), cur.clone());
                                        }
                                    }
                                    cur
                                };
                                let allow_more = if mode.starts_with("cub_") {
                                    can_more
                                } else {
                                    can_more && combined.len() < 120
                                };
                                show_grid_cards(&w2, &st2, &title_s, combined, allow_more);
                            }
                            Err(e) => {
                                w2.set_is_loading(false);
                                w2.set_status_banner(SharedString::from(format!("Ошибка: {e}")));
                            }
                        }
                    }
                });
            });
        });
    }

    // Search (TMDB)
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_search_submitted(move |query| {
            let Some(w) = weak.upgrade() else { return };
            let q = query.trim().to_string();
            if q.is_empty() {
                return;
            }
            w.set_active_tab(SharedString::from("search"));
            w.set_page_title(SharedString::from("Поиск"));
            w.set_search_source(SharedString::from("tmdb"));
            w.set_is_loading(true);
            w.set_search_movies(ModelRc::default());
            w.set_search_series(ModelRc::default());
            w.set_status_banner(SharedString::from(format!("Поиск: {q}...")));
            push_search_history(&w, &st_arc, &q);

            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c, cfg_c) = {
                let mut st = st_arc.lock().unwrap();
                st.catalog_mode = "search".to_string();
                st.catalog_query = q.clone();
                st.catalog_page = 1;
                (st.rt.handle().clone(), st.client.clone(), st.cfg.clone())
            };
            rt_handle.spawn(async move {
                let res = api::tmdb::search_multi(&client_c, &cfg_c, &q, 1).await;
                match res {
                    Ok(cards) => {
                        let urls: Vec<String> = cards.iter().map(|c| c.poster_url.clone()).collect();
                        let imgs = fetch_images_batch(&client_c, urls, &st2).await;
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                let mut movs = Vec::new();
                                let mut tvs = Vec::new();
                                for c in &cards {
                                    let p = imgs.get(&c.poster_url).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                                    let cd = to_card_data(c, p);
                                    if c.media_type == "tv" { tvs.push(cd); } else { movs.push(cd); }
                                }
                                w2.set_search_movies(ModelRc::new(VecModel::from(movs)));
                                w2.set_search_series(ModelRc::new(VecModel::from(tvs)));
                                w2.set_is_loading(false);
                                w2.set_status_banner(SharedString::from(""));
                            }
                        });
                    }
                    Err(e) => {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                w2.set_is_loading(false);
                                w2.set_status_banner(SharedString::from(format!("Ошибка поиска: {e}")));
                            }
                        });
                    }
                }
            });
        });
    }

    // AI Search (CUB)
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_ai_search_submitted(move |query| {
            let Some(w) = weak.upgrade() else { return };
            let q = query.trim().to_string();
            if q.is_empty() {
                return;
            }
            w.set_active_tab(SharedString::from("search"));
            w.set_page_title(SharedString::from("Поиск"));
            w.set_search_source(SharedString::from("ai"));
            w.set_is_loading(true);
            w.set_search_movies(ModelRc::default());
            w.set_search_series(ModelRc::default());
            w.set_status_banner(SharedString::from(format!("AI подбирает фильмы: {q}...")));
            push_search_history(&w, &st_arc, &q);
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c, cfg_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.cfg.clone())
            };
            rt_handle.spawn(async move {
                let res = api::ai::ai_search_bot(&client_c, &cfg_c, &q).await;
                match res {
                    Ok(cards) => {
                        let urls: Vec<String> = cards.iter().map(|c| c.poster_url.clone()).collect();
                        let imgs = fetch_images_batch(&client_c, urls, &st2).await;
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                let mut movs = Vec::new();
                                let mut tvs = Vec::new();
                                for c in &cards {
                                    let p = imgs.get(&c.poster_url).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                                    let cd = to_card_data(c, p);
                                    if c.media_type == "tv" { tvs.push(cd); } else { movs.push(cd); }
                                }
                                w2.set_search_movies(ModelRc::new(VecModel::from(movs)));
                                w2.set_search_series(ModelRc::new(VecModel::from(tvs)));
                                w2.set_is_loading(false);
                                w2.set_status_banner(SharedString::from(""));
                            }
                        });
                    }
                    Err(e) => {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                w2.set_is_loading(false);
                                w2.set_status_banner(SharedString::from(format!("AI-поиск: {e}")));
                            }
                        });
                    }
                }
            });
        });
    }

    // AI Recommendations in Details ("Похожие")
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_load_ai_recommend(move || {
            let Some(w) = weak.upgrade() else { return };
            let card = w.get_detail_card();
            let id = card.id as i64;
            let mtype = card.media_type.to_string();
            let key = format!("{mtype}:{id}");
            let cached_recs = st_arc.lock().unwrap().ai_rec_cache.get(&key).cloned();
            w.set_detail_ai_recs_error(SharedString::from(""));
            if cached_recs.is_none() {
                w.set_detail_ai_recs_loading(true);
                w.set_detail_ai_recs(ModelRc::default());
            }
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c, token) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.cfg.cub_token.clone())
            };
            rt_handle.spawn(async move {
                let res = if let Some(c) = cached_recs {
                    Ok(c)
                } else {
                    api::cub::ai_recommend(&client_c, &token, id, &mtype).await
                };
                match res {
                    Ok(cards) => {
                        persist_ai_rec_cache(&mut st2.lock().unwrap(), key, cards.clone());
                        let urls: Vec<String> = cards.iter().map(|c| c.poster_url.clone()).collect();
                        let imgs = fetch_images_batch(&client_c, urls, &st2).await;
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                w2.set_detail_ai_recs_loading(false);
                                let ui_cards: Vec<CardData> = cards
                                    .iter()
                                    .map(|c| {
                                        let p = imgs
                                            .get(&c.poster_url)
                                            .map(|b| Image::from_rgba8(b.clone()))
                                            .unwrap_or_default();
                                        to_card_data(c, p)
                                    })
                                    .collect();
                                w2.set_detail_ai_recs(ModelRc::new(VecModel::from(ui_cards)));
                            }
                        });
                    }
                    Err(e) => {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                w2.set_detail_ai_recs_loading(false);
                                w2.set_detail_ai_recs_error(SharedString::from(e.as_str()));
                            }
                        });
                    }
                }
            });
        });
    }

    // CUB Device Login (by code)
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_cub_device_login(move || {
            let Some(w) = weak.upgrade() else { return };
            w.set_cub_auth_status(SharedString::from("Запрос кода у CUB..."));
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone())
            };
            rt_handle.spawn(async move {
                match api::cub::request_device_code(&client_c).await {
                    Ok(dc) => {
                        let ucode = dc.user_code.clone();
                        let vuri = dc.verification_uri.clone();
                        let w_c = weak2.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = w_c.upgrade() {
                                w2.set_cub_device_code(SharedString::from(ucode.as_str()));
                                w2.set_cub_verify_url(SharedString::from(vuri.as_str()));
                                if let Some((qw, qh, qbuf)) = kinolampa_core::qr::render_qr_rgba(&vuri, 6) {
                                    let pb = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&qbuf, qw, qh);
                                    w2.set_qr_cub_verify(slint::Image::from_rgba8(pb));
                                }
                                w2.set_cub_auth_status(SharedString::from("Ожидание подтверждения на сайте..."));
                            }
                        });
                        let mut wait_sec = dc.interval;
                        for _ in 0..120 {
                            tokio::time::sleep(std::time::Duration::from_secs(wait_sec)).await;
                            match api::cub::poll_device_token(&client_c, &dc.device_code).await {
                                Ok(api::cub::CubPollResult::Pending) => {}
                                Ok(api::cub::CubPollResult::SlowDown(iv)) => {
                                    wait_sec = iv.max(5);
                                }
                                Ok(api::cub::CubPollResult::Approved { token, email }) => {
                                    {
                                        let mut st = st2.lock().unwrap();
                                        st.cfg.cub_token = token.clone();
                                        st.cfg.cub_email = email.clone();
                                        let _ = save_config(&st.root, &st.cfg);
                                    }
                                    let w_c = weak2.clone();
                                    let _ = slint::invoke_from_event_loop(move || {
                                        if let Some(w2) = w_c.upgrade() {
                                            w2.set_cfg_cub_email(SharedString::from(email.as_str()));
                                            w2.set_cfg_cub_token(SharedString::from(token.as_str()));
                                            w2.set_cub_device_code(SharedString::from(""));
                                            w2.set_cub_verify_url(SharedString::from(""));
                                            w2.set_cub_auth_status(SharedString::from(""));
                                            w2.set_status_banner(SharedString::from("Аккаунт CUB успешно подключён!"));
                                        }
                                    });
                                    return;
                                }
                                Ok(api::cub::CubPollResult::Rejected(msg)) => {
                                    let w_c = weak2.clone();
                                    let _ = slint::invoke_from_event_loop(move || {
                                        if let Some(w2) = w_c.upgrade() {
                                            w2.set_cub_device_code(SharedString::from(""));
                                            w2.set_cub_auth_status(SharedString::from(msg.as_str()));
                                        }
                                    });
                                    return;
                                }
                                Err(_) => {}
                            }
                        }
                    }
                    Err(e) => {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                w2.set_cub_auth_status(SharedString::from(format!("Ошибка: {e}")));
                            }
                        });
                    }
                }
            });
        });
    }

    // Open Person Card (Director / Actor)
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_open_person(move |per| {
            let Some(w) = weak.upgrade() else { return };
            let pid = per.id as i64;
            if pid <= 0 {
                return;
            }
            w.set_active_tab(SharedString::from("person"));
            w.set_person_scroll_y(0.0);
            w.set_page_title(per.name.clone());
            w.set_person_name(per.name.clone());
            w.set_person_photo(per.photo.clone());
            w.set_person_birthday(SharedString::from(""));
            w.set_person_place(SharedString::from(""));
            w.set_person_bio(SharedString::from(""));
            w.set_person_movies(ModelRc::default());
            w.set_person_series(ModelRc::default());
            let cached_per = st_arc.lock().unwrap().person_cache.get(&pid).cloned();
            if cached_per.is_none() {
                w.set_is_loading(true);
            }

            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c, cfg_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.cfg.clone())
            };
            rt_handle.spawn(async move {
                let pd_opt = if let Some(p) = cached_per {
                    Some(p)
                } else if let Ok(p) = api::tmdb::fetch_person_details(&client_c, &cfg_c, pid).await {
                    persist_person_cache(&mut st2.lock().unwrap(), pid, p.clone());
                    Some(p)
                } else {
                    None
                };
                if let Some(pd) = pd_opt {
                    let mut urls = Vec::new();
                    if !pd.photo_url.is_empty() {
                        urls.push(pd.photo_url.clone());
                    }
                    for c in &pd.credits {
                        if !c.poster_url.is_empty() {
                            urls.push(c.poster_url.clone());
                        }
                    }
                    let imgs = fetch_images_batch(&client_c, urls, &st2).await;
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w2) = weak2.upgrade() {
                            if let Some(buf) = imgs.get(&pd.photo_url) {
                                w2.set_person_photo(Image::from_rgba8(buf.clone()));
                            }
                            w2.set_person_name(SharedString::from(pd.name.as_str()));
                            w2.set_person_birthday(SharedString::from(pd.birthday.as_str()));
                            w2.set_person_place(SharedString::from(pd.place_of_birth.as_str()));
                            w2.set_person_bio(SharedString::from(pd.biography.as_str()));
                            let mut movs = Vec::new();
                            let mut tvs = Vec::new();
                            for c in &pd.credits {
                                let p = imgs.get(&c.poster_url).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                                let cd = to_card_data(c, p);
                                if c.media_type == "tv" {
                                    tvs.push(cd);
                                } else {
                                    movs.push(cd);
                                }
                            }
                            w2.set_person_movies(ModelRc::new(VecModel::from(movs)));
                            w2.set_person_series(ModelRc::new(VecModel::from(tvs)));
                            w2.set_is_loading(false);
                        }
                    });
                } else {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w2) = weak2.upgrade() {
                            w2.set_is_loading(false);
                        }
                    });
                }
            });
        });
    }

    // Open Card Details
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_open_card(move |card| {
            let Some(w) = weak.upgrade() else { return };
            if card.media_type == "collection" {
                let col_id = card.id as i64;
                let col_title = card.title.to_string();
                let cur = w.get_active_tab();
                if cur != "collections" {
                    w.set_previous_tab(cur);
                }
                {
                    let mut st = st_arc.lock().unwrap();
                    st.in_collection_view = true;
                    st.prev_page_title = "Коллекции".to_string();
                    st.catalog_mode = "cub_collection_view".to_string();
                    st.catalog_col_id = col_id;
                    st.catalog_page = 1;
                }
                w.set_active_tab(SharedString::from("collections"));
                w.set_grid_scroll_y(0.0);
                w.set_page_title(SharedString::from(col_title.as_str()));
                w.set_grid_title(SharedString::from(col_title.as_str()));
                w.set_grid_items(ModelRc::default());
                w.set_grid_can_load_more(false);
                w.set_is_loading(true);
                let col_key = format!("col:{col_id}");
                let cached = st_arc.lock().unwrap().catalog_cache.get(&col_key).cloned();
                if let Some(cached) = cached {
                    let pages = ((cached.len() as u32) / 16).max(1);
                    let mut st = st_arc.lock().unwrap();
                    st.catalog_page = pages;
                    st.grid_cards = cached.clone();
                    drop(st);
                    let can_more = cached.len() >= 10;
                    show_grid_cards(&w, &st_arc, &col_title, cached, can_more);
                    return;
                }
                w.set_is_loading(true);
                let weak2 = weak.clone();
                let st2 = Arc::clone(&st_arc);
                let (rt_handle, client_c) = {
                    let st = st_arc.lock().unwrap();
                    (st.rt.handle().clone(), st.client.clone())
                };
                rt_handle.spawn(async move {
                    if let Ok(items) = api::cub::fetch_collection_items(&client_c, col_id, 1).await {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                let can_more = items.len() >= 10;
                                {
                                    let mut st = st2.lock().unwrap();
                                    persist_catalog_cache(&mut st, col_key, items.clone());
                                    st.grid_cards = items.clone();
                                }
                                show_grid_cards(&w2, &st2, &col_title, items, can_more);
                            }
                        });
                    }
                });
                return;
            }
            let cur = w.get_active_tab();
            {
                let mut st = st_arc.lock().unwrap();
                let skip = st.skip_detail_push;
                st.skip_detail_push = false;
                if cur == "details" && !skip {
                    if let Some(prev_card) = st.current_detail_card.clone() {
                        if prev_card.id != card.id as i64 || prev_card.media_type != card.media_type.as_str() {
                            st.detail_stack.push(prev_card);
                            if st.detail_stack.len() > 20 {
                                st.detail_stack.remove(0);
                            }
                        }
                    }
                } else if cur != "details" && cur != "player" {
                    st.detail_stack.clear();
                    w.set_previous_tab(cur);
                    st.prev_page_title = w.get_page_title().to_string();
                }
            }
            w.set_active_tab(SharedString::from("details"));
            w.set_details_scroll_y(0.0);
            w.set_page_title(card.title.clone());
            w.set_detail_card(card.clone());
            w.set_detail_backdrop(Image::default());
            w.set_detail_kp_rating(SharedString::from(""));
            w.set_detail_kp_votes(SharedString::from(""));
            w.set_detail_age_limit(SharedString::from(""));
            w.set_detail_countries(SharedString::from(""));
            w.set_detail_slogan(SharedString::from(""));
            w.set_detail_release_date(SharedString::from(""));
            w.set_detail_budget(SharedString::from(""));
            w.set_detail_crew(ModelRc::default());
            w.set_detail_cast_people(ModelRc::default());
            w.set_detail_similars(ModelRc::default());
            w.set_detail_ai_recs(ModelRc::default());
            w.set_detail_ai_recs_loading(false);
            w.set_detail_ai_recs_error(SharedString::from(""));
            w.set_detail_resume_label(SharedString::from(""));
            w.set_detail_genres(SharedString::from(""));
            w.set_detail_runtime(SharedString::from(""));
            w.set_detail_director(SharedString::from(""));
            w.set_detail_cast(SharedString::from(""));
            w.set_detail_seasons(ModelRc::default());
            w.set_detail_episodes(ModelRc::default());
            w.set_detail_kp_awards(ModelRc::default());
            w.set_detail_kp_wins(0);
            w.set_detail_kp_noms(0);
            w.set_detail_kp_facts(ModelRc::default());
            w.set_detail_kp_images(ModelRc::default());
            w.set_detail_kp_sequels(ModelRc::default());
            w.set_detail_kp_tab(SharedString::from("facts"));
            w.set_detail_kp_fact_filter(SharedString::from("ALL"));
            w.set_kp_lightbox_idx(-1);

            let id = card.id as i64;
            let mtype = card.media_type.to_string();
            let card_title = card.title.to_string();
            let card_orig = card.original_title.to_string();
            let card_year = card.year.to_string();
            let (is_fav, is_wath, is_foreign_source, resume_lbl) = {
                let mut st = st_arc.lock().unwrap();
                st.selected_season = 1;
                st.selected_episode = 1;
                let fav = st.lib.favorites.iter().any(|f| f.id == id && f.media_type == mtype)
                    || st.cub_favs_cache.iter().any(|f| f.id == id && f.media_type == mtype);
                let wath = st.lib.watch_later.iter().any(|f| f.id == id && f.media_type == mtype)
                    || st.cub_wath_cache.iter().any(|f| f.id == id && f.media_type == mtype);
                let found_src = st
                    .grid_cards
                    .iter()
                    .chain(st.cub_favs_cache.iter())
                    .chain(st.cub_wath_cache.iter())
                    .chain(st.cub_hist_cache.iter())
                    .chain(st.lib.history.iter())
                    .chain(st.lib.favorites.iter())
                    .chain(st.lib.watch_later.iter())
                    .find(|c| c.id == id && c.media_type == mtype)
                    .map(|c| c.source.clone())
                    .unwrap_or_default();
                let foreign = !found_src.is_empty() && found_src != "tmdb" && found_src != "cub";
                let key = format!("{mtype}:{id}");
                let res = st
                    .lib
                    .progress
                    .get(&key)
                    .filter(|p| p.position_sec >= 15.0)
                    .map(|p| {
                        if mtype == "tv" && p.season > 0 && p.episode > 0 {
                            format!("S{}E{} • {}", p.season, p.episode, format_time(p.position_sec))
                        } else {
                            format_time(p.position_sec)
                        }
                    })
                    .unwrap_or_default();
                (fav, wath, foreign, res)
            };
            w.set_detail_is_fav(is_fav);
            w.set_detail_is_wath(is_wath);
            w.set_detail_resume_label(SharedString::from(resume_lbl));

            let has_cached_det = id > 0 && !is_foreign_source && st_arc.lock().unwrap().details_cache.contains_key(&format!("{mtype}:{id}"));
            if !has_cached_det {
                w.set_is_loading(true);
            }

            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c, cfg_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.cfg.clone())
            };
            rt_handle.spawn(async move {
                // If negative ID (from KP) or foreign CUB source (pub/filmix/etc), resolve to TMDB ID
                let mut resolved_id = id;
                let mut resolved_mtype = mtype.clone();
                if resolved_id < 0 || is_foreign_source {
                    let q = if !card_orig.is_empty() {
                        card_orig.trim().to_string()
                    } else {
                        card_title.trim().to_string()
                    };
                    if let Ok(hits) = api::tmdb::search_multi(&client_c, &cfg_c, &q, 1).await {
                        let best = hits
                            .iter()
                            .find(|h| {
                                h.media_type == mtype
                                    && (card_year.is_empty() || h.year == card_year)
                            })
                            .or_else(|| hits.iter().find(|h| h.media_type == mtype))
                            .or_else(|| hits.first())
                            .cloned();
                        if let Some(m) = best {
                            resolved_id = m.id;
                            resolved_mtype = m.media_type;
                        }
                    }
                }
                if resolved_id <= 0 {
                    return;
                }

                let det_cache_key = format!("{resolved_mtype}:{resolved_id}");
                let cached_det = st2.lock().unwrap().details_cache.get(&det_cache_key).cloned();
                let det_kp_opt = if let Some(pair) = cached_det {
                    Some(pair)
                } else if let Ok(det) = api::tmdb::fetch_details(&client_c, &cfg_c, &resolved_mtype, resolved_id).await {
                    let kp_det = api::kinopoisk::fetch_kp_details(
                        &client_c,
                        &cfg_c,
                        &det.imdb_id,
                        &det.card.title,
                        &det.card.year,
                    )
                    .await;
                    persist_details_cache(&mut st2.lock().unwrap(), det_cache_key, (det.clone(), kp_det.clone()));
                    Some((det, kp_det))
                } else {
                    None
                };

                if let Some((mut det, kp_det)) = det_kp_opt {
                    if same_image_file(&det.card.backdrop_url, &det.card.poster_url) {
                        det.card.backdrop_url.clear();
                    }
                    let kp_extras = if let Some(kp_id) = kp_det.as_ref().map(|k| k.kp_id).filter(|&id| id > 0) {
                        Some(api::kinopoisk::fetch_kp_extras(&client_c, &cfg_c, kp_id).await)
                    } else {
                        None
                    };
                    let sequels = det.collection_parts.clone();

                    let mut urls = Vec::new();
                    if !det.card.poster_url.is_empty() {
                        urls.push(det.card.poster_url.clone());
                    }
                    if !det.card.backdrop_url.is_empty() {
                        urls.push(det.card.backdrop_url.clone());
                    }
                    for s in &sequels {
                        if !s.poster_url.is_empty() {
                            urls.push(s.poster_url.clone());
                        }
                    }
                    for p in &det.crew_people {
                        if !p.photo_url.is_empty() {
                            urls.push(p.photo_url.clone());
                        }
                    }
                    for p in &det.cast_people {
                        if !p.photo_url.is_empty() {
                            urls.push(p.photo_url.clone());
                        }
                    }
                    if let Some(ref ex) = kp_extras {
                        for img in &ex.images {
                            let u = if !img.preview_url.is_empty() { &img.preview_url } else { &img.image_url };
                            if !u.is_empty() {
                                urls.push(u.clone());
                            }
                        }
                        for sq in &ex.sequels {
                            if !sq.poster_url.is_empty() {
                                urls.push(sq.poster_url.clone());
                            }
                        }
                    }
                    let imgs = fetch_images_batch(&client_c, urls, &st2).await;

                    {
                        let mut st = st2.lock().unwrap();
                        st.current_detail_card = Some(det.card.clone());
                    }

                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w2) = weak2.upgrade() {
                            let p = imgs.get(&det.card.poster_url).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                            let b = imgs.get(&det.card.backdrop_url).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                            w2.set_detail_card(to_card_data(&det.card, p));
                            w2.set_detail_backdrop(b);
                            w2.set_detail_genres(SharedString::from(det.genres.join(", ")));
                            w2.set_detail_runtime(SharedString::from(det.runtime));
                            w2.set_detail_director(SharedString::from(det.director));
                            w2.set_detail_cast(SharedString::from(det.cast.join(", ")));
                            w2.set_detail_release_date(SharedString::from(det.release_date.as_str()));
                            w2.set_detail_budget(SharedString::from(det.budget.as_str()));
                            if !det.countries.is_empty() {
                                w2.set_detail_countries(SharedString::from(det.countries.join(", ")));
                            }
                            if !det.tagline.is_empty() {
                                let clean = det.tagline.trim_matches(|c| c == '«' || c == '»' || c == '"' || c == ' ');
                                w2.set_detail_slogan(SharedString::from(clean));
                            }
                            let to_person_data = |list: &[models::PersonCredit]| -> Vec<PersonData> {
                                list.iter()
                                    .map(|per| {
                                        let ph = imgs.get(&per.photo_url).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                                        PersonData {
                                            id: per.id as i32,
                                            name: SharedString::from(per.name.as_str()),
                                            role: SharedString::from(per.role.as_str()),
                                            photo: ph,
                                        }
                                    })
                                    .collect()
                            };
                            w2.set_detail_crew(ModelRc::new(VecModel::from(to_person_data(&det.crew_people))));
                            w2.set_detail_cast_people(ModelRc::new(VecModel::from(to_person_data(&det.cast_people))));
                            if let Some(kd) = kp_det {
                                if let Some(r) = kd.rating_kp {
                                    w2.set_detail_kp_rating(SharedString::from(format!("{r:.1}")));
                                }
                                if let Some(vc) = kd.vote_count {
                                    w2.set_detail_kp_votes(SharedString::from(vc.to_string()));
                                }
                                w2.set_detail_age_limit(SharedString::from(kd.age_limit));
                                if !kd.countries.is_empty() {
                                    w2.set_detail_countries(SharedString::from(kd.countries));
                                }
                                if !kd.slogan.is_empty() {
                                    let clean = kd.slogan.trim_matches(|c| c == '«' || c == '»' || c == '"' || c == ' ');
                                    w2.set_detail_slogan(SharedString::from(clean));
                                }
                            }
                            if let Some(ex) = kp_extras {
                                let aw_list: Vec<KpAwardData> = ex
                                    .awards
                                    .iter()
                                    .map(|a| KpAwardData {
                                        name: SharedString::from(a.name.as_str()),
                                        win: a.win,
                                        year: a.year,
                                        nomination: SharedString::from(a.nomination.as_str()),
                                        icon_kind: SharedString::from(api::kinopoisk::award_icon_kind(&a.name)),
                                    })
                                    .collect();
                                let f_list: Vec<KpFactData> = ex
                                    .facts
                                    .iter()
                                    .map(|f| KpFactData {
                                        text: SharedString::from(f.text.as_str()),
                                        kind: SharedString::from(f.kind.as_str()),
                                        spoiler: f.spoiler,
                                        revealed: !f.spoiler,
                                    })
                                    .collect();
                                let i_list: Vec<KpImageData> = ex
                                    .images
                                    .iter()
                                    .map(|im| {
                                        let u = if !im.preview_url.is_empty() { &im.preview_url } else { &im.image_url };
                                        let loaded = imgs.get(u).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                                        KpImageData {
                                            image_url: SharedString::from(im.image_url.as_str()),
                                            preview_url: SharedString::from(im.preview_url.as_str()),
                                            kind: SharedString::from(im.kind.as_str()),
                                            img: loaded,
                                        }
                                    })
                                    .collect();
                                let s_list: Vec<CardData> = ex
                                    .sequels
                                    .iter()
                                    .map(|sq| {
                                        let sp = imgs.get(&sq.poster_url).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                                        let mc = models::MediaCard {
                                            id: -(sq.kp_id.max(1)),
                                            media_type: "movie".to_string(),
                                            title: sq.title.clone(),
                                            year: sq.relation.clone(),
                                            poster_url: sq.poster_url.clone(),
                                            ..Default::default()
                                        };
                                        to_card_data(&mc, sp)
                                    })
                                    .collect();
                                let def_tab = if !f_list.is_empty() {
                                    "facts"
                                } else if !i_list.is_empty() {
                                    "images"
                                } else if !s_list.is_empty() {
                                    "sequels"
                                } else {
                                    "awards"
                                };
                                w2.set_detail_kp_wins(ex.wins_count);
                                w2.set_detail_kp_noms(ex.noms_count);
                                w2.set_detail_kp_awards(ModelRc::new(VecModel::from(aw_list)));
                                w2.set_detail_kp_facts(ModelRc::new(VecModel::from(f_list)));
                                w2.set_detail_kp_images(ModelRc::new(VecModel::from(i_list)));
                                w2.set_detail_kp_sequels(ModelRc::new(VecModel::from(s_list)));
                                w2.set_detail_kp_tab(SharedString::from(def_tab));
                            }
                            if !sequels.is_empty() {
                                let seq_cards: Vec<CardData> = sequels
                                    .iter()
                                    .map(|s| {
                                        let sp = imgs.get(&s.poster_url).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                                        to_card_data(s, sp)
                                    })
                                    .collect();
                                w2.set_detail_collection_title(SharedString::from(det.collection_title));
                                w2.set_detail_similars(ModelRc::new(VecModel::from(seq_cards)));
                            }
                            if !det.seasons.is_empty() {
                                w2.set_detail_active_season(det.seasons[0]);
                                w2.set_detail_seasons(ModelRc::new(VecModel::from(det.seasons)));
                                let eps = {
                                    let st = st2.lock().unwrap();
                                    build_episode_data_list(&det.episodes, &st.lib, id)
                                };
                                w2.set_detail_episodes(ModelRc::new(VecModel::from(eps)));
                            }
                            w2.set_is_loading(false);
                        }
                    });
                } else {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w2) = weak2.upgrade() {
                            w2.set_is_loading(false);
                        }
                    });
                }
            });
        });
    }

    // Reveal KP spoiler fact
    {
        let weak = win.as_weak();
        win.on_reveal_kp_fact(move |idx| {
            let Some(w) = weak.upgrade() else { return };
            let model = w.get_detail_kp_facts();
            let i = idx as usize;
            if let Some(mut item) = model.row_data(i) {
                item.revealed = true;
                model.set_row_data(i, item);
            }
        });
    }

    // Open KP image in lightbox
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_open_kp_image(move |idx| {
            let Some(w) = weak.upgrade() else { return };
            let model = w.get_detail_kp_images();
            let i = idx as usize;
            if let Some(item) = model.row_data(i) {
                let total = model.row_count();
                let kind_lbl = if item.kind == "POSTER" { "Постер" } else { "Кадр" };
                w.set_kp_lightbox_idx(idx);
                w.set_kp_lightbox_image(item.img.clone());
                w.set_kp_lightbox_label(SharedString::from(format!("{kind_lbl} {} из {total}", i + 1)));

                let full_url = item.image_url.to_string();
                if !full_url.is_empty() {
                    let weak2 = weak.clone();
                    let st2 = Arc::clone(&st_arc);
                    let (rt_handle, client_c) = {
                        let st = st_arc.lock().unwrap();
                        (st.rt.handle().clone(), st.client.clone())
                    };
                    rt_handle.spawn(async move {
                        let imgs = fetch_images_batch(&client_c, vec![full_url.clone()], &st2).await;
                        if let Some(buf) = imgs.get(&full_url).cloned() {
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(w2) = weak2.upgrade() {
                                    if w2.get_kp_lightbox_idx() == idx {
                                        w2.set_kp_lightbox_image(Image::from_rgba8(buf));
                                    }
                                }
                            });
                        }
                    });
                }
            }
        });
    }

    // Select Season
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_select_season(move |season| {
            let Some(w) = weak.upgrade() else { return };
            w.set_detail_active_season(season);
            let tv_id = w.get_detail_card().id as i64;
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c, cfg_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.cfg.clone())
            };
            rt_handle.spawn(async move {
                if let Ok(eps) = api::tmdb::fetch_season_episodes(&client_c, &cfg_c, tv_id, season).await {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w2) = weak2.upgrade() {
                            let slint_eps = {
                                let st = st2.lock().unwrap();
                                build_episode_data_list(&eps, &st.lib, tv_id)
                            };
                            w2.set_detail_episodes(ModelRc::new(VecModel::from(slint_eps)));
                        }
                    });
                }
            });
        });
    }

    // Toggle Episode Watched
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_toggle_episode_watched(move |season, episode| {
            let Some(w) = weak.upgrade() else { return };
            let tv_id = w.get_detail_card().id as i64;
            let tv_key = format!("tv:{tv_id}");
            let ep_key = format!("{season}:{episode}");
            let is_watched_now = {
                let mut st = st_arc.lock().unwrap();
                let list = st.lib.watched_episodes.entry(tv_key.clone()).or_default();
                if let Some(pos) = list.iter().position(|x| x == &ep_key) {
                    list.remove(pos);
                } else {
                    list.push(ep_key.clone());
                }
                let _ = save_library(&st.root, &st.lib);
                st.lib
                    .watched_episodes
                    .get(&tv_key)
                    .is_some_and(|v| v.iter().any(|x| x == &ep_key))
            };
            let model = w.get_detail_episodes();
            let mut updated = Vec::with_capacity(model.row_count());
            for i in 0..model.row_count() {
                if let Some(mut item) = model.row_data(i) {
                    if item.season == season && item.episode == episode {
                        item.watched = is_watched_now;
                    }
                    updated.push(item);
                }
            }
            w.set_detail_episodes(ModelRc::new(VecModel::from(updated)));
        });
    }

    // Toggle Favorite
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_toggle_favorite(move || {
            let Some(w) = weak.upgrade() else { return };
            let (card, existed, has_multi_profiles, profiles_copy, rt_handle, client_c, tok, pid, known_ids) = {
                let mut st = st_arc.lock().unwrap();
                let Some(card) = st.current_detail_card.clone() else { return };
                let exists = st
                    .lib
                    .favorites
                    .iter()
                    .position(|x| x.id == card.id && x.media_type == card.media_type);
                let tok = st.cfg.cub_token.clone();
                let pid = st.cub_active_profile_id;
                if let Some(idx) = exists {
                    st.lib.favorites.remove(idx);
                    st.cub_favs_cache.retain(|f| !(f.id == card.id && f.media_type == card.media_type));
                    let known_ids = st.cub_bookmark_ids.remove(&("book".to_string(), card.id)).unwrap_or_default();
                    let _ = save_library(&st.root, &st.lib);
                    w.set_detail_is_fav(false);
                    (card, true, false, Vec::new(), st.rt.handle().clone(), st.client.clone(), tok, pid, known_ids)
                } else if !tok.trim().is_empty() && st.cub_profiles_cache.len() > 1 {
                    (
                        card,
                        false,
                        true,
                        st.cub_profiles_cache.clone(),
                        st.rt.handle().clone(),
                        st.client.clone(),
                        tok,
                        pid,
                        Vec::new(),
                    )
                } else {
                    st.lib.favorites.insert(0, card.clone());
                    let _ = save_library(&st.root, &st.lib);
                    w.set_detail_is_fav(true);
                    (card, false, false, Vec::new(), st.rt.handle().clone(), st.client.clone(), tok, pid, Vec::new())
                }
            };
            if has_multi_profiles {
                let items: Vec<CubProfileData> = profiles_copy
                    .into_iter()
                    .map(|p| CubProfileData {
                        id: p.id as i32,
                        name: SharedString::from(p.name),
                        icon: SharedString::from(p.icon),
                        main: if pid > 0 { p.id == pid } else { p.main },
                    })
                    .collect();
                w.set_cub_profiles(ModelRc::new(VecModel::from(items)));
                w.set_cub_profiles_pick_mode(SharedString::from("book"));
                w.set_show_cub_profiles(true);
                return;
            }
            if !tok.trim().is_empty() {
                let target_pid = if pid > 0 { Some(pid) } else { None };
                let st2 = Arc::clone(&st_arc);
                let cid = card.id;
                rt_handle.spawn(async move {
                    if existed {
                        let _ = api::cub::cub_remove_bookmark(&client_c, &tok, target_pid, "book", cid, known_ids).await;
                    } else if let Ok(bid) = api::cub::cub_add_bookmark(&client_c, &tok, target_pid, "book", &card).await {
                        if bid > 0 {
                            st2.lock().unwrap().cub_bookmark_ids.entry(("book".to_string(), cid)).or_default().push(bid);
                        }
                    }
                });
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_toggle_watch_later(move || {
            let Some(w) = weak.upgrade() else { return };
            let (card, existed, has_multi_profiles, profiles_copy, rt_handle, client_c, tok, pid, known_ids) = {
                let mut st = st_arc.lock().unwrap();
                let Some(card) = st.current_detail_card.clone() else { return };
                let exists_local = st
                    .lib
                    .watch_later
                    .iter()
                    .position(|x| x.id == card.id && x.media_type == card.media_type);
                let exists_cache = st
                    .cub_wath_cache
                    .iter()
                    .any(|x| x.id == card.id && x.media_type == card.media_type);
                let tok = st.cfg.cub_token.clone();
                let pid = st.cub_active_profile_id;
                if exists_local.is_some() || exists_cache {
                    if let Some(idx) = exists_local {
                        st.lib.watch_later.remove(idx);
                    }
                    st.cub_wath_cache.retain(|f| !(f.id == card.id && f.media_type == card.media_type));
                    let known_ids = st.cub_bookmark_ids.remove(&("wath".to_string(), card.id)).unwrap_or_default();
                    let _ = save_library(&st.root, &st.lib);
                    w.set_detail_is_wath(false);
                    (card, true, false, Vec::new(), st.rt.handle().clone(), st.client.clone(), tok, pid, known_ids)
                } else if !tok.trim().is_empty() && st.cub_profiles_cache.len() > 1 {
                    (
                        card,
                        false,
                        true,
                        st.cub_profiles_cache.clone(),
                        st.rt.handle().clone(),
                        st.client.clone(),
                        tok,
                        pid,
                        Vec::new(),
                    )
                } else {
                    st.lib.watch_later.insert(0, card.clone());
                    let _ = save_library(&st.root, &st.lib);
                    w.set_detail_is_wath(true);
                    (card, false, false, Vec::new(), st.rt.handle().clone(), st.client.clone(), tok, pid, Vec::new())
                }
            };
            if has_multi_profiles {
                let items: Vec<CubProfileData> = profiles_copy
                    .into_iter()
                    .map(|p| CubProfileData {
                        id: p.id as i32,
                        name: SharedString::from(p.name),
                        icon: SharedString::from(p.icon),
                        main: if pid > 0 { p.id == pid } else { p.main },
                    })
                    .collect();
                w.set_cub_profiles(ModelRc::new(VecModel::from(items)));
                w.set_cub_profiles_pick_mode(SharedString::from("wath"));
                w.set_show_cub_profiles(true);
                return;
            }
            if !tok.trim().is_empty() {
                let target_pid = if pid > 0 { Some(pid) } else { None };
                let st2 = Arc::clone(&st_arc);
                let cid = card.id;
                rt_handle.spawn(async move {
                    if existed {
                        let _ = api::cub::cub_remove_bookmark(&client_c, &tok, target_pid, "wath", cid, known_ids).await;
                    } else if let Ok(bid) = api::cub::cub_add_bookmark(&client_c, &tok, target_pid, "wath", &card).await {
                        if bid > 0 {
                            st2.lock().unwrap().cub_bookmark_ids.entry(("wath".to_string(), cid)).or_default().push(bid);
                        }
                    }
                });
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_add_bookmark_to_profile(move |btype, prof_id| {
            let Some(w) = weak.upgrade() else { return };
            w.set_show_cub_profiles(false);
            w.set_cub_profiles_pick_mode(SharedString::from(""));
            let btype_s = btype.to_string();
            let (card, prof_name, is_active, rt_handle, client_c, tok) = {
                let mut st = st_arc.lock().unwrap();
                let Some(card) = st.current_detail_card.clone() else { return };
                let active_pid = st.cub_active_profile_id;
                let pname = st
                    .cub_profiles_cache
                    .iter()
                    .find(|p| p.id == prof_id as i64)
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| "CUB".to_string());
                let is_active = active_pid == 0 || prof_id as i64 == active_pid;
                if is_active {
                    if btype_s == "wath" {
                        if !st.lib.watch_later.iter().any(|x| x.id == card.id && x.media_type == card.media_type) {
                            st.lib.watch_later.insert(0, card.clone());
                            let _ = save_library(&st.root, &st.lib);
                        }
                        if !st.cub_wath_cache.iter().any(|x| x.id == card.id && x.media_type == card.media_type) {
                            st.cub_wath_cache.insert(0, card.clone());
                        }
                        w.set_detail_is_wath(true);
                    } else {
                        if !st.lib.favorites.iter().any(|x| x.id == card.id && x.media_type == card.media_type) {
                            st.lib.favorites.insert(0, card.clone());
                            let _ = save_library(&st.root, &st.lib);
                        }
                        if !st.cub_favs_cache.iter().any(|x| x.id == card.id && x.media_type == card.media_type) {
                            st.cub_favs_cache.insert(0, card.clone());
                        }
                        w.set_detail_is_fav(true);
                    }
                }
                (
                    card,
                    pname,
                    is_active,
                    st.rt.handle().clone(),
                    st.client.clone(),
                    st.cfg.cub_token.clone(),
                )
            };
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let cid = card.id;
            let btype_c = btype_s.clone();
            rt_handle.spawn(async move {
                let res = api::cub::cub_add_bookmark(&client_c, &tok, Some(prof_id as i64), &btype_c, &card).await;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        match res {
                            Ok(bid) => {
                                if is_active && bid > 0 {
                                    st2.lock().unwrap().cub_bookmark_ids.entry((btype_c.clone(), cid)).or_default().push(bid);
                                }
                                let label = if btype_c == "wath" {
                                    "Смотреть позже"
                                } else {
                                    "Избранное"
                                };
                                w2.set_status_banner(SharedString::from(format!(
                                    "Добавлено в {label} ({prof_name})"
                                )));
                            }
                            Err(e) => w2.set_status_banner(SharedString::from(format!("CUB: {e}"))),
                        }
                    }
                });
            });
        });
    }

    // Open Torrent Picker & JacRed controls
    fn run_torrent_search_async(
        w: &MainWindow,
        state: &Arc<Mutex<AppState>>,
        server_filter: String,
        custom_query: String,
    ) {
        w.set_torrents_loading(true);
        w.set_torrents(ModelRc::default());

        let card = w.get_detail_card();
        let title = card.title.to_string();
        let orig = card.original_title.to_string();
        let year = card.year.to_string();
        let mtype = card.media_type.to_string();

        let weak2 = w.as_weak();
        let st2 = Arc::clone(state);
        let (rt_handle, client_c, cfg_c, season, ranked_c) = {
            let st = state.lock().unwrap();
            (
                st.rt.handle().clone(),
                st.client.clone(),
                st.cfg.clone(),
                st.selected_season,
                st.jacred_ranked_urls.clone(),
            )
        };
        let def_q = w.get_torrent_filter().to_string();
        let srv_f = server_filter.clone();
        rt_handle.spawn(async move {
            let is_best_mode = srv_f == "best";
            let best_url = if is_best_mode {
                ranked_c.first().cloned().unwrap_or_else(|| "all".to_string())
            } else {
                srv_f.clone()
            };
            let mut effective_srv = best_url.clone();
            let mut res = api::jacred::search_torrents_with_opts(
                &client_c,
                &cfg_c,
                &title,
                &orig,
                &year,
                &mtype,
                season,
                &best_url,
                &custom_query,
            )
            .await;
            let mut items = res.items;
            if cfg_c.hide_zero_seeds {
                items.retain(|t| t.seeders > 0);
            }
            // Fallback to all servers if the #1 fastest server returned 0 torrents
            if is_best_mode && items.is_empty() && best_url != "all" {
                effective_srv = "all".to_string();
                res = api::jacred::search_torrents_with_opts(
                    &client_c,
                    &cfg_c,
                    &title,
                    &orig,
                    &year,
                    &mtype,
                    season,
                    "all",
                    &custom_query,
                )
                .await;
                items = res.items;
                if cfg_c.hide_zero_seeds {
                    items.retain(|t| t.seeders > 0);
                }
            }
            {
                let mut st = st2.lock().unwrap();
                st.current_torrents = items;
            }
            let srv_ui: Vec<JacredServerData> = cfg_c
                .jacred_urls
                .iter()
                .map(|u| {
                    let st_opt = res.server_statuses.iter().find(|(su, _, _)| su == u);
                    let label = u
                        .trim_start_matches("https://")
                        .trim_start_matches("http://")
                        .trim_end_matches('/')
                        .to_string();
                    let (alive, count) = st_opt
                        .map(|(_, ok, cnt)| (*ok, *cnt as i32))
                        .unwrap_or_else(|| (ranked_c.iter().any(|r| r == u), 0));
                    JacredServerData {
                        url: SharedString::from(u.as_str()),
                        label: SharedString::from(label.as_str()),
                        alive,
                        count,
                    }
                })
                .collect();
            let eff_label = if effective_srv == "all" {
                "Все серверы".to_string()
            } else {
                effective_srv
                    .trim_start_matches("https://")
                    .trim_start_matches("http://")
                    .trim_end_matches('/')
                    .to_string()
            };
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w2) = weak2.upgrade() {
                    w2.set_torrents_loading(false);
                    if effective_srv == "all" || is_best_mode || w2.get_jacred_servers().row_count() == 0 {
                        w2.set_jacred_servers(ModelRc::new(VecModel::from(srv_ui)));
                    }
                    if is_best_mode {
                        w2.set_active_jacred_server(SharedString::from(effective_srv.as_str()));
                        w2.set_active_jacred_label(SharedString::from(eff_label.as_str()));
                        w2.set_active_jacred_alive(true);
                    }
                    w2.invoke_filter_torrents(SharedString::from(def_q.as_str()));
                }
            });
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_open_torrent_picker(move || {
            let Some(w) = weak.upgrade() else { return };
            let def_q = st_arc.lock().unwrap().cfg.default_quality.clone();
            w.set_show_torrents(true);
            w.set_torrent_filter(SharedString::from(def_q.as_str()));
            w.set_torrent_text_filter(SharedString::from(""));
            w.set_active_jacred_server(SharedString::from("all"));
            run_torrent_search_async(&w, &st_arc, "best".to_string(), String::new());
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_select_jacred_server(move |srv| {
            let Some(w) = weak.upgrade() else { return };
            w.set_active_jacred_server(srv.clone());
            let cq = w.get_torrent_text_filter().to_string();
            run_torrent_search_async(&w, &st_arc, srv.to_string(), cq);
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_search_torrents_query(move |q| {
            let Some(w) = weak.upgrade() else { return };
            let srv = w.get_active_jacred_server().to_string();
            run_torrent_search_async(&w, &st_arc, srv, q.to_string());
        });
    }

    // Filter Torrents (quality + text)
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_filter_torrents(move |flt| {
            let Some(w) = weak.upgrade() else { return };
            w.set_torrent_filter(flt.clone());
            let f = flt.to_string();
            let tf = w.get_torrent_text_filter().to_string().to_lowercase();
            let words: Vec<&str> = tf.split_whitespace().collect();
            let items = st_arc.lock().unwrap().current_torrents.clone();
            let list: Vec<TorrentData> = items
                .iter()
                .filter(|t| f == "all" || t.quality == f)
                .filter(|t| {
                    if words.is_empty() {
                        return true;
                    }
                    let hay = format!("{} {} {}", t.title, t.voices, t.tracker).to_lowercase();
                    words.iter().all(|w| hay.contains(w))
                })
                .map(|t| TorrentData {
                    title: SharedString::from(t.title.as_str()),
                    magnet: SharedString::from(t.magnet.as_str()),
                    quality: SharedString::from(t.quality.as_str()),
                    size: SharedString::from(t.size.as_str()),
                    seeders: t.seeders as i32,
                    tracker: SharedString::from(t.tracker.as_str()),
                    voices: SharedString::from(t.voices.as_str()),
                })
                .collect();
            w.set_torrents(ModelRc::new(VecModel::from(list)));
        });
    }

    {
        let weak = win.as_weak();
        win.on_filter_torrents_text(move |_txt| {
            if let Some(w) = weak.upgrade() {
                let q = w.get_torrent_filter();
                w.invoke_filter_torrents(q);
            }
        });
    }

    // Quick Watch (auto-select best 1080p/4K with max seeders)
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_quick_watch(move || {
            let Some(w) = weak.upgrade() else { return };
            let card = w.get_detail_card();
            let key = format!("{}:{}", card.media_type, card.id);
            let saved = {
                let mut st = st_arc.lock().unwrap();
                let (sel_s, sel_e) = (st.selected_season, st.selected_episode);
                let found = st
                    .lib
                    .progress
                    .get(&key)
                    .filter(|p| !p.magnet.is_empty())
                    .map(|p| {
                        let same_ep = card.media_type != "tv" || (p.season == sel_s && p.episode == sel_e);
                        let resume = if same_ep && p.position_sec > 5.0 && (p.duration_sec <= 0.0 || p.position_sec < p.duration_sec * 0.95) {
                            Some(p.position_sec)
                        } else {
                            None
                        };
                        (p.magnet.clone(), p.torrent_title.clone(), resume)
                    });
                st.pending_seek_sec = found.as_ref().and_then(|(_, _, r)| *r);
                found
            };
            if let Some((magnet, tor_title, _)) = saved {
                let td = TorrentData {
                    title: SharedString::from(if tor_title.is_empty() { "Сохранённая раздача" } else { tor_title.as_str() }),
                    magnet: SharedString::from(magnet.as_str()),
                    quality: SharedString::from(""),
                    size: SharedString::from(""),
                    seeders: 1,
                    tracker: SharedString::from("История"),
                    voices: SharedString::from(""),
                };
                w.invoke_play_torrent(td, false);
                return;
            }
            w.set_status_banner(SharedString::from("Подбор лучшей раздачи..."));
            let title = card.title.to_string();
            let orig = card.original_title.to_string();
            let year = card.year.to_string();
            let mtype = card.media_type.to_string();

            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c, cfg_c, sel_s) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.cfg.clone(), st.selected_season)
            };
            rt_handle.spawn(async move {
                let items = api::jacred::search_torrents_with_opts(
                    &client_c,
                    &cfg_c,
                    &title,
                    &orig,
                    &year,
                    &mtype,
                    sel_s,
                    "all",
                    "",
                )
                .await
                .items;
                let best = items
                    .iter()
                    .filter(|t| api::jacred::torrent_matches_media(&t.title, &title, &orig, &year))
                    .find(|t| t.quality == "1080p" && t.seeders > 0)
                    .or_else(|| {
                        items
                            .iter()
                            .filter(|t| api::jacred::torrent_matches_media(&t.title, &title, &orig, &year))
                            .find(|t| t.seeders > 0)
                    })
                    .cloned();
                let weak_st = Arc::clone(&st2);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        w2.set_status_banner(SharedString::from(""));
                        if let Some(t) = best {
                            let td = TorrentData {
                                title: SharedString::from(t.title.as_str()),
                                magnet: SharedString::from(t.magnet.as_str()),
                                quality: SharedString::from(t.quality.as_str()),
                                size: SharedString::from(t.size.as_str()),
                                seeders: t.seeders as i32,
                                tracker: SharedString::from(t.tracker.as_str()),
                                voices: SharedString::from(t.voices.as_str()),
                            };
                            w2.invoke_play_torrent(td, false);
                        } else if !items.is_empty() {
                            {
                                weak_st.lock().unwrap().current_torrents = items;
                            }
                            w2.set_show_torrents(true);
                            w2.set_torrents_loading(false);
                            let flt = w2.get_torrent_filter();
                            w2.invoke_filter_torrents(flt);
                            w2.set_status_banner(SharedString::from(
                                "Нет точного совпадения — выберите раздачу вручную",
                            ));
                        } else {
                            w2.set_status_banner(SharedString::from("Раздачи не найдены"));
                        }
                    }
                });
            });
        });
    }

    // Select Episode (TV series)
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_select_episode(move |season, episode| {
            let saved_magnet = {
                let mut st = st_arc.lock().unwrap();
                st.selected_season = season;
                st.selected_episode = episode;
                let key = st
                    .current_detail_card
                    .as_ref()
                    .map(|c| format!("{}:{}", c.media_type, c.id))
                    .unwrap_or_default();
                if let Some(p) = st.lib.progress.get(&key).cloned() {
                    if p.season == season && p.episode == episode && p.position_sec > 5.0 {
                        st.pending_seek_sec = Some(p.position_sec);
                    } else {
                        st.pending_seek_sec = None;
                    }
                    if !p.magnet.is_empty() {
                        Some((p.magnet, p.torrent_title))
                    } else {
                        None
                    }
                } else {
                    st.pending_seek_sec = None;
                    None
                }
            };
            if let Some(w) = weak.upgrade() {
                if let Some((mag, tor_title)) = saved_magnet {
                    let td = TorrentData {
                        title: SharedString::from(tor_title.as_str()),
                        magnet: SharedString::from(mag.as_str()),
                        quality: SharedString::from("HD"),
                        size: SharedString::new(),
                        seeders: 0,
                        tracker: SharedString::new(),
                        voices: SharedString::new(),
                    };
                    w.invoke_play_torrent(td, false);
                } else {
                    w.invoke_open_torrent_picker();
                }
            }
        });
    }

    // Resume Watch (from saved position & magnet)
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_resume_watch(move || {
            let Some(w) = weak.upgrade() else { return };
            let card = w.get_detail_card();
            let key = format!("{}:{}", card.media_type, card.id);
            let saved = {
                let mut st = st_arc.lock().unwrap();
                let p = st.lib.progress.get(&key).cloned();
                if let Some(ref prog) = p {
                    st.pending_seek_sec = Some(prog.position_sec);
                    if prog.season > 0 {
                        st.selected_season = prog.season;
                    }
                    if prog.episode > 0 {
                        st.selected_episode = prog.episode;
                    }
                }
                p
            };
            if let Some(prog) = saved {
                if !prog.magnet.is_empty() {
                    let td = TorrentData {
                        title: SharedString::from(prog.torrent_title.as_str()),
                        magnet: SharedString::from(prog.magnet.as_str()),
                        quality: SharedString::from("HD"),
                        size: SharedString::new(),
                        seeders: 0,
                        tracker: SharedString::new(),
                        voices: SharedString::new(),
                    };
                    w.invoke_play_torrent(td, false);
                    return;
                }
            }
            w.invoke_quick_watch();
        });
    }

    // Play Torrent (TorrServe + libmpv or VLC)
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_play_torrent(move |tor, external_vlc| {
            let Some(w) = weak.upgrade() else { return };
            w.set_show_torrents(false);
            w.set_status_banner(SharedString::from("Запуск буферизации TorrServe..."));

            let magnet = tor.magnet.to_string();
            let tor_title = tor.title.to_string();
            let card_ui = w.get_detail_card();
            let mtype = card_ui.media_type.to_string();
            let base_title = card_ui.title.to_string();

            let (rt_handle, client_c, root_c, cfg_c, sel_s, sel_e) = {
                let mut st = st_arc.lock().unwrap();
                st.active_play_mtype = mtype.clone();
                let mut played_card: Option<MediaCard> = None;
                let mut old_hashes_to_drop: Vec<String> = Vec::new();
                if let Some(card) = st.current_detail_card.clone() {
                    let key = format!("{}:{}", card.media_type, card.id);
                    st.active_play_key = key.clone();
                    st.active_play_magnet = magnet.clone();
                    st.active_play_tor_title = tor_title;
                    let new_hash = torrserve::extract_magnet_hash(&magnet).unwrap_or_default();
                    if !new_hash.is_empty() {
                        if card.media_type == "movie" {
                            for prev in st.lib.cached_items.iter().filter(|c| c.media_type == "movie" && !c.hash.eq_ignore_ascii_case(&new_hash)) {
                                old_hashes_to_drop.push(prev.hash.clone());
                            }
                            st.lib.cached_items.retain(|c| c.media_type != "movie");
                        } else {
                            for prev in st.lib.cached_items.iter().filter(|c| c.key == key && !c.hash.eq_ignore_ascii_case(&new_hash)) {
                                old_hashes_to_drop.push(prev.hash.clone());
                            }
                            st.lib.cached_items.retain(|c| c.key != key);
                        }
                        let (cs, ce) = (st.selected_season, st.selected_episode);
                        st.lib.cached_items.insert(
                            0,
                            kinolampa_core::config::CachedMediaItem {
                                key,
                                title: card.title.clone(),
                                media_type: card.media_type.clone(),
                                season: cs,
                                episode: ce,
                                magnet: magnet.clone(),
                                hash: new_hash,
                            },
                        );
                    }
                    st.lib.history.retain(|h| !(h.id == card.id && h.media_type == card.media_type));
                    st.lib.history.insert(0, card.clone());
                    st.lib.history.truncate(40);
                    let _ = save_library(&st.root, &st.lib);
                    played_card = Some(card);
                }
                if !old_hashes_to_drop.is_empty() {
                    let cl = st.client.clone();
                    let rt_r = st.root.clone();
                    let cfg_r = st.cfg.clone();
                    st.rt.handle().spawn(async move {
                        for old_h in old_hashes_to_drop {
                            torrserve::remove_torrent_cache_by_hash(&cl, &rt_r, &cfg_r, &old_h).await;
                        }
                    });
                }
                if let Some(c_send) = played_card {
                    let tok = st.cfg.cub_token.clone();
                    if !tok.trim().is_empty() {
                        let pid = st.cub_active_profile_id;
                        let cl = st.client.clone();
                        st.rt.handle().spawn(async move {
                            let _ = api::cub::cub_add_bookmark(
                                &cl,
                                &tok,
                                if pid > 0 { Some(pid) } else { None },
                                "history",
                                &c_send,
                            )
                            .await;
                        });
                    }
                }
                (
                    st.rt.handle().clone(),
                    st.client.clone(),
                    st.root.clone(),
                    st.cfg.clone(),
                    st.selected_season,
                    st.selected_episode,
                )
            };

            let display_title = if mtype == "tv" {
                format!("{base_title} — S{sel_s:02}E{sel_e:02}")
            } else {
                base_title
            };
            logger::log(&format!(
                "play_torrent: '{}' [{} / {} / {} seeders], external_vlc={external_vlc}",
                display_title, tor.quality, tor.size, tor.seeders
            ));

            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let my_poll_gen = {
                let mut st = st_arc.lock().unwrap();
                st.player_logs.clear();
                st.last_torrserve_stat.clear();
                st.last_mpv_cache_msg.clear();
                st.player_bitrate_history.clear();
                st.last_torrserve_speed_mbps = 0.0;
                st.player_poll_gen += 1;
                st.player_poll_gen
            };
            w.set_player_title(SharedString::from(display_title.as_str()));
            w.set_player_frame(Image::default());
            w.set_player_loading(true);
            w.set_player_hud_visible(true);
            w.set_player_log_open(false);
            w.set_player_info_open(false);
            w.set_player_info_text(SharedString::from(""));
            if !external_vlc && !cfg_c.use_external_player_only {
                w.set_active_tab(SharedString::from("player"));
            }
            push_player_log(&st_arc, &w, "Подключение к TorrServe...", true);
            rt_handle.spawn(async move {
                match torrserve::ensure_running(&client_c, &root_c, &cfg_c).await {
                    Ok(()) => {
                        let w_stat = weak2.clone();
                        let st_stat = Arc::clone(&st2);
                        let cached_size_opt = if let Some(h) = torrserve::extract_magnet_hash(&magnet) {
                            let list = torrserve::list_torrents_cache(&client_c, &root_c, &cfg_c).await;
                            list.into_iter()
                                .find(|e| e.hash.eq_ignore_ascii_case(&h) && e.disk_bytes > 1024 * 1024)
                                .map(|e| format_bytes_human(e.disk_bytes))
                        } else {
                            None
                        };
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = w_stat.upgrade() {
                                let msg = if let Some(sz) = cached_size_opt {
                                    format!("Найдено в кэше ({sz}) • получение списка файлов...")
                                } else {
                                    "TorrServe готов • получение списка файлов...".to_string()
                                };
                                push_player_log(&st_stat, &w, &msg, true);
                            }
                        });
                        let (file_idx, file_name_picked, status_msg) = if mtype == "tv" {
                            let files = torrserve::fetch_torrent_files(&client_c, &cfg_c, &magnet).await;
                            let matched = torrserve::try_match_episode_file(&files, sel_s, sel_e);
                            let count = files.len();
                            if let Ok(mut st) = st2.lock() {
                                st.active_series_files = files;
                            }
                            match matched {
                                Some((idx, fname)) => {
                                    let short_name = fname.rsplit(['/', '\\']).next().unwrap_or(&fname).to_string();
                                    logger::log(&format!("Matched S{sel_s:02}E{sel_e:02} -> file index {idx} ({short_name})"));
                                    (idx, short_name.clone(), format!("Запуск S{sel_s:02}E{sel_e:02} • файл #{idx}: {short_name}"))
                                }
                                None => {
                                    logger::log(&format!("Matched S{sel_s:02}E{sel_e:02} -> fallback index 1 (files={count})"));
                                    (1, String::new(), format!("Метаданные ещё грузятся (файлов: {count}), запуск #1"))
                                }
                            }
                        } else {
                            let files = torrserve::fetch_torrent_files(&client_c, &cfg_c, &magnet).await;
                            let first_id = files.first().map(|f| f.id).unwrap_or(1);
                            let first_name = files
                                .first()
                                .map(|f| f.path.rsplit(['/', '\\']).next().unwrap_or(&f.path).to_string())
                                .unwrap_or_default();
                            if let Ok(mut st) = st2.lock() {
                                st.active_series_files = files;
                            }
                            (first_id, first_name, "Запуск видеопотока через TorrServe...".to_string())
                        };
                        if let Ok(mut st) = st2.lock() {
                            st.active_play_file_idx = file_idx;
                            st.active_play_file_name = file_name_picked;
                        }

                        let url = torrserve::stream_url(&cfg_c, &magnet, file_idx);
                        let w_launch = weak2.clone();
                        let st_launch = Arc::clone(&st2);
                        let cfg_launch = cfg_c.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = w_launch.upgrade() {
                                w2.set_torrserve_alive(true);
                                w2.set_status_banner(SharedString::from(""));
                                w2.set_player_stream_url(SharedString::from(url.as_str()));
                                w2.set_player_title(SharedString::from(display_title.as_str()));
                                push_player_log(&st_launch, &w2, &status_msg, true);
                                w2.set_show_next_episode(mtype == "tv" && cfg_launch.auto_next_episode);

                                let mpv_opt = st_launch.lock().unwrap().mpv.clone();
                                if external_vlc || cfg_launch.use_external_player_only || mpv_opt.is_none() {
                                    if let Err(e) = launch_external_vlc(&cfg_launch.vlc_path, &url, &display_title) {
                                        w2.set_status_banner(SharedString::from(e));
                                    }
                                } else if let Some(mpv) = mpv_opt {
                                    {
                                        let mut st = st_launch.lock().unwrap();
                                        st.last_player_activity = Instant::now();
                                        st.audio_track_ids.clear();
                                        st.sub_track_ids.clear();
                                        st.pending_series_track_apply = !st.active_play_key.is_empty();
                                        st.pending_cache_cleanup_magnet = None;
                                    }
                                    w2.set_player_warning(SharedString::from(""));
                                    w2.set_player_active_audio_id(0);
                                    w2.set_player_active_sub_id(0);
                                    w2.set_player_hud_visible(true);
                                    w2.set_player_audio_open(false);
                                    w2.set_player_sub_open(false);
                                    w2.set_player_vol_open(false);
                                    w2.set_player_audio_tracks(ModelRc::default());
                                    w2.set_player_sub_tracks(ModelRc::default());
                                    mpv.load_url(&url);
                                    w2.set_active_tab(SharedString::from("player"));
                                }
                            }
                        });

                        // Live TorrServe status polling while player is active
                        loop {
                            tokio::time::sleep(Duration::from_millis(1000)).await;
                            let (keep_going, active_mag, needs_files, mtype_cur) = {
                                let st = st2.lock().unwrap();
                                (
                                    st.player_poll_gen == my_poll_gen && !st.active_play_magnet.is_empty(),
                                    st.active_play_magnet.clone(),
                                    st.active_series_files.is_empty(),
                                    st.active_play_mtype.clone(),
                                )
                            };
                            if !keep_going {
                                break;
                            }
                            if let Some(info) = torrserve::fetch_torrent_status(&client_c, &cfg_c, &active_mag).await {
                                let mut log_msg: Option<String> = None;
                                let mut files_msg: Option<String> = None;
                                let mut switch_stream: Option<(String, Option<Arc<MpvPlayer>>, String)> = None;
                                {
                                    let mut st = st2.lock().unwrap();
                                    if st.player_poll_gen != my_poll_gen {
                                        break;
                                    }
                                    if needs_files && !info.files.is_empty() {
                                        let n = info.files.len();
                                        st.active_series_files = info.files;
                                        if mtype_cur == "tv" {
                                            files_msg = Some(format!("TorrServe: получен список серий ({n} видео)"));
                                            let (sel_s, sel_e) = (st.selected_season, st.selected_episode);
                                            if let Some((new_idx, new_fname)) = torrserve::try_match_episode_file(&st.active_series_files, sel_s, sel_e) {
                                                let short_name = new_fname.rsplit(['/', '\\']).next().unwrap_or(&new_fname).to_string();
                                                st.active_play_file_name = short_name.clone();
                                                if new_idx != st.active_play_file_idx {
                                                    st.active_play_file_idx = new_idx;
                                                    st.pending_series_track_apply = true;
                                                    st.audio_track_ids.clear();
                                                    st.sub_track_ids.clear();
                                                    let new_url = torrserve::stream_url(&cfg_c, &active_mag, new_idx);
                                                    let smsg = format!("TorrServe: автопереключение на S{sel_s:02}E{sel_e:02} • файл #{new_idx}: {short_name}");
                                                    switch_stream = Some((new_url, st.mpv.clone(), smsg));
                                                }
                                            }
                                        }
                                    }
                                    let mbps = info.download_speed / (1024.0 * 1024.0);
                                    st.last_torrserve_speed_mbps = mbps;
                                    let stat_s = info.stat_string.trim().to_string();
                                    if !stat_s.is_empty() && stat_s != st.last_torrserve_stat {
                                        st.last_torrserve_stat = stat_s.clone();
                                        log_msg = Some(format!(
                                            "TorrServe: {stat_s} • {mbps:.2} МБ/с • пиры: {}/{}",
                                            info.active_peers, info.total_peers
                                        ));
                                    }
                                }
                                let mbps = info.download_speed / (1024.0 * 1024.0);
                                let live_line = if info.stat_string.trim().is_empty() {
                                    format!("TorrServe: {mbps:.2} МБ/с • пиры: {}/{}", info.active_peers, info.total_peers)
                                } else {
                                    format!(
                                        "TorrServe: {} • {mbps:.2} МБ/с • пиры: {}/{}",
                                        info.stat_string.trim(),
                                        info.active_peers,
                                        info.total_peers
                                    )
                                };
                                let w_poll = weak2.clone();
                                let st_poll = Arc::clone(&st2);
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(w2) = w_poll.upgrade() {
                                        if w2.get_active_tab() != "player" {
                                            st_poll.lock().unwrap().player_poll_gen += 1;
                                            return;
                                        }
                                        if let Some(fm) = files_msg {
                                            push_player_log(&st_poll, &w2, &fm, false);
                                        }
                                        if let Some((new_url, mpv_opt, smsg)) = switch_stream {
                                            w2.set_player_stream_url(SharedString::from(new_url.as_str()));
                                            w2.set_player_active_audio_id(0);
                                            w2.set_player_active_sub_id(0);
                                            w2.set_player_audio_tracks(ModelRc::default());
                                            w2.set_player_sub_tracks(ModelRc::default());
                                            push_player_log(&st_poll, &w2, &smsg, true);
                                            if let Some(mpv) = mpv_opt {
                                                mpv.load_url(&new_url);
                                            }
                                        } else if let Some(lm) = log_msg {
                                            push_player_log(&st_poll, &w2, &lm, true);
                                        } else {
                                            w2.set_player_status(SharedString::from(live_line.as_str()));
                                        }
                                    }
                                });
                            }
                        }
                    }
                    Err(err) => {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                w2.set_player_loading(false);
                                if w2.get_active_tab() == "player" {
                                    w2.set_active_tab(SharedString::from("details"));
                                }
                                w2.set_status_banner(SharedString::from(format!("TorrServe: {err}")));
                            }
                        });
                    }
                }
            });
        });
    }

    // Player controls
    {
        let st_arc = Arc::clone(&state);
        win.on_player_toggle_pause(move || {
            if let Some(mpv) = st_arc.lock().unwrap().mpv.as_ref() {
                mpv.toggle_pause();
            }
        });
    }
    {
        let st_arc = Arc::clone(&state);
        win.on_player_seek_rel(move |sec| {
            if let Some(mpv) = st_arc.lock().unwrap().mpv.as_ref() {
                mpv.seek_relative(sec as f64);
            }
        });
    }
    {
        let st_arc = Arc::clone(&state);
        win.on_player_seek_abs(move |sec| {
            if let Some(mpv) = st_arc.lock().unwrap().mpv.as_ref() {
                mpv.seek_absolute(sec as f64);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_player_set_volume(move |vol| {
            if let Some(mpv) = st_arc.lock().unwrap().mpv.as_ref() {
                mpv.set_volume(vol as i64);
            }
            if let Some(w) = weak.upgrade() {
                w.set_player_volume(vol);
            }
        });
    }
    {
        let st_arc = Arc::clone(&state);
        win.on_player_select_audio(move |id| {
            let mut st = st_arc.lock().unwrap();
            if let Some(mpv) = st.mpv.as_ref() {
                mpv.set_audio_id(id as i64);
            }
            if !st.active_play_key.is_empty() {
                if let Some((_, lbl)) = st.audio_track_ids.iter().find(|(tid, _)| *tid == id as i64).cloned() {
                    let key = st.active_play_key.clone();
                    let pref = st.lib.series_prefs.entry(key).or_default();
                    pref.audio_label = Some(lbl);
                    let _ = save_library(&st.root, &st.lib);
                }
            }
        });
    }
    {
        let st_arc = Arc::clone(&state);
        win.on_player_select_sub(move |id| {
            let mut st = st_arc.lock().unwrap();
            if let Some(mpv) = st.mpv.as_ref() {
                mpv.set_sub_id(id as i64);
            }
            if !st.active_play_key.is_empty() {
                let key = st.active_play_key.clone();
                let sub_lbl = st.sub_track_ids.iter().find(|(tid, _)| *tid == id as i64).map(|(_, l)| l.clone());
                let pref = st.lib.series_prefs.entry(key).or_default();
                if id == 0 {
                    pref.sub_disabled = true;
                    pref.sub_label = None;
                } else if let Some(lbl) = sub_lbl {
                    pref.sub_disabled = false;
                    pref.sub_label = Some(lbl);
                }
                let _ = save_library(&st.root, &st.lib);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_player_next_episode(move || {
            let Some(w) = weak.upgrade() else { return };
            let (next_s, next_e, magnet, base_title, has_files, rt_handle, client_c, cfg_c, mpv_opt, matched_now) = {
                let mut st = st_arc.lock().unwrap();
                if let Some(tv_id_str) = st.active_play_key.strip_prefix("tv:") {
                    if let Ok(tv_id) = tv_id_str.parse::<i64>() {
                        let (s, e) = (st.selected_season, st.selected_episode);
                        if mark_episode_watched(&mut st.lib, tv_id, s, e) {
                            let _ = save_library(&st.root, &st.lib);
                        }
                    }
                }
                let next_s = st.selected_season;
                let next_e = st.selected_episode + 1;
                let has_files = !st.active_series_files.is_empty();
                let matched_now = if has_files {
                    torrserve::try_match_episode_file(&st.active_series_files, next_s, next_e)
                } else {
                    None
                };
                (
                    next_s,
                    next_e,
                    st.active_play_magnet.clone(),
                    w.get_detail_card().title.to_string(),
                    has_files,
                    st.rt.handle().clone(),
                    st.client.clone(),
                    st.cfg.clone(),
                    st.mpv.clone(),
                    matched_now,
                )
            };

            if has_files {
                let Some((idx, fname)) = matched_now else {
                    w.set_player_hud_visible(true);
                    w.set_player_warning(SharedString::from(format!(
                        "Серия S{next_s:02}E{next_e:02} не найдена в этом торренте"
                    )));
                    w.set_player_status(SharedString::from(format!(
                        "Серия S{next_s:02}E{next_e:02} отсутствует в торренте"
                    )));
                    return;
                };
                let url = torrserve::stream_url(&cfg_c, &magnet, idx);
                let t = format!("{base_title} — S{next_s:02}E{next_e:02}");
                let short_name = fname.rsplit(['/', '\\']).next().unwrap_or(&fname);
                {
                    let mut st = st_arc.lock().unwrap();
                    st.selected_episode = next_e;
                    st.active_play_file_idx = idx;
                    st.active_play_file_name = short_name.to_string();
                    st.last_player_activity = Instant::now();
                    st.audio_track_ids.clear();
                    st.sub_track_ids.clear();
                    st.pending_series_track_apply = !st.active_play_key.is_empty();
                }
                w.set_player_warning(SharedString::from(""));
                w.set_player_status(SharedString::from(format!(
                    "Переключение на S{next_s:02}E{next_e:02} • файл #{idx}: {short_name}"
                )));
                w.set_player_stream_url(SharedString::from(url.as_str()));
                w.set_player_active_audio_id(0);
                w.set_player_active_sub_id(0);
                w.set_player_title(SharedString::from(t));
                w.set_player_loading(true);
                w.set_player_hud_visible(true);
                w.set_player_audio_tracks(ModelRc::default());
                w.set_player_sub_tracks(ModelRc::default());
                if let Some(mpv) = mpv_opt {
                    mpv.load_url(&url);
                }
                return;
            }

            w.set_player_hud_visible(true);
            w.set_player_status(SharedString::from(format!(
                "Запрос списка файлов TorrServe для S{next_s:02}E{next_e:02}..."
            )));
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            rt_handle.spawn(async move {
                let files = torrserve::fetch_torrent_files(&client_c, &cfg_c, &magnet).await;
                let matched = torrserve::try_match_episode_file(&files, next_s, next_e);
                {
                    let mut st = st2.lock().unwrap();
                    st.active_series_files = files;
                }
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        let Some((idx, fname)) = matched else {
                            w2.set_player_warning(SharedString::from(format!(
                                "Серия S{next_s:02}E{next_e:02} не найдена в этом торренте"
                            )));
                            w2.set_player_status(SharedString::from(format!(
                                "Серия S{next_s:02}E{next_e:02} отсутствует в торренте"
                            )));
                            return;
                        };
                        let url = torrserve::stream_url(&cfg_c, &magnet, idx);
                        let t = format!("{base_title} — S{next_s:02}E{next_e:02}");
                        let short_name = fname.rsplit(['/', '\\']).next().unwrap_or(&fname);
                        {
                            let mut st = st2.lock().unwrap();
                            st.selected_episode = next_e;
                            st.active_play_file_idx = idx;
                            st.active_play_file_name = short_name.to_string();
                            st.last_player_activity = Instant::now();
                            st.audio_track_ids.clear();
                            st.sub_track_ids.clear();
                            st.pending_series_track_apply = !st.active_play_key.is_empty();
                        }
                        w2.set_player_warning(SharedString::from(""));
                        w2.set_player_status(SharedString::from(format!(
                            "Переключение на S{next_s:02}E{next_e:02} • файл #{idx}: {short_name}"
                        )));
                        w2.set_player_stream_url(SharedString::from(url.as_str()));
                        w2.set_player_active_audio_id(0);
                        w2.set_player_active_sub_id(0);
                        w2.set_player_title(SharedString::from(t));
                        w2.set_player_hud_visible(true);
                        w2.set_player_audio_tracks(ModelRc::default());
                        w2.set_player_sub_tracks(ModelRc::default());
                        if let Some(mpv) = mpv_opt {
                            mpv.load_url(&url);
                        }
                    }
                });
            });
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_player_open_vlc(move || {
            let Some(w) = weak.upgrade() else { return };
            let url = w.get_player_stream_url().to_string();
            let title = w.get_player_title().to_string();
            let (vlc_path, mpv) = {
                let st = st_arc.lock().unwrap();
                (st.cfg.vlc_path.clone(), st.mpv.clone())
            };
            if let Some(m) = mpv {
                m.stop();
            }
            w.window().set_fullscreen(false);
            w.set_active_tab(SharedString::from("details"));
            if let Err(e) = launch_external_vlc(&vlc_path, &url, &title) {
                w.set_status_banner(SharedString::from(e));
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_player_close(move || {
            let (mpv_opt, cleanup_opt) = {
                let mut st = st_arc.lock().unwrap();
                if let Some(m) = st.mpv.clone() {
                    let pst = m.get_state();
                    if pst.duration > 30.0 && pst.position >= 5.0 && !st.active_play_key.is_empty() {
                        let key = st.active_play_key.clone();
                        let ratio = pst.position / pst.duration;
                        let prog = WatchProgress {
                            position_sec: if ratio >= 0.95 { 0.0 } else { pst.position },
                            duration_sec: pst.duration,
                            magnet: st.active_play_magnet.clone(),
                            torrent_title: st.active_play_tor_title.clone(),
                            season: st.selected_season,
                            episode: st.selected_episode,
                        };
                        st.lib.progress.insert(key, prog);
                        let _ = save_library(&st.root, &st.lib);
                    }
                }
                let cleanup = st.pending_cache_cleanup_magnet.take().map(|m| {
                    (st.rt.handle().clone(), st.client.clone(), st.cfg.clone(), m)
                });
                (st.mpv.clone(), cleanup)
            };
            if let Some(m) = mpv_opt.as_ref() {
                m.stop();
            }
            if let Some((rt_handle, client_c, cfg_c, magnet)) = cleanup_opt {
                rt_handle.spawn(async move {
                    torrserve::remove_torrent_cache(&client_c, &cfg_c, &magnet).await;
                });
            }
            if let Some(w) = weak.upgrade() {
                w.window().set_fullscreen(false);
                w.set_player_loading(false);
                w.set_active_tab(SharedString::from("details"));
                refresh_cache_status_async(&w, &st_arc);
                let card = w.get_detail_card();
                let key = format!("{}:{}", card.media_type, card.id);
                {
                    let st = st_arc.lock().unwrap();
                    if let Some(p) = st.lib.progress.get(&key) {
                        if card.media_type == "tv" && p.season > 0 && p.episode > 0 {
                            if p.position_sec > 5.0 {
                                w.set_detail_resume_label(SharedString::from(format!("S{:02}E{:02} • {}", p.season, p.episode, format_time(p.position_sec))));
                            } else {
                                w.set_detail_resume_label(SharedString::from(format!("S{:02}E{:02}", p.season, p.episode)));
                            }
                        } else if p.position_sec > 5.0 {
                            w.set_detail_resume_label(SharedString::from(format_time(p.position_sec)));
                        }
                    }
                }
                if card.media_type == "tv" {
                    let tv_id = card.id as i64;
                    let tv_key = format!("tv:{tv_id}");
                    let st = st_arc.lock().unwrap();
                    let watched_set = st.lib.watched_episodes.get(&tv_key);
                    let current_ep = st
                        .lib
                        .progress
                        .get(&tv_key)
                        .filter(|p| p.season > 0 && p.episode > 0)
                        .map(|p| (p.season, p.episode));
                    let model = w.get_detail_episodes();
                    let mut updated = Vec::with_capacity(model.row_count());
                    for i in 0..model.row_count() {
                        if let Some(mut item) = model.row_data(i) {
                            let ep_key = format!("{}:{}", item.season, item.episode);
                            item.watched = watched_set.is_some_and(|v| v.iter().any(|x| x == &ep_key));
                            item.current = current_ep == Some((item.season, item.episode));
                            updated.push(item);
                        }
                    }
                    w.set_detail_episodes(ModelRc::new(VecModel::from(updated)));
                }
            }
        });
    }

    // Component Setup Modal callbacks
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_download_torrserver(move || {
            let Some(w) = weak.upgrade() else { return };
            w.set_setup_busy(true);
            w.set_setup_status(SharedString::from("Скачивание TorrServer.exe с GitHub (~100 МБ)..."));
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c, root_c, cfg_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.root.clone(), st.cfg.clone())
            };
            rt_handle.spawn(async move {
                let res = torrserve::download_torrserve(&client_c, &root_c).await;
                let running = if res.is_ok() {
                    torrserve::ensure_running(&client_c, &root_c, &cfg_c).await.is_ok()
                } else {
                    false
                };
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        w2.set_setup_busy(false);
                        match res {
                            Ok(()) => {
                                w2.set_has_torrserver(true);
                                w2.set_torrserve_alive(running);
                                w2.set_setup_status(SharedString::from("TorrServer установлен и запущен!"));
                                if w2.get_has_libmpv() || w2.get_use_external_player() {
                                    w2.set_show_setup_modal(false);
                                }
                            }
                            Err(e) => w2.set_setup_status(SharedString::from(format!("Ошибка: {e}"))),
                        }
                        let _ = st2;
                    }
                });
            });
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_download_libmpv(move || {
            let Some(w) = weak.upgrade() else { return };
            w.set_setup_busy(true);
            w.set_setup_status(SharedString::from("Скачивание libmpv-2.dll с GitHub (~32 МБ архив)..."));
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c, root_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.root.clone())
            };
            rt_handle.spawn(async move {
                let res = torrserve::download_libmpv(&client_c, &root_c).await;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        w2.set_setup_busy(false);
                        match res {
                            Ok(()) => {
                                let mpv_new = MpvPlayer::new(&root_c).ok();
                                let loaded = mpv_new.is_some();
                                {
                                    let mut st = st2.lock().unwrap();
                                    st.mpv = mpv_new;
                                    st.cfg.use_external_player_only = false;
                                    let _ = save_config(&st.root, &st.cfg);
                                }
                                w2.set_has_libmpv(loaded);
                                w2.set_use_external_player(false);
                                w2.set_setup_status(SharedString::from(if loaded {
                                    "Встроенный плеер libmpv готов к работе!"
                                } else {
                                    "DLL скачана, перезапустите приложение."
                                }));
                                if w2.get_has_torrserver() && loaded {
                                    w2.set_show_setup_modal(false);
                                }
                            }
                            Err(e) => w2.set_setup_status(SharedString::from(format!("Ошибка: {e}"))),
                        }
                    }
                });
            });
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_choose_external_player(move || {
            let Some(w) = weak.upgrade() else { return };
            {
                let mut st = st_arc.lock().unwrap();
                st.cfg.use_external_player_only = true;
                let vlc = w.get_cfg_vlc_path().to_string().trim().to_string();
                if !vlc.is_empty() {
                    st.cfg.vlc_path = vlc;
                }
                let _ = save_config(&st.root, &st.cfg);
            }
            w.set_use_external_player(true);
            w.set_setup_status(SharedString::from("Выбран внешний плеер."));
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_finish_setup(move || {
            let Some(w) = weak.upgrade() else { return };
            let (rt_handle, client_c, root_c, cfg_c) = {
                let mut st = st_arc.lock().unwrap();
                st.cfg.first_run_done = true;
                st.cfg.kinopoisk_api_key = w.get_cfg_kp_key().to_string().trim().to_string();
                st.cfg.torrserve_use_disk = w.get_cfg_torrserve_use_disk();
                st.cfg.torrserve_remove_on_drop = w.get_cfg_torrserve_remove_on_drop();
                st.cfg.use_external_player_only = w.get_use_external_player();
                let vlc = w.get_cfg_vlc_path().to_string().trim().to_string();
                if !vlc.is_empty() {
                    st.cfg.vlc_path = vlc;
                }
                let _ = save_config(&st.root, &st.cfg);
                (st.rt.handle().clone(), st.client.clone(), st.root.clone(), st.cfg.clone())
            };
            rt_handle.spawn(async move {
                torrserve::configure_ram_buffer(&client_c, &root_c, &cfg_c).await;
            });
            w.set_show_setup_modal(false);
            w.set_status_banner(SharedString::from("Настройка завершена!"));
        });
    }

    // Settings
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_save_settings(move || {
            let Some(w) = weak.upgrade() else { return };
            let (rt_handle, client_c, root_c, cfg_c) = {
                let mut st = st_arc.lock().unwrap();
                st.cfg.tmdb_api_key = w.get_cfg_tmdb_key().to_string().trim().to_string();
                st.cfg.kinopoisk_api_key = w.get_cfg_kp_key().to_string().trim().to_string();
                st.cfg.cub_email = w.get_cfg_cub_email().to_string().trim().to_string();
                st.cfg.cub_token = w.get_cfg_cub_token().to_string().trim().to_string();
                st.cfg.torrserve_url = w.get_cfg_torrserve_url().to_string().trim().to_string();
                st.cfg.torrserve_cache_mb = w.get_cfg_cache_mb().to_string().trim().parse().unwrap_or(384);
                st.cfg.torrserve_use_disk = w.get_cfg_torrserve_use_disk();
                st.cfg.torrserve_save_path = w.get_cfg_torrserve_save_path().to_string().trim().to_string();
                st.cfg.torrserve_remove_on_drop = w.get_cfg_torrserve_remove_on_drop();
                st.cfg.vlc_path = w.get_cfg_vlc_path().to_string().trim().to_string();
                st.cfg.use_external_player_only = w.get_use_external_player();
                st.cfg.watched_threshold_pct = w.get_cfg_watched_threshold().clamp(50, 99);
                st.cfg.seek_step_sec = w.get_cfg_seek_step().clamp(3, 60);
                st.cfg.auto_next_episode = w.get_cfg_auto_next_ep();
                st.cfg.default_quality = w.get_cfg_default_quality().to_string();
                st.cfg.hide_zero_seeds = w.get_cfg_hide_zero_seeds();
                st.cfg.pref_audio_lang = w.get_cfg_pref_audio().to_string();
                st.cfg.default_subs_enabled = w.get_cfg_default_subs();
                st.cfg.timeout_sec = w.get_cfg_timeout_sec().to_string().trim().parse().unwrap_or(12).clamp(3, 60);
                st.cfg.log_level = w.get_cfg_log_level().to_string();
                st.cfg.auto_report_crashes = w.get_cfg_auto_report();
                logger::set_level(if st.cfg.log_level.eq_ignore_ascii_case("debug") {
                    logger::LogLevel::Debug
                } else {
                    logger::LogLevel::Info
                });
                let _ = save_config(&st.root, &st.cfg);
                (st.rt.handle().clone(), st.client.clone(), st.root.clone(), st.cfg.clone())
            };
            rt_handle.spawn(async move {
                torrserve::configure_ram_buffer(&client_c, &root_c, &cfg_c).await;
            });
            w.set_status_banner(SharedString::from("Настройки сохранены!"));
            load_home_async(&w, &st_arc);
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_add_jacred_url(move |raw| {
            let Some(w) = weak.upgrade() else { return };
            let mut u = raw.trim().trim_end_matches('/').to_string();
            if u.is_empty() {
                return;
            }
            if !u.starts_with("http://") && !u.starts_with("https://") {
                u = format!("https://{u}");
            }
            let (jurls, cfg_clone) = {
                let mut st = st_arc.lock().unwrap();
                st.cfg.jacred_disabled_urls.retain(|x| !x.eq_ignore_ascii_case(&u));
                if !st.cfg.jacred_urls.iter().any(|x| x.eq_ignore_ascii_case(&u)) {
                    st.cfg.jacred_urls.push(u);
                }
                let _ = save_config(&st.root, &st.cfg);
                (
                    st.cfg.jacred_urls.iter().map(|s| SharedString::from(s.as_str())).collect::<Vec<_>>(),
                    st.cfg.clone(),
                )
            };
            w.set_cfg_jacred_urls(ModelRc::new(VecModel::from(jurls)));
            sync_jacred_items_ui(&w, &cfg_clone);
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_remove_jacred_url(move |idx| {
            let Some(w) = weak.upgrade() else { return };
            let (jurls, cfg_clone) = {
                let mut st = st_arc.lock().unwrap();
                if idx >= 0 && (idx as usize) < st.cfg.jacred_urls.len() {
                    st.cfg.jacred_urls.remove(idx as usize);
                    let _ = save_config(&st.root, &st.cfg);
                }
                (
                    st.cfg.jacred_urls.iter().map(|s| SharedString::from(s.as_str())).collect::<Vec<_>>(),
                    st.cfg.clone(),
                )
            };
            w.set_cfg_jacred_urls(ModelRc::new(VecModel::from(jurls)));
            sync_jacred_items_ui(&w, &cfg_clone);
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_toggle_jacred_url(move |raw| {
            let Some(w) = weak.upgrade() else { return };
            let u = raw.trim().to_string();
            let (jurls, cfg_clone) = {
                let mut st = st_arc.lock().unwrap();
                if let Some(pos) = st.cfg.jacred_urls.iter().position(|x| x.eq_ignore_ascii_case(&u)) {
                    let removed = st.cfg.jacred_urls.remove(pos);
                    if !st.cfg.jacred_disabled_urls.iter().any(|x| x.eq_ignore_ascii_case(&removed)) {
                        st.cfg.jacred_disabled_urls.push(removed);
                    }
                } else if let Some(pos) = st.cfg.jacred_disabled_urls.iter().position(|x| x.eq_ignore_ascii_case(&u)) {
                    let enabled = st.cfg.jacred_disabled_urls.remove(pos);
                    if !st.cfg.jacred_urls.iter().any(|x| x.eq_ignore_ascii_case(&enabled)) {
                        st.cfg.jacred_urls.push(enabled);
                    }
                }
                let _ = save_config(&st.root, &st.cfg);
                (
                    st.cfg.jacred_urls.iter().map(|s| SharedString::from(s.as_str())).collect::<Vec<_>>(),
                    st.cfg.clone(),
                )
            };
            w.set_cfg_jacred_urls(ModelRc::new(VecModel::from(jurls)));
            sync_jacred_items_ui(&w, &cfg_clone);
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_remove_jacred_url_item(move |raw| {
            let Some(w) = weak.upgrade() else { return };
            let u = raw.trim().to_string();
            let (jurls, cfg_clone) = {
                let mut st = st_arc.lock().unwrap();
                st.cfg.jacred_urls.retain(|x| !x.eq_ignore_ascii_case(&u));
                st.cfg.jacred_disabled_urls.retain(|x| !x.eq_ignore_ascii_case(&u));
                let _ = save_config(&st.root, &st.cfg);
                (
                    st.cfg.jacred_urls.iter().map(|s| SharedString::from(s.as_str())).collect::<Vec<_>>(),
                    st.cfg.clone(),
                )
            };
            w.set_cfg_jacred_urls(ModelRc::new(VecModel::from(jurls)));
            sync_jacred_items_ui(&w, &cfg_clone);
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_reset_jacred_urls(move || {
            let Some(w) = weak.upgrade() else { return };
            let (jurls, cfg_clone) = {
                let mut st = st_arc.lock().unwrap();
                st.cfg.jacred_urls = AppConfig::default().jacred_urls;
                st.cfg.jacred_disabled_urls.clear();
                let _ = save_config(&st.root, &st.cfg);
                (
                    st.cfg.jacred_urls.iter().map(|s| SharedString::from(s.as_str())).collect::<Vec<_>>(),
                    st.cfg.clone(),
                )
            };
            w.set_cfg_jacred_urls(ModelRc::new(VecModel::from(jurls)));
            sync_jacred_items_ui(&w, &cfg_clone);
            w.set_jacred_test_status(SharedString::from("Список JacRed сброшен по умолчанию."));
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_test_jacred_urls(move || {
            let Some(w) = weak.upgrade() else { return };
            w.set_jacred_test_status(SharedString::from("Проверка серверов JacRed..."));
            let weak2 = weak.clone();
            let (rt_handle, client_c, urls) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.cfg.jacred_urls.clone())
            };
            rt_handle.spawn(async move {
                let mut parts = Vec::new();
                for u in urls {
                    let probe = format!("{}/api/v1.0/torrents?query=test", u.trim_end_matches('/'));
                    let ok = match tokio::time::timeout(
                        Duration::from_secs(5),
                        client_c.get(&probe).send(),
                    )
                    .await
                    {
                        Ok(Ok(r)) if r.status().is_success() => "OK".to_string(),
                        Ok(Ok(r)) => format!("HTTP {}", r.status().as_u16()),
                        _ => "Недоступен".to_string(),
                    };
                    let host = u.trim_start_matches("https://").trim_start_matches("http://");
                    parts.push(format!("{host}: {ok}"));
                }
                let msg = if parts.is_empty() {
                    "Список серверов пуст".to_string()
                } else {
                    parts.join("  |  ")
                };
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        w2.set_jacred_test_status(SharedString::from(msg));
                    }
                });
            });
        });
    }
    {
        let make_qr = |url: &str| -> slint::Image {
            if let Some((qw, qh, qbuf)) = kinolampa_core::qr::render_qr_rgba(url, 6) {
                let pb = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&qbuf, qw, qh);
                slint::Image::from_rgba8(pb)
            } else {
                slint::Image::default()
            }
        };
        win.set_app_version(SharedString::from(env!("CARGO_PKG_VERSION")));
        win.set_qr_kp(make_qr("https://kinopoiskapiunofficial.tech"));
        win.set_qr_cub_reg(make_qr("https://cub.red"));
        win.set_qr_bot(make_qr("https://t.me/Kinolampa_bot"));
        win.set_qr_github(make_qr("https://github.com/npantyukhin/KinoLampa"));
    }
    {
        let weak = win.as_weak();
        win.on_copy_text(move |txt| {
            let s = txt.to_string();
            let ok = copy_text_to_clipboard(&s);
            if let Some(w) = weak.upgrade() {
                if ok {
                    w.set_status_banner(SharedString::from(format!("Скопировано: {s}")));
                }
            }
        });
    }
    {
        let st_arc = Arc::clone(&state);
        win.on_open_logs_folder(move || {
            let root = st_arc.lock().unwrap().root.clone();
            let dir = logger::logs_dir(&root);
            let target = if dir.exists() { dir } else { root };
            let _ = std::process::Command::new("explorer").arg(target).spawn();
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_send_diagnostic_report(move || {
            let Some(w) = weak.upgrade() else { return };
            w.set_report_busy(true);
            w.set_report_status(SharedString::from("Сбор логов и отправка..."));
            let (rt_h, client_c, root_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.root.clone())
            };
            let w2 = w.as_weak();
            rt_h.spawn(async move {
                let hw = logger::collect_hardware_info("");
                let tail = logger::log_tail(&root_c, 120);
                let outcome = logger::send_report_to_bot(
                    &client_c,
                    "https://kinolampa-bot.npantyukhin.workers.dev",
                    "manual",
                    &hw,
                    &tail,
                    env!("CARGO_PKG_VERSION"),
                )
                .await;
                let msg = match outcome {
                    logger::ReportOutcome::Sent => "Отчёт отправлен разработчику!",
                    logger::ReportOutcome::Duplicate => "Похожий отчёт уже отправлен за последние 24 часа.",
                    logger::ReportOutcome::RateLimited => "Слишком много отчётов, попробуйте чуть позже.",
                    logger::ReportOutcome::Failed(e) => {
                        logger::log(&format!("Manual report failed: {e}"));
                        "Не удалось отправить отчёт (проверьте сеть)."
                    }
                };
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(win2) = w2.upgrade() {
                        win2.set_report_busy(false);
                        win2.set_report_status(SharedString::from(msg));
                    }
                });
            });
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_clear_watch_history(move || {
            let Some(w) = weak.upgrade() else { return };
            {
                let mut st = st_arc.lock().unwrap();
                st.lib.history.clear();
                st.lib.progress.clear();
                st.lib.watched_episodes.clear();
                let _ = save_library(&st.root, &st.lib);
            }
            w.set_continue_items(ModelRc::default());
            w.set_status_banner(SharedString::from("История просмотра очищена."));
        });
    }

    // CUB Login & Sync
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_cub_login(move || {
            let Some(w) = weak.upgrade() else { return };
            let email = w.get_cfg_cub_email().to_string();
            let pass = w.get_cfg_cub_password().to_string();
            w.set_status_banner(SharedString::from("Вход в CUB..."));
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone())
            };
            rt_handle.spawn(async move {
                let res = api::cub::cub_signin(&client_c, &email, &pass).await;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        match res {
                            Ok(tok) => {
                                w2.set_cfg_cub_token(SharedString::from(tok.as_str()));
                                {
                                    let mut st = st2.lock().unwrap();
                                    st.cfg.cub_email = email;
                                    st.cfg.cub_token = tok;
                                    let _ = save_config(&st.root, &st.cfg);
                                }
                                w2.set_status_banner(SharedString::from("Вход в CUB выполнен!"));
                                w2.invoke_cub_sync();
                            }
                            Err(e) => w2.set_status_banner(SharedString::from(format!("CUB: {e}"))),
                        }
                    }
                });
            });
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_cub_sync(move || {
            let Some(w) = weak.upgrade() else { return };
            let tok = w.get_cfg_cub_token().to_string();
            if tok.trim().is_empty() {
                return;
            }
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c, initial_pid) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.cub_active_profile_id)
            };
            rt_handle.spawn(async move {
                let pid = if initial_pid > 0 {
                    initial_pid
                } else {
                    api::cub::fetch_active_profile_id(&client_c, &tok).await.unwrap_or(0)
                };
                let profs_res = api::cub::fetch_profiles(&client_c, &tok).await.unwrap_or_default();
                let res = api::cub::cub_fetch_bookmarks(
                    &client_c,
                    &tok,
                    if pid > 0 { Some(pid) } else { None },
                )
                .await;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        if !profs_res.is_empty() {
                            st2.lock().unwrap().cub_profiles_cache = profs_res.clone();
                            let items: Vec<CubProfileData> = profs_res
                                .into_iter()
                                .map(|p| CubProfileData {
                                    id: p.id as i32,
                                    name: SharedString::from(p.name),
                                    icon: SharedString::from(p.icon),
                                    main: if pid > 0 { p.id == pid } else { p.main },
                                })
                                .collect();
                            w2.set_cub_profiles(ModelRc::new(VecModel::from(items)));
                        }
                        match res {
                            Ok(bm) => {
                                let fc = bm.favs.len();
                                let wc = bm.wath.len();
                                let hc = bm.hist.len();
                                {
                                    let mut st = st2.lock().unwrap();
                                    if pid > 0 {
                                        st.cub_active_profile_id = pid;
                                        if st.cfg.cub_profile_id == 0 {
                                            st.cfg.cub_profile_id = pid;
                                            let _ = save_config(&st.root, &st.cfg);
                                        }
                                    }
                                    st.cub_favs_cache = bm.favs;
                                    st.cub_wath_cache = bm.wath;
                                    st.cub_hist_cache = bm.hist;
                                    st.cub_bookmark_ids = bm.id_map;
                                    st.cub_favs_shown = 20;
                                    st.cub_wath_shown = 20;
                                    st.cub_hist_shown = 20;
                                }
                                if pid > 0 {
                                    w2.set_cub_active_profile_id(pid as i32);
                                }
                                let tab = w2.get_active_tab().to_string();
                                if tab == "home" {
                                    load_home_async(&w2, &st2);
                                } else if tab == "favorites" {
                                    show_favorites_page(&w2, &st2);
                                } else if tab == "watch_later" {
                                    show_watch_later_page(&w2, &st2);
                                } else if tab == "history" {
                                    show_history_page(&w2, &st2);
                                }
                                w2.set_status_banner(SharedString::from(format!(
                                    "CUB синхронизирован: Избранное ({fc}), Позже ({wc}), История ({hc})"
                                )));
                                check_new_episodes_async(&w2, &st2);
                            }
                            Err(e) => w2.set_status_banner(SharedString::from(format!("CUB: {e}"))),
                        }
                    }
                });
            });
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_open_cub_profiles(move || {
            let Some(w) = weak.upgrade() else { return };
            let tok = w.get_cfg_cub_token().to_string();
            if tok.trim().is_empty() {
                w.invoke_navigate(SharedString::from("settings"));
                return;
            }
            w.set_show_cub_profiles(true);
            w.set_cub_profiles_loading(true);
            w.set_cub_profiles_error(SharedString::from(""));
            let weak2 = weak.clone();
            let (rt_handle, client_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone())
            };
            rt_handle.spawn(async move {
                let res = api::cub::fetch_profiles(&client_c, &tok).await;
                let active_id = api::cub::fetch_active_profile_id(&client_c, &tok).await.unwrap_or(0);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        w2.set_cub_profiles_loading(false);
                        match res {
                            Ok(profiles) => {
                                let resolved_id = if active_id > 0 {
                                    active_id
                                } else {
                                    profiles.iter().find(|p| p.main).map(|p| p.id).unwrap_or(0)
                                };
                                w2.set_cub_active_profile_id(resolved_id as i32);
                                let active_name = profiles
                                    .iter()
                                    .find(|p| p.id == resolved_id)
                                    .map(|p| p.name.clone())
                                    .unwrap_or_default();
                                w2.set_cub_active_profile_name(SharedString::from(active_name));
                                let items: Vec<CubProfileData> = profiles
                                    .into_iter()
                                    .map(|p| CubProfileData {
                                        id: p.id as i32,
                                        name: SharedString::from(p.name),
                                        icon: SharedString::from(p.icon),
                                        main: p.id == resolved_id,
                                    })
                                    .collect();
                                w2.set_cub_profiles(ModelRc::new(VecModel::from(items)));
                            }
                            Err(e) => {
                                w2.set_cub_profiles_error(SharedString::from(e));
                            }
                        }
                    }
                });
            });
        });
    }

    // Notifications (New Series Episodes)
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_open_notifs(move || {
            let Some(w) = weak.upgrade() else { return };
            w.set_show_notifs_modal(true);
            if !w.get_notifs_loading() {
                check_new_episodes_async(&w, &st_arc);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_mark_notifs_read(move || {
            let Some(w) = weak.upgrade() else { return };
            let model = w.get_episode_notifs();
            let mut updated = Vec::new();
            let mut new_keys = Vec::new();
            for i in 0..model.row_count() {
                if let Some(mut row) = model.row_data(i) {
                    new_keys.push(row.ep_key.to_string());
                    row.unread = false;
                    updated.push(row);
                }
            }
            {
                let mut st = st_arc.lock().unwrap();
                let mut cfg_changed = false;
                for k in new_keys {
                    if let Some(dev_id) = k.strip_prefix("dev:") {
                        if !st.cfg.seen_news_ids.iter().any(|x| x == dev_id) {
                            st.cfg.seen_news_ids.push(dev_id.to_string());
                            cfg_changed = true;
                        }
                    } else if !st.lib.seen_episode_keys.contains(&k) {
                        st.lib.seen_episode_keys.push(k);
                    }
                }
                if cfg_changed {
                    if st.cfg.seen_news_ids.len() > 100 {
                        let drain = st.cfg.seen_news_ids.len() - 100;
                        st.cfg.seen_news_ids.drain(0..drain);
                    }
                    let _ = save_config(&st.root, &st.cfg);
                }
                if st.lib.seen_episode_keys.len() > 200 {
                    let drain = st.lib.seen_episode_keys.len() - 200;
                    st.lib.seen_episode_keys.drain(0..drain);
                }
                let _ = save_library(&st.root, &st.lib);
            }
            w.set_episode_notifs(ModelRc::default());
            w.set_has_unread_notifs(false);
            let _ = updated;
        });
    }
    {
        let weak = win.as_weak();
        win.on_open_notif_series(move |tv_id, title| {
            let Some(w) = weak.upgrade() else { return };
            let cd = CardData {
                id: tv_id,
                media_type: SharedString::from("tv"),
                title,
                original_title: SharedString::new(),
                year: SharedString::new(),
                rating: SharedString::new(),
                rating_color: Color::from_rgb_u8(107, 114, 128),
                poster: Image::default(),
                overview: SharedString::new(),
                progress_label: SharedString::new(),
                progress_pct: 0.0,
            };
            w.invoke_open_card(cd);
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_select_cub_profile(move |prof_id| {
            let Some(w) = weak.upgrade() else { return };
            let tok = w.get_cfg_cub_token().to_string();
            w.set_cub_profiles_loading(true);
            w.set_cub_profiles_error(SharedString::from(""));
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone())
            };
            rt_handle.spawn(async move {
                let set_res = api::cub::set_active_profile(&client_c, &tok, prof_id as i64).await;
                let list_res = match set_res {
                    Ok(()) => api::cub::fetch_profiles(&client_c, &tok).await,
                    Err(e) => Err(e),
                };
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        w2.set_cub_profiles_loading(false);
                        match list_res {
                            Ok(profiles) => {
                                {
                                    let mut st = st2.lock().unwrap();
                                    st.cub_active_profile_id = prof_id as i64;
                                    st.cfg.cub_profile_id = prof_id as i64;
                                    let _ = save_config(&st.root, &st.cfg);
                                }
                                w2.set_cub_active_profile_id(prof_id);
                                let active_name = profiles
                                    .iter()
                                    .find(|p| p.id == prof_id as i64)
                                    .map(|p| p.name.clone())
                                    .unwrap_or_default();
                                w2.set_cub_active_profile_name(SharedString::from(active_name.as_str()));
                                let items: Vec<CubProfileData> = profiles
                                    .into_iter()
                                    .map(|p| CubProfileData {
                                        id: p.id as i32,
                                        name: SharedString::from(p.name),
                                        icon: SharedString::from(p.icon),
                                        main: p.id == prof_id as i64,
                                    })
                                    .collect();
                                w2.set_cub_profiles(ModelRc::new(VecModel::from(items)));
                                w2.set_show_cub_profiles(false);
                                if !active_name.is_empty() {
                                    w2.set_status_banner(SharedString::from(format!(
                                        "Профиль CUB: {active_name}"
                                    )));
                                }
                                w2.invoke_cub_sync();
                            }
                            Err(e) => {
                                w2.set_cub_profiles_error(SharedString::from(e));
                            }
                        }
                    }
                });
            });
        });
    }

    // Player activity (reset 3s auto-hide HUD timer)
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_player_activity(move || {
            if let Ok(mut st) = st_arc.lock() {
                st.last_player_activity = Instant::now();
            }
            if let Some(w) = weak.upgrade() {
                if !w.get_player_hud_visible() {
                    w.set_player_hud_visible(true);
                }
            }
        });
    }

    // 60Hz player frame + state timer (only renders when mpv has a new frame)
    let timer = Rc::new(Timer::default());
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        let mut tick_count: u32 = 0;
        timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
            let Some(w) = weak.upgrade() else { return };
            tick_count = tick_count.wrapping_add(1);

            if tick_count.is_multiple_of(15) {
                let cur_banner = w.get_status_banner().to_string();
                let should_clear = {
                    let mut st = st_arc.lock().unwrap();
                    if cur_banner != st.last_banner_text {
                        st.last_banner_text = cur_banner.clone();
                        st.last_banner_at = Instant::now();
                        false
                    } else if !cur_banner.is_empty() && !w.get_is_loading() {
                        let ttl = if cur_banner.contains("Ошибка") { 10 } else { 4 };
                        st.last_banner_at.elapsed() >= Duration::from_secs(ttl)
                    } else {
                        false
                    }
                };
                if should_clear {
                    w.set_status_banner(SharedString::from(""));
                    st_arc.lock().unwrap().last_banner_text.clear();
                }
            }

            if w.get_active_tab() != "player" {
                return;
            }
            let mpv_opt = st_arc.lock().unwrap().mpv.clone();
            let Some(mpv) = mpv_opt else { return };

            if let Some(rgba) = mpv.render_frame(1920, 1080) {
                let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&rgba, 1920, 1080);
                w.set_player_frame(Image::from_rgba8(buf));
                if w.get_player_loading() {
                    w.set_player_loading(false);
                }
            }

            if tick_count.is_multiple_of(15) {
                let pst = mpv.get_state();
                if pst.paused_for_cache {
                    w.set_player_loading(true);
                } else if pst.position > 0.2 {
                    w.set_player_loading(false);
                }
                w.set_player_paused(pst.paused);
                w.set_player_pos(pst.position as f32);
                w.set_player_dur(pst.duration.max(1.0) as f32);
                w.set_player_active_audio_id(pst.active_audio_id as i32);
                w.set_player_active_sub_id(pst.active_sub_id as i32);
                w.set_player_time_text(SharedString::from(format!(
                    "{} / {}",
                    format_time(pst.position),
                    format_time(pst.duration)
                )));
                let mut st = st_arc.lock().unwrap();
                let cache_msg = if pst.paused_for_cache {
                    format!("mpv: буферизация {}%", pst.cache_buffering)
                } else if pst.position > 0.5 && !pst.paused {
                    "mpv: воспроизведение".to_string()
                } else {
                    String::new()
                };
                let log_cache = !cache_msg.is_empty() && cache_msg != st.last_mpv_cache_msg;
                if log_cache {
                    st.last_mpv_cache_msg = cache_msg.clone();
                }
                if st.audio_track_ids != pst.audio_tracks {
                    st.audio_track_ids = pst.audio_tracks.clone();
                    let list: Vec<TrackData> = pst
                        .audio_tracks
                        .iter()
                        .map(|(id, lbl)| TrackData {
                            id: *id as i32,
                            label: SharedString::from(lbl.as_str()),
                        })
                        .collect();
                    w.set_player_audio_tracks(ModelRc::new(VecModel::from(list)));
                }
                if st.sub_track_ids != pst.sub_tracks {
                    st.sub_track_ids = pst.sub_tracks.clone();
                    let list: Vec<TrackData> = pst
                        .sub_tracks
                        .iter()
                        .map(|(id, lbl)| TrackData {
                            id: *id as i32,
                            label: SharedString::from(lbl.as_str()),
                        })
                        .collect();
                    w.set_player_sub_tracks(ModelRc::new(VecModel::from(list)));
                }

                if log_cache {
                    drop(st);
                    push_player_log(&st_arc, &w, &cache_msg, false);
                    st = st_arc.lock().unwrap();
                }
                if tick_count.is_multiple_of(60) {
                    let mi = mpv.get_media_info();
                    let file_entry = st
                        .active_series_files
                        .iter()
                        .find(|f| f.id == st.active_play_file_idx);
                    let fname = if st.active_play_file_name.is_empty() {
                        file_entry
                            .map(|f| f.path.rsplit(['/', '\\']).next().unwrap_or(&f.path))
                            .unwrap_or("—")
                    } else {
                        st.active_play_file_name.as_str()
                    };
                    let size_str = match file_entry.map(|f| f.size_bytes).unwrap_or(0) {
                        0 => String::new(),
                        b if b >= 1024 * 1024 * 1024 => format!(" ({:.2} ГБ)", b as f64 / (1024.0 * 1024.0 * 1024.0)),
                        b => format!(" ({:.1} МБ)", b as f64 / (1024.0 * 1024.0)),
                    };
                    let res_str = if mi.width > 0 && mi.height > 0 {
                        format!("{}×{}", mi.width, mi.height)
                    } else {
                        "—".to_string()
                    };
                    let fps_str = if mi.fps > 0.0 { format!("{:.2} fps", mi.fps) } else { "—".to_string() };
                    let vc_str = if mi.video_codec.is_empty() { "—" } else { mi.video_codec.as_str() };
                    let ac_str = if mi.audio_codec.is_empty() { "—" } else { mi.audio_codec.as_str() };
                    let fmt_str = if mi.file_format.is_empty() { "—" } else { mi.file_format.as_str() };
                    let vbr_mbps = mi.video_bitrate / 1_000_000.0;
                    let abr_kbps = mi.audio_bitrate / 1_000.0;
                    let vbr_str = if vbr_mbps > 0.05 { format!(" • {vbr_mbps:.1} Мбит/с") } else { String::new() };
                    let abr_str = if abr_kbps > 1.0 { format!(" • {abr_kbps:.0} кбит/с") } else { String::new() };
                    let ch_str = match mi.channels {
                        0 => String::new(),
                        2 => " • 2.0".to_string(),
                        6 => " • 5.1".to_string(),
                        8 => " • 7.1".to_string(),
                        n => format!(" • {n}ch"),
                    };
                    let sr_str = if mi.samplerate > 0 { format!(" • {} Гц", mi.samplerate) } else { String::new() };
                    let color_str = if !mi.primaries.is_empty() {
                        if mi.gamma.eq_ignore_ascii_case("pq") || mi.gamma.eq_ignore_ascii_case("hlg") {
                            format!(" • {} HDR ({})", mi.primaries, mi.gamma)
                        } else {
                            format!(" • {}", mi.primaries)
                        }
                    } else {
                        String::new()
                    };
                    let hw_str = if !mi.hwdec.is_empty() && mi.hwdec != "no" {
                        format!(" • HW: {}", mi.hwdec)
                    } else {
                        String::new()
                    };
                    let info_txt = format!(
                        "Файл (#{}): {fname}{size_str}\nКонтейнер: {fmt_str}  •  Длительность: {}\nВидео: {vc_str}\n  {res_str} • {fps_str}{vbr_str}{color_str}{hw_str}\nАудио: {ac_str}{ch_str}{sr_str}{abr_str}",
                        st.active_play_file_idx,
                        format_time(pst.duration),
                    );
                    w.set_player_info_text(SharedString::from(info_txt.as_str()));

                    let sample_mbps = if vbr_mbps > 0.05 {
                        vbr_mbps
                    } else {
                        st.last_torrserve_speed_mbps * 8.0
                    };
                    st.player_bitrate_history.push(sample_mbps);
                    if st.player_bitrate_history.len() > 40 {
                        let excess = st.player_bitrate_history.len() - 40;
                        st.player_bitrate_history.drain(..excess);
                    }
                    let max_val = st
                        .player_bitrate_history
                        .iter()
                        .copied()
                        .fold(4.0_f64, f64::max);
                    let bars: Vec<f32> = st
                        .player_bitrate_history
                        .iter()
                        .map(|v| (*v / max_val).clamp(0.05, 1.0) as f32)
                        .collect();
                    w.set_player_bitrate_bars(ModelRc::new(VecModel::from(bars)));
                    w.set_player_graph_label(SharedString::from(format!(
                        "Поток: {vbr_mbps:.1} Мбит/с  •  TorrServe: {:.2} МБ/с  •  Кэш mpv: {:.1} с",
                        st.last_torrserve_speed_mbps,
                        mi.cache_sec
                    )));
                }
                if st.pending_series_track_apply && !pst.audio_tracks.is_empty() {
                    st.pending_series_track_apply = false;
                    if let Some(pref) = st.lib.series_prefs.get(&st.active_play_key).cloned() {
                        let mut warnings = Vec::new();
                        if let Some(ref wanted_audio) = pref.audio_label {
                            if let Some(aid) = find_matching_track(&pst.audio_tracks, wanted_audio) {
                                mpv.set_audio_id(aid);
                                w.set_player_active_audio_id(aid as i32);
                            } else {
                                warnings.push(format!("озвучка «{wanted_audio}»"));
                            }
                        }
                        if pref.sub_disabled {
                            mpv.set_sub_id(0);
                            w.set_player_active_sub_id(0);
                        } else if let Some(ref wanted_sub) = pref.sub_label {
                            if let Some(sid) = find_matching_track(&pst.sub_tracks, wanted_sub) {
                                mpv.set_sub_id(sid);
                                w.set_player_active_sub_id(sid as i32);
                            } else {
                                warnings.push(format!("субтитры «{wanted_sub}»"));
                            }
                        }
                        if !warnings.is_empty() {
                            mpv.set_paused(true);
                            w.set_player_paused(true);
                            w.set_player_hud_visible(true);
                            w.set_player_warning(SharedString::from(format!(
                                "Не найдены: {} — выберите дорожку вручную",
                                warnings.join(", ")
                            )));
                        }
                    } else if !st.cfg.default_subs_enabled {
                        mpv.set_sub_id(0);
                        w.set_player_active_sub_id(0);
                    }
                }

                if pst.duration > 30.0 {
                    if let Some(seek_to) = st.pending_seek_sec.take() {
                        if seek_to < pst.duration * 0.95 {
                            logger::log(&format!("Resuming playback at {seek_to:.1}s"));
                            mpv.seek_absolute(seek_to);
                        }
                    } else if tick_count.is_multiple_of(225) && pst.position >= 15.0 && !st.active_play_key.is_empty() {
                        // Save progress roughly every ~3.5 seconds
                        let key = st.active_play_key.clone();
                        let ratio = pst.position / pst.duration;
                        let threshold = (st.cfg.watched_threshold_pct.clamp(50, 99) as f64) / 100.0;
                        if ratio >= threshold {
                            if let Some(tv_id_str) = key.strip_prefix("tv:") {
                                if let Ok(tv_id) = tv_id_str.parse::<i64>() {
                                    let (s, e) = (st.selected_season, st.selected_episode);
                                    mark_episode_watched(&mut st.lib, tv_id, s, e);
                                }
                            } else if st.cfg.torrserve_use_disk && st.cfg.torrserve_remove_on_drop {
                                st.pending_cache_cleanup_magnet = Some(st.active_play_magnet.clone());
                            }
                        }
                        let prog = WatchProgress {
                            position_sec: if ratio >= 0.95 { 0.0 } else { pst.position },
                            duration_sec: pst.duration,
                            magnet: st.active_play_magnet.clone(),
                            torrent_title: st.active_play_tor_title.clone(),
                            season: st.selected_season,
                            episode: st.selected_episode,
                        };
                        st.lib.progress.insert(key, prog);
                        let _ = save_library(&st.root, &st.lib);
                    }
                }

                let idle = st.last_player_activity.elapsed() >= Duration::from_secs(3);
                drop(st);
                let any_popup = w.get_player_audio_open() || w.get_player_sub_open() || w.get_player_vol_open();
                if idle && !pst.paused && !any_popup && w.get_player_hud_visible() {
                    w.set_player_hud_visible(false);
                }
            }
        });
    }

    if !state.lock().unwrap().cfg.cub_token.trim().is_empty() {
        win.invoke_cub_sync();
    } else {
        check_new_episodes_async(&win, &state);
    }

    // Background 3-minute scheduler for developer news & plans (Gist)
    {
        let st_news = Arc::clone(&state);
        let weak_news = win.as_weak();
        let (rt_news, client_news) = {
            let st = st_news.lock().unwrap();
            (st.rt.handle().clone(), st.client.clone())
        };
        rt_news.spawn(async move {
            let mut announced: std::collections::HashSet<String> = std::collections::HashSet::new();
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(180)).await;
                let dev_news = kinolampa_core::updater::fetch_dev_news(&client_news).await;
                if dev_news.is_empty() {
                    continue;
                }
                let seen_news = {
                    let st = st_news.lock().unwrap();
                    st.cfg.seen_news_ids.clone()
                };
                let first_new = dev_news
                    .iter()
                    .find(|dn| !seen_news.iter().any(|s| s == &dn.id) && !announced.contains(&dn.id))
                    .cloned();
                if let Some(ref item) = first_new {
                    announced.insert(item.id.clone());
                }
                let weak_ui = weak_news.clone();
                let weak_clr = weak_news.clone();
                let banner_msg = first_new.map(|dn| format!("Новость от разработчика: {} — откройте 🔔", dn.title));
                let banner_msg_ui = banner_msg.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = weak_ui.upgrade() {
                        let model = w.get_episode_notifs();
                        let mut existing_eps = Vec::new();
                        let mut any_unread = false;
                        for i in 0..model.row_count() {
                            if let Some(row) = model.row_data(i) {
                                if row.kind != "dev" {
                                    if row.unread {
                                        any_unread = true;
                                    }
                                    existing_eps.push(row);
                                }
                            }
                        }
                        let mut merged: Vec<EpisodeNotifData> = dev_news
                            .into_iter()
                            .filter(|dn| !seen_news.iter().any(|s| s == &dn.id))
                            .map(|dn| {
                                any_unread = true;
                                EpisodeNotifData {
                                    id: 0,
                                    kind: SharedString::from("dev"),
                                    title: SharedString::from(dn.title),
                                    episode_label: SharedString::default(),
                                    body: SharedString::from(dn.body),
                                    air_date: SharedString::from(dn.date),
                                    ep_key: SharedString::from(format!("dev:{}", dn.id)),
                                    unread: true,
                                }
                            })
                            .collect();
                        merged.extend(existing_eps);
                        w.set_episode_notifs(ModelRc::new(VecModel::from(merged)));
                        w.set_has_unread_notifs(any_unread);
                        if let Some(ref msg) = banner_msg_ui {
                            if w.get_status_banner().is_empty() {
                                w.set_status_banner(SharedString::from(msg.as_str()));
                            }
                        }
                    }
                });
                if let Some(msg) = banner_msg {
                    tokio::time::sleep(std::time::Duration::from_secs(8)).await;
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = weak_clr.upgrade() {
                            if w.get_status_banner().as_str() == msg {
                                w.set_status_banner(SharedString::default());
                            }
                        }
                    });
                }
            }
        });
    }

    // Disk Cache Manager
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_refresh_cache_status(move || {
            if let Some(w) = weak.upgrade() {
                refresh_cache_status_async(&w, &st_arc);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_remove_cache_item(move |key, hash| {
            let Some(w) = weak.upgrade() else { return };
            let key_s = key.to_string();
            let hash_s = hash.to_string();
            let (rt_handle, client_c, root_c, cfg_c) = {
                let mut st = st_arc.lock().unwrap();
                st.lib.cached_items.retain(|c| {
                    !( (!key_s.is_empty() && c.key == key_s) || (!hash_s.is_empty() && c.hash.eq_ignore_ascii_case(&hash_s)) )
                });
                let _ = save_library(&st.root, &st.lib);
                (st.rt.handle().clone(), st.client.clone(), st.root.clone(), st.cfg.clone())
            };
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            rt_handle.spawn(async move {
                torrserve::remove_torrent_cache_by_hash(&client_c, &root_c, &cfg_c, &hash_s).await;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        refresh_cache_status_async(&w2, &st2);
                    }
                });
            });
            let _ = w;
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_clear_all_cache(move || {
            let Some(w) = weak.upgrade() else { return };
            let (rt_handle, client_c, root_c, cfg_c, hashes) = {
                let mut st = st_arc.lock().unwrap();
                let hs: Vec<String> = st.lib.cached_items.iter().map(|c| c.hash.clone()).collect();
                st.lib.cached_items.clear();
                let _ = save_library(&st.root, &st.lib);
                (st.rt.handle().clone(), st.client.clone(), st.root.clone(), st.cfg.clone(), hs)
            };
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            rt_handle.spawn(async move {
                let live = torrserve::list_torrents_cache(&client_c, &root_c, &cfg_c).await;
                let mut all_h = hashes;
                for e in live {
                    if !all_h.iter().any(|h| h.eq_ignore_ascii_case(&e.hash)) {
                        all_h.push(e.hash);
                    }
                }
                for h in all_h {
                    torrserve::remove_torrent_cache_by_hash(&client_c, &root_c, &cfg_c, &h).await;
                }
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        refresh_cache_status_async(&w2, &st2);
                    }
                });
            });
            let _ = w;
        });
    }

    // Auto-update: background check on startup + manual check & install
    {
        let st_bg = Arc::clone(&state);
        let weak_bg = win.as_weak();
        let (rt_bg, client_bg) = {
            let st = st_bg.lock().unwrap();
            (st.rt.handle().clone(), st.client.clone())
        };
        rt_bg.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            let current = env!("CARGO_PKG_VERSION");
            if let Ok(rel) = kinolampa_core::updater::fetch_latest_release(&client_bg).await {
                if kinolampa_core::updater::is_newer_version(current, &rel.version)
                    && kinolampa_core::updater::pick_windows_asset(&rel).is_some()
                {
                    let ver = rel.version.clone();
                    let notes = rel.notes.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = weak_bg.upgrade() {
                            w.set_update_available_version(SharedString::from(ver.as_str()));
                            w.set_update_notes(SharedString::from(notes.as_str()));
                            w.set_update_status(SharedString::from(format!(
                                "Доступна новая версия {ver} (текущая {current})"
                            )));
                            if w.get_status_banner().is_empty() {
                                w.set_status_banner(SharedString::from(format!(
                                    "Доступно обновление Kinolampa {ver} — откройте Настройки для установки"
                                )));
                            }
                        }
                    });
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_check_updates(move || {
            let Some(w) = weak.upgrade() else { return };
            w.set_update_busy(true);
            w.set_update_status(SharedString::from("Проверка обновлений на GitHub..."));
            let (rt_handle, client_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone())
            };
            let weak2 = weak.clone();
            rt_handle.spawn(async move {
                let current = env!("CARGO_PKG_VERSION");
                let res = kinolampa_core::updater::fetch_latest_release(&client_c).await;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        w2.set_update_busy(false);
                        match res {
                            Ok(rel) => {
                                if kinolampa_core::updater::is_newer_version(current, &rel.version) {
                                    if kinolampa_core::updater::pick_windows_asset(&rel).is_some() {
                                        w2.set_update_available_version(SharedString::from(rel.version.as_str()));
                                        w2.set_update_notes(SharedString::from(rel.notes.as_str()));
                                        w2.set_update_status(SharedString::from(format!(
                                            "Доступна новая версия {} (текущая {current})",
                                            rel.version
                                        )));
                                    } else {
                                        w2.set_update_available_version(SharedString::default());
                                        w2.set_update_notes(SharedString::default());
                                        w2.set_update_status(SharedString::from(format!(
                                            "Найден релиз {}, но .exe установщик ещё не загружен",
                                            rel.version
                                        )));
                                    }
                                } else {
                                    w2.set_update_available_version(SharedString::default());
                                    w2.set_update_notes(SharedString::default());
                                    w2.set_update_status(SharedString::from(format!(
                                        "Установлена актуальная версия ({current})"
                                    )));
                                }
                            }
                            Err(e) => {
                                w2.set_update_status(SharedString::from(format!("Ошибка проверки: {e}")));
                            }
                        }
                    }
                });
            });
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_install_update(move || {
            let Some(w) = weak.upgrade() else { return };
            w.set_update_busy(true);
            w.set_update_status(SharedString::from("Скачивание установщика..."));
            w.set_update_dl_progress(0.0);
            w.set_update_dl_status(SharedString::from("Скачивание обновления Kinolampa..."));
            let (rt_handle, client_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone())
            };
            let weak2 = weak.clone();
            rt_handle.spawn(async move {
                let res: Result<std::path::PathBuf, String> = async {
                    let rel = kinolampa_core::updater::fetch_latest_release(&client_c).await?;
                    let asset = kinolampa_core::updater::pick_windows_asset(&rel)
                        .ok_or_else(|| "Установщик .exe не найден в релизе".to_string())?
                        .clone();
                    let dest = std::env::temp_dir().join(&asset.name);
                    let ver_c = rel.version.clone();
                    let known_size = (asset.size > 0).then_some(asset.size);
                    let weak_p = weak2.clone();
                    let dl_client = api::http_client(300);
                    kinolampa_core::updater::download_asset_with_progress(
                        &dl_client,
                        &asset.download_url,
                        &dest,
                        move |dl, tot| {
                            let total = tot.or(known_size);
                            let dl_mb = dl as f64 / (1024.0 * 1024.0);
                            let (pct, msg) = if let Some(t) = total.filter(|&x| x > 0) {
                                let p = (dl as f32 / t as f32).clamp(0.0, 1.0);
                                let tot_mb = t as f64 / (1024.0 * 1024.0);
                                (
                                    p,
                                    format!(
                                        "Загрузка {ver_c}: {dl_mb:.1} / {tot_mb:.1} МБ ({}%)",
                                        (p * 100.0).round() as i32
                                    ),
                                )
                            } else {
                                (0.0, format!("Загрузка {ver_c}: {dl_mb:.1} МБ"))
                            };
                            let wp = weak_p.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(w) = wp.upgrade() {
                                    w.set_update_dl_progress(pct);
                                    w.set_update_dl_status(SharedString::from(msg.as_str()));
                                    w.set_update_status(SharedString::from(msg.as_str()));
                                }
                            });
                        },
                    )
                    .await?;
                    Ok(dest)
                }
                .await;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        w2.set_update_busy(false);
                        w2.set_update_dl_progress(-1.0);
                        w2.set_update_dl_status(SharedString::default());
                        match res {
                            Ok(path) => {
                                match std::process::Command::new(&path).spawn() {
                                    Ok(_) => {
                                        w2.set_update_status(SharedString::from(
                                            "Установщик запущен. Следуйте инструкциям мастера установки."
                                        ));
                                    }
                                    Err(e) => {
                                        w2.set_update_status(SharedString::from(format!(
                                            "Не удалось запустить установщик: {e}"
                                        )));
                                    }
                                }
                            }
                            Err(e) => {
                                w2.set_update_status(SharedString::from(format!("Ошибка загрузки: {e}")));
                                w2.set_status_banner(SharedString::from(format!("Ошибка загрузки обновления: {e}")));
                            }
                        }
                    }
                });
            });
        });
    }

    win.run().expect("Event loop error");
    torrserve::shutdown();
}

fn build_episode_data_list(
    episodes: &[models::EpisodeItem],
    lib: &LocalLibrary,
    tv_id: i64,
) -> Vec<EpisodeData> {
    let tv_key = format!("tv:{tv_id}");
    let watched_set = lib.watched_episodes.get(&tv_key);
    let current_ep = lib
        .progress
        .get(&tv_key)
        .filter(|p| p.season > 0 && p.episode > 0)
        .map(|p| (p.season, p.episode));

    episodes
        .iter()
        .map(|e| {
            let ep_key = format!("{}:{}", e.season, e.episode);
            let watched = watched_set.is_some_and(|v| v.iter().any(|x| x == &ep_key));
            let current = current_ep == Some((e.season, e.episode));
            EpisodeData {
                season: e.season,
                episode: e.episode,
                title: SharedString::from(e.title.as_str()),
                air_date: SharedString::from(e.air_date.as_str()),
                watched,
                current,
            }
        })
        .collect()
}

fn copy_text_to_clipboard(text: &str) -> bool {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        const CF_UNICODETEXT: u32 = 13;
        const GMEM_MOVEABLE: u32 = 0x0002;
        #[link(name = "user32")]
        extern "system" {
            fn OpenClipboard(hwnd: *mut c_void) -> i32;
            fn EmptyClipboard() -> i32;
            fn SetClipboardData(fmt: u32, hmem: *mut c_void) -> *mut c_void;
            fn CloseClipboard() -> i32;
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
            fn GlobalLock(hmem: *mut c_void) -> *mut u16;
            fn GlobalUnlock(hmem: *mut c_void) -> i32;
        }
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let byte_len = wide.len() * 2;
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return false;
            }
            EmptyClipboard();
            let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
            if hmem.is_null() {
                CloseClipboard();
                return false;
            }
            let ptr = GlobalLock(hmem);
            if ptr.is_null() {
                CloseClipboard();
                return false;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            GlobalUnlock(hmem);
            let res = SetClipboardData(CF_UNICODETEXT, hmem);
            CloseClipboard();
            !res.is_null()
        }
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        false
    }
}

fn mark_episode_watched(lib: &mut LocalLibrary, tv_id: i64, season: i32, episode: i32) -> bool {
    if tv_id <= 0 || season <= 0 || episode <= 0 {
        return false;
    }
    let tv_key = format!("tv:{tv_id}");
    let ep_key = format!("{season}:{episode}");
    let list = lib.watched_episodes.entry(tv_key).or_default();
    if !list.iter().any(|x| x == &ep_key) {
        list.push(ep_key);
        return true;
    }
    false
}

fn find_matching_track(tracks: &[(i64, String)], target: &str) -> Option<i64> {
    let tgt = target.trim().to_lowercase();
    if tgt.is_empty() {
        return None;
    }
    if let Some((id, _)) = tracks.iter().find(|(_, l)| l.trim().to_lowercase() == tgt) {
        return Some(*id);
    }
    if let Some((id, _)) = tracks.iter().find(|(_, l)| {
        let ll = l.trim().to_lowercase();
        ll.contains(&tgt) || tgt.contains(&ll)
    }) {
        return Some(*id);
    }
    None
}
