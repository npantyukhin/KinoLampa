mod android_platform;

use android_activity::AndroidApp;
use jni::objects::JValue;
use kinolampa_core::api;
use kinolampa_core::config::{
    load_cache, load_config, load_library, now_unix_secs, save_cache, save_config, save_library,
    AppConfig, CacheEntry, LocalCache, LocalLibrary,
};
use kinolampa_core::models::{MediaCard, TorrentItem};
use kinolampa_core::torrserve_api;
use reqwest::Client;
use slint::{Color, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

slint::include_modules!();

static TV_WINDOW: OnceLock<slint::Weak<TvMainWindow>> = OnceLock::new();
static TV_STATE: OnceLock<Arc<Mutex<TvState>>> = OnceLock::new();
static MAIN_ACTIVITY: Mutex<Option<jni::objects::GlobalRef>> = Mutex::new(None);

#[no_mangle]
pub extern "system" fn Java_com_kusanagitsurugi_kinolampa_MainActivity_nativeBindActivity(
    env: jni::JNIEnv,
    _cls: jni::objects::JClass,
    activity: jni::objects::JObject,
) {
    if let Ok(global) = env.new_global_ref(activity) {
        if let Ok(mut guard) = MAIN_ACTIVITY.lock() {
            *guard = Some(global);
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kusanagitsurugi_kinolampa_MainActivity_onNativePlayerResult(
    mut env: jni::JNIEnv,
    _cls: jni::objects::JClass,
    media_key: jni::objects::JString,
    position_sec: f64,
    duration_sec: f64,
) -> jni::sys::jboolean {
    let key = env
        .get_string(&media_key)
        .ok()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if key.is_empty() {
        return 0;
    }
    if let Some(st_arc) = TV_STATE.get().cloned() {
        if let Ok(mut st) = st_arc.lock() {
            apply_player_progress(&mut st, &key, position_sec, duration_sec);
        } else {
            return 0;
        }
        let weak_opt = TV_WINDOW.get().cloned();
        let st_ui = Arc::clone(&st_arc);
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(w) = weak_opt.and_then(|wk| wk.upgrade()) {
                load_home_async(&w, &st_ui);
            }
        });
        return 1;
    }
    0
}

fn apply_player_progress(st: &mut TvState, key: &str, position_sec: f64, duration_sec: f64) {
    if let Some(p) = st.lib.progress.get_mut(key) {
        if position_sec > 0.0 {
            p.position_sec = position_sec;
        }
        if duration_sec > 0.0 {
            p.duration_sec = duration_sec;
        }
    }
    let _ = save_library(&st.root, &st.lib);
}

/// Применяет результат внешнего плеера, сохранённый в SharedPreferences
/// (если процесс был выгружен по нехватке RAM), и очищает его.
fn apply_pending_player_result(state: &Arc<Mutex<TvState>>) {
    let r: Result<Option<(String, f64, f64)>, String> = (|| {
        let ctx = ndk_context::android_context();
        let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.map_err(|e| e.to_string())?;
        let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
        let activity = unsafe { jni::objects::JObject::from_raw(ctx.context().cast()) };
        let name = env.new_string("kinolampa_player").map_err(|e| e.to_string())?;
        let sp = env
            .call_method(
                &activity,
                "getSharedPreferences",
                "(Ljava/lang/String;I)Landroid/content/SharedPreferences;",
                &[JValue::Object(&name), JValue::Int(0)],
            )
            .and_then(|v| v.l())
            .map_err(|e| jni_err_with_exception(&mut env, e))?;
        let get = |env: &mut jni::JNIEnv, k: &str| -> Result<String, String> {
            let jk = env.new_string(k).map_err(|e| e.to_string())?;
            let jd = env.new_string("").map_err(|e| e.to_string())?;
            let o = env
                .call_method(
                    &sp,
                    "getString",
                    "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                    &[JValue::Object(&jk), JValue::Object(&jd)],
                )
                .and_then(|v| v.l())
                .map_err(|e| jni_err_with_exception(env, e))?;
            let js = jni::objects::JString::from(o);
            env.get_string(&js)
                .map(|s| s.to_string_lossy().into_owned())
                .map_err(|e| e.to_string())
        };
        let key = get(&mut env, "pending_key")?;
        if key.is_empty() {
            return Ok(None);
        }
        let pos = get(&mut env, "pending_pos")?.parse::<f64>().unwrap_or(0.0);
        let dur = get(&mut env, "pending_dur")?.parse::<f64>().unwrap_or(0.0);
        // очистка
        let ed = env
            .call_method(&sp, "edit", "()Landroid/content/SharedPreferences$Editor;", &[])
            .and_then(|v| v.l())
            .map_err(|e| jni_err_with_exception(&mut env, e))?;
        for k in ["pending_key", "pending_pos", "pending_dur"] {
            let jk = env.new_string(k).map_err(|e| e.to_string())?;
            env.call_method(
                &ed,
                "remove",
                "(Ljava/lang/String;)Landroid/content/SharedPreferences$Editor;",
                &[JValue::Object(&jk)],
            )
            .map_err(|e| jni_err_with_exception(&mut env, e))?;
        }
        env.call_method(&ed, "commit", "()Z", &[])
            .map_err(|e| jni_err_with_exception(&mut env, e))?;
        Ok(Some((key, pos, dur)))
    })();
    if let Ok(Some((key, pos, dur))) = r {
        if let Ok(mut st) = state.lock() {
            apply_player_progress(&mut st, &key, pos, dur);
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kusanagitsurugi_kinolampa_MainActivity_onNativeSettingsInput(
    mut env: jni::JNIEnv,
    _cls: jni::objects::JClass,
    tag: jni::objects::JString,
    value: jni::objects::JString,
) {
    let t = env
        .get_string(&tag)
        .ok()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let v = env
        .get_string(&value)
        .ok()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if let Some(weak) = TV_WINDOW.get().cloned() {
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(w) = weak.upgrade() {
                match t.as_str() {
                    "torrserve" => w.set_cfg_torrserve_url(SharedString::from(v.as_str())),
                    "kp" => w.set_cfg_kp_key(SharedString::from(v.as_str())),
                    "jacred" => w.set_cfg_jacred_urls(SharedString::from(v.as_str())),
                    "jacred_add" => {
                        let mut u = v.trim().trim_end_matches('/').to_string();
                        if !u.is_empty() {
                            if !u.starts_with("http://") && !u.starts_with("https://") {
                                u = format!("https://{u}");
                            }
                            let cur = w.get_cfg_jacred_urls().to_string();
                            let mut parts: Vec<String> = cur
                                .split(',')
                                .map(|s| s.trim().trim_end_matches('/').to_string())
                                .filter(|s| !s.is_empty())
                                .collect();
                            if !parts.iter().any(|x| x.eq_ignore_ascii_case(&u)) {
                                parts.push(u.clone());
                            }
                            w.set_cfg_jacred_urls(SharedString::from(parts.join(", ")));
                            w.invoke_save_settings();
                            w.set_status_banner(SharedString::from(format!("Добавлен JacRed: {u}")));
                        }
                    }
                    "torrent_filter" => {
                        w.set_torrent_text_filter(SharedString::from(v.as_str()));
                        let flt = w.get_torrent_filter();
                        w.invoke_filter_torrents(flt);
                    }
                    _ => {}
                }
            }
        });
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kusanagitsurugi_kinolampa_MainActivity_onNativeSearchText(
    mut env: jni::JNIEnv,
    _cls: jni::objects::JClass,
    query: jni::objects::JString,
) {
    let q = env
        .get_string(&query)
        .ok()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if let Some(weak) = TV_WINDOW.get().cloned() {
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(w) = weak.upgrade() {
                if w.get_active_tab() == "ai_search" {
                    w.set_ai_query(SharedString::from(q.as_str()));
                    if !q.trim().is_empty() {
                        w.invoke_ai_search_submitted(SharedString::from(q.as_str()));
                        w.set_tv_search_zone(1);
                        w.set_tv_grid_idx(0);
                    }
                } else {
                    w.set_search_query(SharedString::from(q.as_str()));
                    if !q.trim().is_empty() {
                        w.invoke_search_submitted(SharedString::from(q.as_str()));
                        w.set_tv_search_zone(1);
                        w.set_tv_grid_idx(0);
                    }
                }
            }
        });
    }
}

fn call_activity_search_method(method: &str, arg: Option<&str>) -> Result<(), String> {
    let ctx = ndk_context::android_context();
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.map_err(|e| e.to_string())?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    let activity_ref = MAIN_ACTIVITY
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| "MainActivity не инициализирована".to_string())?;
    let activity = activity_ref.as_obj();
    if let Some(s) = arg {
        let jstr = env.new_string(s).map_err(|e| jni_err_with_exception(&mut env, e))?;
        env.call_method(activity, method, "(Ljava/lang/String;)V", &[JValue::Object(&jstr)])
            .map_err(|e| jni_err_with_exception(&mut env, e))?;
    } else {
        env.call_method(activity, method, "()V", &[])
            .map_err(|e| jni_err_with_exception(&mut env, e))?;
    }
    Ok(())
}

struct TvState {
    root: PathBuf,
    cfg: AppConfig,
    lib: LocalLibrary,
    cache: LocalCache,
    client: Client,
    rt: tokio::runtime::Runtime,
    img_cache: HashMap<String, SharedPixelBuffer<Rgba8Pixel>>,
    current_torrents: Vec<TorrentItem>,
    current_detail_card: Option<MediaCard>,
    detail_stack: Vec<MediaCard>,
    grid_all: Vec<MediaCard>,
    grid_page: usize,
    grid_base_title: String,
    grid_kind: String,
    grid_col_id: i64,
    grid_api_page: u32,
    grid_api_exhausted: bool,
    grid_loading_more: bool,
    rec_all: Vec<MediaCard>,
    rec_page: usize,
    rec_card_key: String,
    cub_auth_gen: u64,
    cub_profile_id: Option<i64>,
    cub_favs_cache: Vec<MediaCard>,
    cub_wath_cache: Vec<MediaCard>,
    cub_hist_cache: Vec<MediaCard>,
    cub_bookmark_ids: HashMap<(String, i64), Vec<i64>>,
    cub_profiles_cache: Vec<api::cub::CubProfile>,
    notif_alerts: Vec<api::tmdb::TvEpisodeAlert>,
    notif_dev_news: Vec<kinolampa_core::updater::DevNewsItem>,
    selected_season: i32,
    selected_episode: i32,
    jacred_ranked_urls: Vec<String>,
    last_back_press: Option<std::time::Instant>,
}

fn same_image_file(a: &str, b: &str) -> bool {
    let fa = a.rsplit('/').next().unwrap_or("").split('?').next().unwrap_or("");
    let fb = b.rsplit('/').next().unwrap_or("").split('?').next().unwrap_or("");
    !fa.is_empty() && fa == fb
}

fn url_hash_hex(s: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn rating_color(r: f64) -> Color {
    if r >= 7.0 {
        Color::from_rgb_u8(34, 197, 94)
    } else if r >= 5.0 {
        Color::from_rgb_u8(234, 179, 8)
    } else {
        Color::from_rgb_u8(239, 68, 68)
    }
}

fn short_overview(text: &str) -> String {
    let t = text.trim();
    if t.chars().count() <= 165 {
        return t.to_string();
    }
    // Try to cut cleanly after 1st or 2nd sentence within 175 chars
    let mut best_end: Option<usize> = None;
    let mut sentences = 0;
    for (idx, ch) in t.char_indices() {
        let char_count = t[..idx].chars().count();
        if char_count > 175 {
            break;
        }
        if ch == '.' || ch == '!' || ch == '?' {
            sentences += 1;
            let end = idx + ch.len_utf8();
            if char_count >= 55 {
                best_end = Some(end);
                if sentences >= 2 {
                    break;
                }
            }
        }
    }
    if let Some(end) = best_end {
        return t[..end].trim().to_string();
    }
    // Otherwise cut at last space before ~160 chars
    let cut: String = t.chars().take(160).collect();
    if let Some(sp) = cut.rfind(' ') {
        format!("{}…", cut[..sp].trim_end_matches(|c: char| c == ',' || c == ';' || c == ':'))
    } else {
        format!("{cut}…")
    }
}

fn fmt_time(sec: f64) -> String {
    let total = sec.max(0.0) as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

fn to_tv_card_with_lib(c: &MediaCard, poster: Image, backdrop: Image, lib: &LocalLibrary) -> TvCardData {
    let key = format!("{}:{}", c.media_type, c.id);
    let progress_label = if let Some(p) = lib.progress.get(&key) {
        if c.media_type == "tv" && p.season > 0 && p.episode > 0 {
            if p.position_sec > 5.0 {
                format!("S{:02}E{:02} • {}", p.season, p.episode, fmt_time(p.position_sec))
            } else {
                format!("S{:02}E{:02}", p.season, p.episode)
            }
        } else if p.position_sec > 5.0 && p.duration_sec > 0.0 {
            format!("{} / {}", fmt_time(p.position_sec), fmt_time(p.duration_sec))
        } else if p.position_sec > 5.0 {
            fmt_time(p.position_sec)
        } else {
            "Просмотрено".to_string()
        }
    } else {
        String::new()
    };
    let has_progress = !progress_label.is_empty();
    TvCardData {
        id: c.id as i32,
        media_type: SharedString::from(c.media_type.as_str()),
        source: SharedString::from(c.source.as_str()),
        title: SharedString::from(c.title.as_str()),
        original_title: SharedString::from(c.original_title.as_str()),
        year: SharedString::from(c.year.as_str()),
        rating: SharedString::from(if c.rating_tmdb > 0.0 { format!("{:.1}", c.rating_tmdb) } else { String::new() }),
        kp_rating: SharedString::from(c.rating_kp.map(|r| format!("{r:.1}")).unwrap_or_default()),
        rating_color: rating_color(c.rating_tmdb),
        overview: SharedString::from(c.overview.as_str()),
        poster,
        backdrop,
        poster_url: SharedString::from(c.poster_url.as_str()),
        backdrop_url: SharedString::from(c.backdrop_url.as_str()),
        progress_label: SharedString::from(progress_label.as_str()),
        has_progress,
    }
}

fn to_tv_card(c: &MediaCard, poster: Image, backdrop: Image) -> TvCardData {
    TvCardData {
        id: c.id as i32,
        media_type: SharedString::from(c.media_type.as_str()),
        source: SharedString::from(c.source.as_str()),
        title: SharedString::from(c.title.as_str()),
        original_title: SharedString::from(c.original_title.as_str()),
        year: SharedString::from(c.year.as_str()),
        rating: SharedString::from(if c.rating_tmdb > 0.0 { format!("{:.1}", c.rating_tmdb) } else { String::new() }),
        kp_rating: SharedString::from(c.rating_kp.map(|r| format!("{r:.1}")).unwrap_or_default()),
        rating_color: rating_color(c.rating_tmdb),
        overview: SharedString::from(c.overview.as_str()),
        poster,
        backdrop,
        poster_url: SharedString::from(c.poster_url.as_str()),
        backdrop_url: SharedString::from(c.backdrop_url.as_str()),
        progress_label: SharedString::default(),
        has_progress: false,
    }
}

fn record_watch_history(
    st_arc: &Arc<Mutex<TvState>>,
    card: &MediaCard,
    season: i32,
    episode: i32,
    magnet: &str,
    torrent_title: &str,
) -> (String, i64) {
    let key = format!("{}:{}", card.media_type, card.id);
    let Ok(mut st) = st_arc.lock() else { return (key, 0) };
    st.lib.history.retain(|h| !(h.id == card.id && h.media_type == card.media_type));
    st.lib.history.insert(0, card.clone());
    if st.lib.history.len() > 20 {
        st.lib.history.truncate(20);
    }
    let (prev_pos, prev_dur) = st
        .lib
        .progress
        .get(&key)
        .filter(|p| card.media_type != "tv" || (p.season == season && p.episode == episode))
        .map(|p| (p.position_sec, p.duration_sec))
        .unwrap_or((0.0, 0.0));
    st.lib.progress.insert(
        key.clone(),
        kinolampa_core::config::WatchProgress {
            position_sec: prev_pos,
            duration_sec: prev_dur,
            magnet: magnet.to_string(),
            torrent_title: torrent_title.to_string(),
            season,
            episode,
        },
    );
    if card.media_type == "tv" && season > 0 && episode > 0 {
        let ek = format!("{season}:{episode}");
        let list = st.lib.watched_episodes.entry(key.clone()).or_default();
        if !list.iter().any(|x| x == &ek) {
            list.push(ek);
        }
    }
    let _ = save_library(&st.root, &st.lib);
    // Sync watch history to CUB if signed in
    if !st.cfg.cub_token.trim().is_empty() {
        let rt_h = st.rt.handle().clone();
        let cl = st.client.clone();
        let tok = st.cfg.cub_token.clone();
        let pid = st.cub_profile_id;
        let card_c = card.clone();
        rt_h.spawn(async move {
            let _ = api::cub::cub_add_bookmark(&cl, &tok, pid, "history", &card_c).await;
        });
    }
    // Free image cache right before external player starts so TV RAM stays low
    st.img_cache.clear();
    let resume_ms = if prev_pos > 5.0 && (prev_dur <= 0.0 || prev_pos < prev_dur * 0.95) {
        (prev_pos * 1000.0) as i64
    } else {
        0
    };
    (key, resume_ms)
}

fn from_tv_card(d: &TvCardData) -> MediaCard {
    MediaCard {
        id: d.id as i64,
        media_type: d.media_type.to_string(),
        source: d.source.to_string(),
        title: d.title.to_string(),
        original_title: d.original_title.to_string(),
        year: d.year.to_string(),
        rating_tmdb: d.rating.to_string().parse().unwrap_or(0.0),
        rating_kp: d.kp_rating.to_string().parse().ok(),
        overview: d.overview.to_string(),
        poster_url: d.poster_url.to_string(),
        backdrop_url: d.backdrop_url.to_string(),
    }
}

fn thumb_url(u: &str, low_mem: bool) -> String {
    let mut s = if u.contains("image.tmdb.org") {
        u.replace("https://image.tmdb.org/", "https://nl.imagetmdb.com/")
    } else {
        u.to_string()
    };
    let target = if low_mem { "/t/p/w300/" } else { "/t/p/w500/" };
    s = s.replace("/t/p/w1280/", target)
        .replace("/t/p/w780/", target)
        .replace("/t/p/w500/", target)
        .replace("/t/p/original/", target);
    s
}

fn hero_url(u: &str, low_mem: bool) -> String {
    let mut s = if u.contains("image.tmdb.org") {
        u.replace("https://image.tmdb.org/", "https://nl.imagetmdb.com/")
    } else {
        u.to_string()
    };
    if low_mem {
        s = s.replace("/t/p/w1280/", "/t/p/w780/")
            .replace("/t/p/original/", "/t/p/w780/");
    } else {
        s = s.replace("/t/p/original/", "/t/p/w1280/");
    }
    s
}

async fn fetch_images_batch_sized(
    client: &Client,
    urls: Vec<String>,
    state: &Arc<Mutex<TvState>>,
    is_hero: bool,
) -> HashMap<String, SharedPixelBuffer<Rgba8Pixel>> {
    let mut out = HashMap::new();
    let mut to_fetch = Vec::new();
    let (low_mem, img_dir) = {
        let st = state.lock().unwrap();
        let lm = st.cfg.low_memory_mode;
        let dir = st.root.join("cache").join("images");
        for u in urls {
            if u.is_empty() {
                continue;
            }
            let cache_key = match (is_hero, lm) {
                (true, true) => format!("hl:{u}"),
                (true, false) => format!("hh:{u}"),
                (false, true) => format!("tl:{u}"),
                (false, false) => format!("th:{u}"),
            };
            if let Some(buf) = st.img_cache.get(&cache_key) {
                out.insert(u, buf.clone());
            } else if !to_fetch.contains(&u) {
                to_fetch.push(u);
            }
        }
        (lm, dir)
    };
    let max_dim: u32 = match (is_hero, low_mem) {
        (true, true) => 780,
        (true, false) => 1280,
        (false, true) => 360,
        (false, false) => 560,
    };
    let _ = std::fs::create_dir_all(&img_dir);

    let sem = Arc::new(tokio::sync::Semaphore::new(6));
    let mut handles = Vec::new();
    for u in to_fetch {
        let c = client.clone();
        let s = Arc::clone(&sem);
        let dir_c = img_dir.clone();
        handles.push(tokio::spawn(async move {
            let _permit = s.acquire().await.ok()?;
            let req_url = if is_hero { hero_url(&u, low_mem) } else { thumb_url(&u, low_mem) };
            let disk_path = dir_c.join(format!("{}.img", url_hash_hex(&req_url)));
            let bytes = if let Ok(cached_bytes) = std::fs::read(&disk_path) {
                if !cached_bytes.is_empty() {
                    cached_bytes
                } else {
                    return None;
                }
            } else {
                let resp = match c.get(&req_url).send().await {
                    Ok(r) => r,
                    Err(e) => {
                        log::warn!("Img fetch err {req_url}: {e}");
                        return None;
                    }
                };
                let status = resp.status();
                let b = match resp.bytes().await {
                    Ok(b) => b,
                    Err(e) => {
                        log::warn!("Img bytes err {req_url} status={status}: {e}");
                        return None;
                    }
                };
                if status.is_success() && !b.is_empty() {
                    let _ = std::fs::write(&disk_path, &b);
                }
                b.to_vec()
            };
            match image::load_from_memory(&bytes) {
                Ok(img) => {
                    let resized = if img.width() > max_dim || img.height() > max_dim {
                        img.thumbnail(max_dim, max_dim)
                    } else {
                        img
                    };
                    let rgba = resized.to_rgba8();
                    let (w, h) = rgba.dimensions();
                    let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(rgba.as_raw(), w, h);
                    Some((u, buf))
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&disk_path);
                    log::warn!("Img decode err {req_url} len={}: {e}", bytes.len());
                    None
                }
            }
        }));
    }

    for h in handles {
        if let Ok(Some((u, buf))) = h.await {
            if let Ok(mut st) = state.lock() {
                if st.img_cache.len() > 60 {
                    st.img_cache.clear();
                }
                let cache_key = match (is_hero, low_mem) {
                    (true, true) => format!("hl:{u}"),
                    (true, false) => format!("hh:{u}"),
                    (false, true) => format!("tl:{u}"),
                    (false, false) => format!("th:{u}"),
                };
                st.img_cache.insert(cache_key, buf.clone());
            }
            out.insert(u, buf);
        }
    }
    out
}

fn call_main_activity_str(method: &str, arg: &str) -> Result<(), String> {
    let ctx = ndk_context::android_context();
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.map_err(|e| e.to_string())?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    let activity_ref = MAIN_ACTIVITY
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| "MainActivity не привязана".to_string())?;
    let jarg = env.new_string(arg).map_err(|e| e.to_string())?;
    env.call_method(
        activity_ref.as_obj(),
        method,
        "(Ljava/lang/String;)V",
        &[JValue::Object(&jarg)],
    )
    .map_err(|e| jni_err_with_exception(&mut env, e))?;
    Ok(())
}

fn call_main_activity_ret_string(method: &str) -> String {
    let ctx = ndk_context::android_context();
    let Ok(vm) = (unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }) else {
        return String::new();
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return String::new();
    };
    let Some(activity_ref) = MAIN_ACTIVITY.lock().ok().and_then(|g| g.clone()) else {
        return String::new();
    };
    let Ok(val) = env.call_method(activity_ref.as_obj(), method, "()Ljava/lang/String;", &[]) else {
        return String::new();
    };
    let Ok(jobj) = val.l() else {
        return String::new();
    };
    let jstr = jni::objects::JString::from(jobj);
    env.get_string(&jstr)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn jni_err_with_exception(env: &mut jni::JNIEnv, err: jni::errors::Error) -> String {
    if let Ok(true) = env.exception_check() {
        if let Ok(ex) = env.exception_occurred() {
            let _ = env.exception_clear();
            if let Ok(val) = env.call_method(&ex, "toString", "()Ljava/lang/String;", &[]) {
                if let Ok(jobj) = val.l() {
                    let jstr = jni::objects::JString::from(jobj);
                    let msg = env
                        .get_string(&jstr)
                        .ok()
                        .map(|s| s.to_string_lossy().into_owned());
                    if let Some(m) = msg {
                        return m;
                    }
                }
            }
        }
        let _ = env.exception_clear();
    }
    err.to_string()
}

fn open_native_settings_input_android(tag: &str, title: &str, initial: &str) -> Result<(), String> {
    let ctx = ndk_context::android_context();
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.map_err(|e| e.to_string())?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    let activity_ref = MAIN_ACTIVITY
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| "MainActivity не инициализирована".to_string())?;
    let jtag = env.new_string(tag).map_err(|e| jni_err_with_exception(&mut env, e))?;
    let jtitle = env.new_string(title).map_err(|e| jni_err_with_exception(&mut env, e))?;
    let jinit = env.new_string(initial).map_err(|e| jni_err_with_exception(&mut env, e))?;
    env.call_method(
        activity_ref.as_obj(),
        "openNativeInputDialog",
        "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
        &[JValue::Object(&jtag), JValue::Object(&jtitle), JValue::Object(&jinit)],
    )
    .map_err(|e| jni_err_with_exception(&mut env, e))?;
    Ok(())
}

fn open_external_player_android(
    url: &str,
    title: &str,
    player_pkg: &str,
    media_key: &str,
    position_ms: i64,
) -> Result<(), String> {
    let ctx = ndk_context::android_context();
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.map_err(|e| e.to_string())?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    let activity_ref = MAIN_ACTIVITY
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| "MainActivity не инициализирована".to_string())?;
    let jurl = env.new_string(url).map_err(|e| jni_err_with_exception(&mut env, e))?;
    let jtitle = env.new_string(title).map_err(|e| jni_err_with_exception(&mut env, e))?;
    let jpkg = env.new_string(player_pkg).map_err(|e| jni_err_with_exception(&mut env, e))?;
    let jkey = env.new_string(media_key).map_err(|e| jni_err_with_exception(&mut env, e))?;
    env.call_method(
        activity_ref.as_obj(),
        "launchExternalPlayer",
        "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;J)V",
        &[
            JValue::Object(&jurl),
            JValue::Object(&jtitle),
            JValue::Object(&jpkg),
            JValue::Object(&jkey),
            JValue::Long(position_ms),
        ],
    )
    .map_err(|e| jni_err_with_exception(&mut env, e))?;
    Ok(())
}

fn grid_page_size(win: &TvMainWindow) -> usize {
    if win.global::<AdaptiveMetrics>().get_is_compact() {
        20
    } else if win.get_cfg_low_memory() {
        4
    } else {
        10
    }
}

fn show_grid_page(win: &TvMainWindow, state: &Arc<Mutex<TvState>>, page: usize) {
    let weak = win.as_weak();
    let st_arc = Arc::clone(state);
    let is_compact = win.global::<AdaptiveMetrics>().get_is_compact();
    let append_mode = is_compact || !win.get_cfg_low_memory();
    let page_sz = grid_page_size(win);
    let (rt_handle, client, lib_snap, slice, has_prev, has_next, title_str, reset_scroll) = {
        let mut st = st_arc.lock().unwrap();
        let total = st.grid_all.len();
        let max_page = if total == 0 { 0 } else { (total - 1) / page_sz };
        let p = page.min(max_page);
        st.grid_page = p;
        let start = if append_mode { 0 } else { p * page_sz };
        let end = ((p + 1) * page_sz).min(total);
        let slice = if start < total {
            st.grid_all[start..end].to_vec()
        } else {
            Vec::new()
        };
        let t = if !append_mode && p > 0 {
            format!("{}  •  Стр. {}", st.grid_base_title, p + 1)
        } else {
            st.grid_base_title.clone()
        };
        let has_next = end < total || (!st.grid_api_exhausted && !st.grid_kind.is_empty());
        (
            st.rt.handle().clone(),
            st.client.clone(),
            st.lib.clone(),
            slice,
            !append_mode && p > 0,
            has_next,
            t,
            !append_mode || p == 0,
        )
    };
    win.set_grid_title(SharedString::from(title_str.as_str()));
    win.set_grid_has_prev(has_prev);
    win.set_grid_has_next(has_next);
    if reset_scroll {
        win.set_tv_grid_idx(0);
        win.set_mob_grid_scroll_y(0.0);
    }
    let pre: Vec<TvCardData> = slice
        .iter()
        .map(|c| to_tv_card_with_lib(c, Image::default(), Image::default(), &lib_snap))
        .collect();
    win.set_grid_items(ModelRc::new(VecModel::from(pre)));

    if slice.is_empty() {
        return;
    }

    rt_handle.spawn(async move {
        let urls: Vec<String> = slice.iter().map(|c| c.poster_url.clone()).collect();
        let imgs = fetch_images_batch_sized(&client, urls, &st_arc, false).await;
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(w) = weak.upgrade() {
                let cards: Vec<TvCardData> = slice
                    .iter()
                    .map(|c| {
                        let p = imgs
                            .get(&c.poster_url)
                            .map(|b| Image::from_rgba8(b.clone()))
                            .unwrap_or_default();
                        to_tv_card_with_lib(c, p, Image::default(), &lib_snap)
                    })
                    .collect();
                w.set_grid_items(ModelRc::new(VecModel::from(cards)));
            }
        });
    });
}

fn show_rec_page(win: &TvMainWindow, state: &Arc<Mutex<TvState>>, page: usize) {
    let weak = win.as_weak();
    let st_arc = Arc::clone(state);
    let (rt_handle, client, lib_snap, slice, has_prev, has_next) = {
        let mut st = st_arc.lock().unwrap();
        let total = st.rec_all.len();
        let max_page = if total == 0 { 0 } else { (total - 1) / 4 };
        let p = page.min(max_page);
        st.rec_page = p;
        let start = p * 4;
        let end = (start + 4).min(total);
        let slice = if start < total {
            st.rec_all[start..end].to_vec()
        } else {
            Vec::new()
        };
        (
            st.rt.handle().clone(),
            st.client.clone(),
            st.lib.clone(),
            slice,
            p > 0,
            end < total,
        )
    };
    win.set_detail_rec_has_prev(has_prev);
    win.set_detail_rec_has_next(has_next);
    win.set_tv_rec_idx(0);
    let pre: Vec<TvCardData> = slice
        .iter()
        .map(|c| to_tv_card_with_lib(c, Image::default(), Image::default(), &lib_snap))
        .collect();
    win.set_detail_rec_items(ModelRc::new(VecModel::from(pre)));

    if slice.is_empty() {
        return;
    }

    rt_handle.spawn(async move {
        let urls: Vec<String> = slice.iter().map(|c| c.poster_url.clone()).collect();
        let imgs = fetch_images_batch_sized(&client, urls, &st_arc, false).await;
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(w) = weak.upgrade() {
                let cards: Vec<TvCardData> = slice
                    .iter()
                    .map(|c| {
                        let p = imgs
                            .get(&c.poster_url)
                            .map(|b| Image::from_rgba8(b.clone()))
                            .unwrap_or_default();
                        to_tv_card_with_lib(c, p, Image::default(), &lib_snap)
                    })
                    .collect();
                w.set_detail_rec_items(ModelRc::new(VecModel::from(cards)));
            }
        });
    });
}

fn load_home_async(win: &TvMainWindow, state: &Arc<Mutex<TvState>>) {
    let weak = win.as_weak();
    let st_arc = Arc::clone(&state);
    let (rt_handle, client, lib_snap) = {
        let st = st_arc.lock().unwrap();
        (st.rt.handle().clone(), st.client.clone(), st.lib.clone())
    };
    let limit = grid_page_size(win);
    let bookmarks: Vec<MediaCard> = {
        let st = st_arc.lock().unwrap();
        merged_watch_later(&st).into_iter().take(limit).collect()
    };
    let cont: Vec<MediaCard> = lib_snap.history.iter().take(limit).cloned().collect();
    let pre_bm: Vec<TvCardData> = bookmarks
        .iter()
        .map(|c| to_tv_card_with_lib(c, Image::default(), Image::default(), &lib_snap))
        .collect();
    win.set_home_bookmarks(ModelRc::new(VecModel::from(pre_bm)));
    let pre_cards: Vec<TvCardData> = cont
        .iter()
        .map(|c| to_tv_card_with_lib(c, Image::default(), Image::default(), &lib_snap))
        .collect();
    win.set_continue_items(ModelRc::new(VecModel::from(pre_cards)));
    win.set_is_loading(false);
    win.set_status_banner(SharedString::default());

    if cont.is_empty() && bookmarks.is_empty() {
        return;
    }

    rt_handle.spawn(async move {
        let urls: Vec<String> = cont.iter().chain(bookmarks.iter()).map(|c| c.poster_url.clone()).collect();
        let imgs = fetch_images_batch_sized(&client, urls, &st_arc, false).await;
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(w) = weak.upgrade() {
                let cards: Vec<TvCardData> = cont
                    .iter()
                    .map(|c| {
                        let p = imgs
                            .get(&c.poster_url)
                            .map(|b| Image::from_rgba8(b.clone()))
                            .unwrap_or_default();
                        to_tv_card_with_lib(c, p, Image::default(), &lib_snap)
                    })
                    .collect();
                w.set_continue_items(ModelRc::new(VecModel::from(cards)));
                let bm_cards: Vec<TvCardData> = bookmarks
                    .iter()
                    .map(|c| {
                        let p = imgs
                            .get(&c.poster_url)
                            .map(|b| Image::from_rgba8(b.clone()))
                            .unwrap_or_default();
                        to_tv_card_with_lib(c, p, Image::default(), &lib_snap)
                    })
                    .collect();
                w.set_home_bookmarks(ModelRc::new(VecModel::from(bm_cards)));
            }
        });
    });
}

fn merge_cards(primary: &[MediaCard], secondary: &[MediaCard]) -> Vec<MediaCard> {
    let mut out = primary.to_vec();
    for c in secondary {
        if !out.iter().any(|x| x.id == c.id && x.media_type == c.media_type) {
            out.push(c.clone());
        }
    }
    out
}

fn merged_favorites(st: &TvState) -> Vec<MediaCard> {
    if st.cfg.cub_token.trim().is_empty() {
        st.lib.favorites.clone()
    } else {
        merge_cards(&st.cub_favs_cache, &st.lib.favorites)
    }
}

fn merged_watch_later(st: &TvState) -> Vec<MediaCard> {
    if st.cfg.cub_token.trim().is_empty() {
        st.lib.watch_later.clone()
    } else {
        merge_cards(&st.cub_wath_cache, &st.lib.watch_later)
    }
}

fn merged_history(st: &TvState) -> Vec<MediaCard> {
    if st.cfg.cub_token.trim().is_empty() {
        st.lib.history.clone()
    } else {
        merge_cards(&st.lib.history, &st.cub_hist_cache)
    }
}

fn cub_sync_async(win: &TvMainWindow, state: &Arc<Mutex<TvState>>) {
    let weak = win.as_weak();
    let st_arc = Arc::clone(state);
    let (rt_handle, client, token, pid) = {
        let st = st_arc.lock().unwrap();
        (
            st.rt.handle().clone(),
            st.client.clone(),
            st.cfg.cub_token.clone(),
            st.cub_profile_id,
        )
    };
    if token.trim().is_empty() {
        return;
    }
    rt_handle.spawn(async move {
        let (profiles_res, active_pid_res) = tokio::join!(
            api::cub::fetch_profiles(&client, &token),
            api::cub::fetch_active_profile_id(&client, &token)
        );
        let eff_pid = pid.or_else(|| active_pid_res.ok().filter(|&id| id > 0));
        let bm_res = api::cub::cub_fetch_bookmarks(&client, &token, eff_pid).await;
        let profiles = profiles_res.unwrap_or_default();
        if let Ok(bm) = bm_res {
            let active_tab_refresh = {
                let mut st = st_arc.lock().unwrap();
                if let Some(epid) = eff_pid {
                    st.cub_profile_id = Some(epid);
                    if st.cfg.cub_profile_id == 0 {
                        st.cfg.cub_profile_id = epid;
                    }
                }
                st.cub_profiles_cache = profiles.clone();
                st.cub_favs_cache = bm.favs.clone();
                st.cub_wath_cache = bm.wath.clone();
                st.cub_hist_cache = bm.hist.clone();
                st.cub_bookmark_ids = bm.id_map;

                let _ = save_config(&st.root, &st.cfg);
                (
                    st.cub_profile_id,
                    merged_favorites(&st),
                    merged_watch_later(&st),
                )
            };
            let (cur_pid, favs_snap, wath_snap) = active_tab_refresh;
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = weak.upgrade() {
                    let ui_profs: Vec<TvCubProfileData> = profiles
                        .iter()
                        .map(|p| TvCubProfileData {
                            id: p.id as i32,
                            name: SharedString::from(p.name.as_str()),
                            active: cur_pid.map(|id| id == p.id).unwrap_or(p.main),
                        })
                        .collect();
                    let active_name = profiles
                        .iter()
                        .find(|p| cur_pid.map(|id| id == p.id).unwrap_or(p.main))
                        .map(|p| p.name.clone())
                        .unwrap_or_default();
                    w.set_cub_profiles(ModelRc::new(VecModel::from(ui_profs)));
                    w.set_cub_profile_name(SharedString::from(active_name.as_str()));
                    check_notifs_async(&w, &st_arc, false);
                    let tab = w.get_active_tab().to_string();
                    if tab == "home" {
                        load_home_async(&w, &st_arc);
                    } else if tab == "favorites" {
                        {
                            let mut st = st_arc.lock().unwrap();
                            st.grid_all = favs_snap;
                        }
                        show_grid_page(&w, &st_arc, 0);
                    } else if tab == "watch_later" {
                        {
                            let mut st = st_arc.lock().unwrap();
                            st.grid_all = wath_snap;
                        }
                        show_grid_page(&w, &st_arc, 0);
                    }
                }
            });
        }
    });
}

fn parse_ymd_days(ymd: &str) -> Option<i64> {
    let mut it = ymd.split('-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let d: i64 = it.next()?.parse().ok()?;
    let y_adj = y - if m <= 2 { 1 } else { 0 };
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = y_adj - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146097 + doe - 719468)
}

fn check_notifs_async(win: &TvMainWindow, state: &Arc<Mutex<TvState>>, open_modal: bool) {
    let weak = win.as_weak();
    let st_arc = Arc::clone(state);
    if open_modal {
        win.set_notif_loading(true);
        win.set_show_notifs(true);
        win.set_tv_notif_idx(0);
    }
    let (rt_handle, client, cfg, series_ids, seen_keys, watched_map) = {
        let st = st_arc.lock().unwrap();
        let mut ids: Vec<i64> = Vec::new();
        for c in merged_favorites(&st)
            .into_iter()
            .chain(merged_watch_later(&st))
            .chain(merged_history(&st).into_iter().take(10))
        {
            if c.media_type == "tv" && c.id > 0 && !ids.contains(&c.id) {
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
        )
    };
    rt_handle.spawn(async move {
        let sem = Arc::new(tokio::sync::Semaphore::new(4));
        let mut handles = Vec::new();
        for sid in series_ids {
            let c = client.clone();
            let cfg_c = cfg.clone();
            let s = Arc::clone(&sem);
            handles.push(tokio::spawn(async move {
                let _p = s.acquire().await.ok()?;
                api::tmdb::fetch_tv_latest_episode(&c, &cfg_c, sid).await.ok().flatten()
            }));
        }
        let today_days = kinolampa_core::config::now_unix_secs() / 86400;
        let mut alerts = Vec::new();
        for h in handles {
            if let Ok(Some(a)) = h.await {
                let Some(air_days) = parse_ymd_days(&a.air_date) else { continue };
                let age = today_days - air_days;
                if !(0..=30).contains(&age) {
                    continue;
                }
                let key = format!("tv:{}", a.id);
                let ep_code = format!("{}:{}", a.season, a.episode);
                let already_watched = watched_map
                    .get(&key)
                    .is_some_and(|v| v.iter().any(|x| x == &ep_code));
                if already_watched {
                    continue;
                }
                alerts.push(a);
            }
        }
        alerts.sort_by(|a, b| b.air_date.cmp(&a.air_date));
        let dev_news = kinolampa_core::updater::fetch_dev_news(&client).await;
        let (seen_news, seen_keys) = {
            let st = st_arc.lock().unwrap();
            (st.cfg.seen_news_ids.clone(), st.lib.seen_episode_keys.clone())
        };
        let mut unread = 0i32;
        let mut ui_items: Vec<TvNotifItem> = dev_news
            .iter()
            .filter(|dn| !seen_news.iter().any(|k| k == &dn.id))
            .map(|dn| {
                unread += 1;
                TvNotifItem {
                    id: 0,
                    kind: SharedString::from("dev"),
                    title: SharedString::from(dn.title.as_str()),
                    episode_label: SharedString::default(),
                    body: SharedString::from(dn.body.as_str()),
                    air_date: SharedString::from(dn.date.as_str()),
                    ended: false,
                    seen: false,
                }
            })
            .collect();

        for a in &alerts {
            let ek = format!("{}:S{:02}E{:02}", a.id, a.season, a.episode);
            if seen_keys.iter().any(|k| k == &ek) {
                continue;
            }
            unread += 1;
            let ep_lbl = if a.ep_name.is_empty() {
                format!("S{:02}E{:02}", a.season, a.episode)
            } else {
                format!("S{:02}E{:02} — {}", a.season, a.episode, a.ep_name)
            };
            ui_items.push(TvNotifItem {
                id: a.id as i32,
                kind: SharedString::from("ep"),
                title: SharedString::from(a.title.as_str()),
                episode_label: SharedString::from(ep_lbl),
                body: SharedString::default(),
                air_date: SharedString::from(a.air_date.as_str()),
                ended: a.ended,
                seen: false,
            });
        }
        {
            let mut st = st_arc.lock().unwrap();
            st.notif_alerts = alerts;
            st.notif_dev_news = dev_news;
        }
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(w) = weak.upgrade() {
                w.set_notif_loading(false);
                w.set_notif_items(ModelRc::new(VecModel::from(ui_items)));
                w.set_notif_unread(unread);
            }
        });
    });
}

#[no_mangle]
pub fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info),
    );
    let data_dir = app
        .internal_data_path()
        .unwrap_or_else(|| PathBuf::from("/data/local/tmp"));
    kinolampa_core::logger::init(&data_dir);
    kinolampa_core::logger::install_panic_hook(&data_dir);
    let _ = slint::platform::set_platform(Box::new(android_platform::AndroidSoftwarePlatform::new(app)));

    let cfg = load_config(&data_dir);
    kinolampa_core::logger::set_level(if cfg.log_level.eq_ignore_ascii_case("debug") {
        kinolampa_core::logger::LogLevel::Debug
    } else {
        kinolampa_core::logger::LogLevel::Info
    });
    let lib = load_library(&data_dir);
    let cache = load_cache(&data_dir);
    let client = api::http_client(cfg.timeout_sec.max(20));

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(4)
        .build()
        .expect("Tokio runtime failed");

    let state = Arc::new(Mutex::new(TvState {
        root: data_dir,
        cfg: cfg.clone(),
        lib,
        cache,
        client: client.clone(),
        rt,
        img_cache: HashMap::new(),
        current_torrents: Vec::new(),
        current_detail_card: None,
        detail_stack: Vec::new(),
        grid_all: Vec::new(),
        grid_page: 0,
        grid_base_title: String::new(),
        grid_kind: String::new(),
        grid_col_id: 0,
        grid_api_page: 1,
        grid_api_exhausted: false,
        grid_loading_more: false,
        rec_all: Vec::new(),
        rec_page: 0,
        rec_card_key: String::new(),
        cub_auth_gen: 0,
        cub_profile_id: if cfg.cub_profile_id > 0 { Some(cfg.cub_profile_id) } else { None },
        cub_favs_cache: Vec::new(),
        cub_wath_cache: Vec::new(),
        cub_hist_cache: Vec::new(),
        cub_bookmark_ids: HashMap::new(),
        cub_profiles_cache: Vec::new(),
        notif_alerts: Vec::new(),
        notif_dev_news: Vec::new(),
        selected_season: 1,
        selected_episode: 1,
        jacred_ranked_urls: cfg.jacred_urls.clone(),
        last_back_press: None,
    }));

    apply_pending_player_result(&state);
    let win = TvMainWindow::new().expect("Failed to create TvMainWindow");
    let _ = TV_WINDOW.set(win.as_weak());
    let _ = TV_STATE.set(Arc::clone(&state));
    win.set_app_version(SharedString::from(env!("CARGO_PKG_VERSION")));
    win.set_cfg_torrserve_url(SharedString::from(cfg.torrserve_url.as_str()));
    win.set_cfg_kp_key(SharedString::from(cfg.kinopoisk_api_key.as_str()));
    win.set_cfg_tmdb_key(SharedString::from(cfg.tmdb_api_key.as_str()));
    win.set_cfg_jacred_urls(SharedString::from(cfg.jacred_urls.join(", ")));
    sync_android_jacred_items(&win, &cfg);
    win.set_cfg_player_pkg(SharedString::from(cfg.android_player_pkg.as_str()));
    win.set_cfg_log_level(SharedString::from(cfg.log_level.as_str()));
    win.set_cfg_auto_report(cfg.auto_report_crashes);
    win.set_cfg_low_memory(cfg.low_memory_mode);
    if cfg.auto_report_crashes {
        let st_c = Arc::clone(&state);
        let (rt_c, cli_c, root_c) = {
            let st = st_c.lock().unwrap();
            (st.rt.handle().clone(), st.client.clone(), st.root.clone())
        };
        rt_c.spawn(async move {
            let _ = kinolampa_core::logger::send_pending_crash(
                &cli_c,
                "https://kinolampa-bot.npantyukhin.workers.dev",
                &root_c,
            )
            .await;
        });
    }
    if !cfg.cub_token.trim().is_empty() {
        let label = if cfg.cub_email.trim().is_empty() { "CUB" } else { cfg.cub_email.as_str() };
        win.set_cub_email(SharedString::from(label));
    }

    // Check TorrServe MatriX periodically so status dot updates live
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        let rt_handle = st_arc.lock().unwrap().rt.handle().clone();
        rt_handle.spawn(async move {
            loop {
                let (client_c, cfg_c) = {
                    let st = st_arc.lock().unwrap();
                    (st.client.clone(), st.cfg.clone())
                };
                let alive = torrserve_api::is_alive(&client_c, &cfg_c).await;
                let w_c = weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = w_c.upgrade() {
                        w.set_torrserve_alive(alive);
                    }
                });
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        });
    }

    load_home_async(&win, &state);
    if !cfg.cub_token.trim().is_empty() {
        cub_sync_async(&win, &state);
    }
    check_notifs_async(&win, &state, false);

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
                let (seen_news, alerts, seen_keys) = {
                    let mut st = st_news.lock().unwrap();
                    let seen_news = st.cfg.seen_news_ids.clone();
                    let alerts = st.notif_alerts.clone();
                    let seen_keys = st.lib.seen_episode_keys.clone();
                    st.notif_dev_news = dev_news.clone();
                    (seen_news, alerts, seen_keys)
                };
                let first_new = dev_news
                    .iter()
                    .find(|dn| !seen_news.iter().any(|s| s == &dn.id) && !announced.contains(&dn.id))
                    .cloned();
                if let Some(ref item) = first_new {
                    announced.insert(item.id.clone());
                }
                let banner_msg = first_new.map(|dn| format!("Новость от разработчика: {} — откройте 🔔", dn.title));
                let banner_msg_ui = banner_msg.clone();
                let weak_ui = weak_news.clone();
                let weak_clr = weak_news.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = weak_ui.upgrade() {
                        let mut unread = 0i32;
                        let mut ui_items: Vec<TvNotifItem> = dev_news
                            .iter()
                            .map(|dn| {
                                let seen = seen_news.iter().any(|k| k == &dn.id);
                                if !seen {
                                    unread += 1;
                                }
                                TvNotifItem {
                                    id: 0,
                                    kind: SharedString::from("dev"),
                                    title: SharedString::from(dn.title.as_str()),
                                    episode_label: SharedString::default(),
                                    body: SharedString::from(dn.body.as_str()),
                                    air_date: SharedString::from(dn.date.as_str()),
                                    ended: false,
                                    seen,
                                }
                            })
                            .collect();
                        for a in &alerts {
                            let ek = format!("{}:S{:02}E{:02}", a.id, a.season, a.episode);
                            let seen = seen_keys.iter().any(|k| k == &ek);
                            if !seen {
                                unread += 1;
                            }
                            let ep_lbl = if a.ep_name.is_empty() {
                                format!("S{:02}E{:02}", a.season, a.episode)
                            } else {
                                format!("S{:02}E{:02} — {}", a.season, a.episode, a.ep_name)
                            };
                            ui_items.push(TvNotifItem {
                                id: a.id as i32,
                                kind: SharedString::from("ep"),
                                title: SharedString::from(a.title.as_str()),
                                episode_label: SharedString::from(ep_lbl),
                                body: SharedString::default(),
                                air_date: SharedString::from(a.air_date.as_str()),
                                ended: a.ended,
                                seen,
                            });
                        }
                        w.set_notif_items(ModelRc::new(VecModel::from(ui_items)));
                        w.set_notif_unread(unread);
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

    // Navigate
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_navigate(move |tab| {
            let Some(w) = weak.upgrade() else { return };
            w.set_mob_grid_scroll_y(0.0);
            w.set_mob_det_scroll_y(0.0);
            w.set_active_tab(tab.clone());
            match tab.as_str() {
                "home" => {
                    load_home_async(&w, &st_arc);
                }
                "favorites" => {
                    {
                        let mut st = st_arc.lock().unwrap();
                        st.grid_all = merged_favorites(&st);
                        st.grid_base_title = "Избранное".to_string();
                        st.grid_kind.clear();
                        st.grid_api_exhausted = true;
                        st.grid_page = 0;
                    }
                    show_grid_page(&w, &st_arc, 0);
                }
                "watch_later" => {
                    {
                        let mut st = st_arc.lock().unwrap();
                        st.grid_all = merged_watch_later(&st);
                        st.grid_base_title = "Смотреть позже".to_string();
                        st.grid_kind.clear();
                        st.grid_api_exhausted = true;
                        st.grid_page = 0;
                    }
                    show_grid_page(&w, &st_arc, 0);
                }
                "movies" | "series" => {
                    let mtype = if tab == "movies" { "movie" } else { "tv" };
                    let base_title = if mtype == "movie" { "Новинки фильмов" } else { "Топ сериалов" };
                    let kind = if mtype == "movie" { "movies" } else { "series" };
                    let cache_key = format!("top_fire:{mtype}:1");
                    let cached = {
                        let now = now_unix_secs();
                        let st = st_arc.lock().unwrap();
                        st.cache.catalogs.get(&cache_key).filter(|e| e.is_fresh(now)).map(|e| e.data.clone())
                    };
                    if let Some(items) = cached {
                        {
                            let mut st = st_arc.lock().unwrap();
                            st.grid_all = items;
                            st.grid_base_title = base_title.to_string();
                            st.grid_kind = kind.to_string();
                            st.grid_api_page = 1;
                            st.grid_api_exhausted = false;
                            st.grid_loading_more = false;
                            st.grid_page = 0;
                        }
                        show_grid_page(&w, &st_arc, 0);
                        return;
                    }
                    w.set_grid_title(SharedString::from(base_title));
                    w.set_grid_items(ModelRc::default());
                    w.set_grid_has_prev(false);
                    w.set_grid_has_next(false);
                    let weak2 = weak.clone();
                    let st2 = Arc::clone(&st_arc);
                    let (rt_handle, client_c, cfg_c) = {
                        let st = st_arc.lock().unwrap();
                        (st.rt.handle().clone(), st.client.clone(), st.cfg.clone())
                    };
                    rt_handle.spawn(async move {
                        let cub_res = if mtype == "movie" {
                            api::cub::fetch_releases(&client_c).await
                        } else {
                            api::cub::fetch_top_fire(&client_c, "tv", 1).await
                        };
                        let items_res = match cub_res {
                            Ok(v) if !v.is_empty() => Ok(v),
                            _ => api::tmdb::fetch_fresh_releases(&client_c, &cfg_c, mtype).await,
                        };
                        if let Ok(items) = items_res {
                            {
                                let mut st = st2.lock().unwrap();
                                st.cache.catalogs.insert(cache_key, CacheEntry::new(items.clone()));
                                let _ = save_cache(&st.root, &st.cache);
                                st.grid_all = items;
                                st.grid_base_title = base_title.to_string();
                                st.grid_kind = kind.to_string();
                                st.grid_api_page = 1;
                                st.grid_api_exhausted = false;
                                st.grid_loading_more = false;
                                st.grid_page = 0;
                            }
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(w2) = weak2.upgrade() {
                                    show_grid_page(&w2, &st2, 0);
                                }
                            });
                        }
                    });
                }
                "collections" => {
                    let cached = {
                        let now = now_unix_secs();
                        let st = st_arc.lock().unwrap();
                        st.cache.collections.as_ref().filter(|e| e.is_fresh(now)).map(|e| e.data.clone())
                    };
                    if let Some(items) = cached {
                        {
                            let mut st = st_arc.lock().unwrap();
                            st.grid_all = items;
                            st.grid_base_title = "Все коллекции".to_string();
                            st.grid_kind = "collections".to_string();
                            st.grid_api_page = 1;
                            st.grid_api_exhausted = false;
                            st.grid_loading_more = false;
                            st.grid_page = 0;
                        }
                        show_grid_page(&w, &st_arc, 0);
                        return;
                    }
                    w.set_grid_title(SharedString::from("Все коллекции"));
                    w.set_grid_items(ModelRc::default());
                    w.set_grid_has_prev(false);
                    w.set_grid_has_next(false);
                    let weak2 = weak.clone();
                    let st2 = Arc::clone(&st_arc);
                    let (rt_handle, client_c) = {
                        let st = st_arc.lock().unwrap();
                        (st.rt.handle().clone(), st.client.clone())
                    };
                    rt_handle.spawn(async move {
                        if let Ok(items) = api::cub::fetch_collections(&client_c, 1).await {
                            {
                                let mut st = st2.lock().unwrap();
                                st.cache.collections = Some(CacheEntry::new(items.clone()));
                                let _ = save_cache(&st.root, &st.cache);
                                st.grid_all = items;
                                st.grid_base_title = "Все коллекции".to_string();
                                st.grid_kind = "collections".to_string();
                                st.grid_api_page = 1;
                                st.grid_api_exhausted = false;
                                st.grid_loading_more = false;
                                st.grid_page = 0;
                            }
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(w2) = weak2.upgrade() {
                                    show_grid_page(&w2, &st2, 0);
                                }
                            });
                        }
                    });
                }
                "search" => {
                    w.set_tv_search_zone(0);
                    w.set_tv_search_btn(0);
                    w.set_ai_error(SharedString::default());
                    w.set_ai_loading(false);
                    w.set_grid_title(SharedString::from("Поиск"));
                    w.set_grid_items(ModelRc::default());
                    w.set_grid_has_prev(false);
                    w.set_grid_has_next(false);
                    w.set_tv_grid_idx(0);
                    w.set_mob_grid_scroll_y(0.0);
                    let mut st = st_arc.lock().unwrap();
                    st.grid_all.clear();
                    st.grid_kind.clear();
                    st.grid_api_exhausted = true;
                }
                "ai_search" => {
                    w.set_tv_search_zone(0);
                    w.set_tv_search_btn(0);
                    w.set_ai_error(SharedString::default());
                    w.set_ai_loading(false);
                    w.set_grid_title(SharedString::from("AI-поиск по описанию"));
                    w.set_grid_items(ModelRc::default());
                    w.set_grid_has_prev(false);
                    w.set_grid_has_next(false);
                    w.set_tv_grid_idx(0);
                    w.set_mob_grid_scroll_y(0.0);
                    let mut st = st_arc.lock().unwrap();
                    st.grid_all.clear();
                    st.grid_kind.clear();
                    st.grid_api_exhausted = true;
                }
                _ => {}
            }
        });
    }

    // Native Android keyboard & voice search
    {
        let weak = win.as_weak();
        win.on_open_native_search(move |q| {
            if let Err(e) = call_activity_search_method("openNativeSearchDialog", Some(q.as_str())) {
                if let Some(w) = weak.upgrade() {
                    w.set_status_banner(SharedString::from(format!("Ошибка клавиатуры: {e}")));
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        win.on_start_voice_search(move || {
            if let Err(e) = call_activity_search_method("startVoiceSearch", None) {
                if let Some(w) = weak.upgrade() {
                    w.set_status_banner(SharedString::from(format!("Ошибка голосового ввода: {e}")));
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_grid_next_page(move || {
            let Some(w) = weak.upgrade() else { return };
            let page_sz = grid_page_size(&w);
            let (next, need_fetch, kind, col_id, next_api_page, rt_handle, client_c) = {
                let mut st = st_arc.lock().unwrap();
                let next = st.grid_page + 1;
                let need = next * page_sz >= st.grid_all.len();
                let should_fetch = need && !st.grid_api_exhausted && !st.grid_loading_more && !st.grid_kind.is_empty();
                if should_fetch {
                    st.grid_loading_more = true;
                }
                (
                    next,
                    should_fetch,
                    st.grid_kind.clone(),
                    st.grid_col_id,
                    st.grid_api_page + 1,
                    st.rt.handle().clone(),
                    st.client.clone(),
                )
            };
            if !need_fetch {
                show_grid_page(&w, &st_arc, next);
                return;
            }
            w.set_status_banner(SharedString::from("Загрузка следующей страницы..."));
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            rt_handle.spawn(async move {
                let res = match kind.as_str() {
                    "movies" => api::cub::fetch_top_fire(&client_c, "movie", next_api_page).await,
                    "series" => api::cub::fetch_top_fire(&client_c, "tv", next_api_page).await,
                    "collections" => api::cub::fetch_collections(&client_c, next_api_page).await,
                    "collection_items" => api::cub::fetch_collection_items(&client_c, col_id, next_api_page).await,
                    _ => Ok(Vec::new()),
                };
                let added = match res {
                    Ok(items) => {
                        let mut st = st2.lock().unwrap();
                        st.grid_loading_more = false;
                        st.grid_api_page = next_api_page;
                        let mut count = 0usize;
                        for it in items {
                            if !st.grid_all.iter().any(|x| x.id == it.id && x.media_type == it.media_type) {
                                st.grid_all.push(it);
                                count += 1;
                            }
                        }
                        if count == 0 {
                            st.grid_api_exhausted = true;
                        }
                        count
                    }
                    Err(_) => {
                        let mut st = st2.lock().unwrap();
                        st.grid_loading_more = false;
                        st.grid_api_exhausted = true;
                        0
                    }
                };
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        w2.set_status_banner(SharedString::default());
                        if added > 0 {
                            show_grid_page(&w2, &st2, next);
                        } else {
                            let cur = st2.lock().unwrap().grid_page;
                            show_grid_page(&w2, &st2, cur);
                        }
                    }
                });
            });
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_grid_prev_page(move || {
            if let Some(w) = weak.upgrade() {
                let prev = st_arc.lock().unwrap().grid_page.saturating_sub(1);
                show_grid_page(&w, &st_arc, prev);
            }
        });
    }
    {
        win.on_exit_app(move || {
            let _ = call_activity_search_method("exitApp", None);
            let _ = slint::quit_event_loop();
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_request_back_exit(move || {
            let now = std::time::Instant::now();
            let should_exit = {
                let mut st = st_arc.lock().unwrap();
                if let Some(prev) = st.last_back_press {
                    if now.duration_since(prev) <= std::time::Duration::from_secs(2) {
                        true
                    } else {
                        st.last_back_press = Some(now);
                        false
                    }
                } else {
                    st.last_back_press = Some(now);
                    false
                }
            };
            if should_exit {
                let _ = call_activity_search_method("exitApp", None);
                let _ = slint::quit_event_loop();
            } else if let Some(w) = weak.upgrade() {
                w.set_status_banner(SharedString::from("Нажмите «Назад» ещё раз для выхода"));
            }
        });
    }

    // Search
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_search_submitted(move |q| {
            let Some(w) = weak.upgrade() else { return };
            if q == "__KP_BACKSPACE__" {
                let mut cur = w.get_cfg_kp_key().to_string();
                cur.pop();
                w.set_cfg_kp_key(SharedString::from(cur));
                return;
            }
            if q == "__BACKSPACE__" {
                let mut cur = w.get_search_query().to_string();
                cur.pop();
                w.set_search_query(SharedString::from(cur));
                return;
            }
            let query = q.trim().to_string();
            if query.is_empty() { return; }
            w.set_is_loading(true);
            w.set_ai_error(SharedString::default());
            w.set_grid_title(SharedString::from(format!("Поиск: {query}")));
            w.set_grid_items(ModelRc::default());
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c, cfg_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.cfg.clone())
            };
            rt_handle.spawn(async move {
                match api::tmdb::search_multi(&client_c, &cfg_c, &query, 1).await {
                    Ok(items) => {
                        let empty = items.is_empty();
                        {
                            let mut st = st2.lock().unwrap();
                            st.grid_all = items;
                            st.grid_base_title = format!("Поиск: {query}");
                            st.grid_page = 0;
                        }
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                w2.set_is_loading(false);
                                if empty {
                                    w2.set_ai_error(SharedString::from("Ничего не найдено."));
                                }
                                show_grid_page(&w2, &st2, 0);
                            }
                        });
                    }
                    Err(e) => {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                w2.set_is_loading(false);
                                w2.set_ai_error(SharedString::from(format!("Ошибка поиска: {e}")));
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
        win.on_ai_search_submitted(move |q| {
            let Some(w) = weak.upgrade() else { return };
            let query = q.trim().to_string();
            if query.is_empty() {
                return;
            }
            w.set_ai_loading(true);
            w.set_ai_error(SharedString::default());
            w.set_grid_title(SharedString::from(format!("AI-поиск: {query}")));
            w.set_grid_items(ModelRc::default());
            w.set_grid_has_prev(false);
            w.set_grid_has_next(false);
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c, cfg_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.cfg.clone())
            };
            rt_handle.spawn(async move {
                let res = api::ai::ai_search_bot(&client_c, &cfg_c, &query).await;
                match res {
                    Ok(items) => {
                        {
                            let mut st = st2.lock().unwrap();
                            st.grid_all = items;
                            st.grid_base_title = format!("AI-поиск: {query}");
                            st.grid_page = 0;
                        }
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                w2.set_ai_loading(false);
                                show_grid_page(&w2, &st2, 0);
                            }
                        });
                    }
                    Err(e) => {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                w2.set_ai_loading(false);
                                w2.set_ai_error(SharedString::from(e.as_str()));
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
            let (cached, rt_handle, client_c, token) = {
                let st = st_arc.lock().unwrap();
                let has = st.rec_card_key == key && !st.rec_all.is_empty();
                (has, st.rt.handle().clone(), st.client.clone(), st.cfg.cub_token.clone())
            };
            if cached {
                w.set_detail_rec_loading(false);
                w.set_detail_rec_error(SharedString::default());
                show_rec_page(&w, &st_arc, 0);
                return;
            }
            w.set_detail_rec_loading(true);
            w.set_detail_rec_error(SharedString::default());
            w.set_detail_rec_items(ModelRc::default());
            w.set_detail_rec_has_prev(false);
            w.set_detail_rec_has_next(false);
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            rt_handle.spawn(async move {
                match api::cub::ai_recommend(&client_c, &token, id, &mtype).await {
                    Ok(items) => {
                        {
                            let mut st = st2.lock().unwrap();
                            st.rec_all = items;
                            st.rec_page = 0;
                            st.rec_card_key = key;
                        }
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                w2.set_detail_rec_loading(false);
                                show_rec_page(&w2, &st2, 0);
                            }
                        });
                    }
                    Err(e) => {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                w2.set_detail_rec_loading(false);
                                w2.set_detail_rec_error(SharedString::from(e.as_str()));
                            }
                        });
                    }
                }
            });
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_rec_next_page(move || {
            if let Some(w) = weak.upgrade() {
                let next = st_arc.lock().unwrap().rec_page + 1;
                show_rec_page(&w, &st_arc, next);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_rec_prev_page(move || {
            if let Some(w) = weak.upgrade() {
                let prev = st_arc.lock().unwrap().rec_page.saturating_sub(1);
                show_rec_page(&w, &st_arc, prev);
            }
        });
    }

    // CUB Device Auth (login by code on TV) & Logout
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_cub_start_device_login(move || {
            let Some(w) = weak.upgrade() else { return };
            w.set_cub_auth_status(SharedString::from("Запрос кода у CUB..."));
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c, my_gen) = {
                let mut st = st_arc.lock().unwrap();
                st.cub_auth_gen += 1;
                (st.rt.handle().clone(), st.client.clone(), st.cub_auth_gen)
            };
            rt_handle.spawn(async move {
                match api::cub::request_device_code(&client_c).await {
                    Ok(dc) => {
                        let ucode = dc.user_code.clone();
                        let vuri = dc.verification_uri.clone();
                        let w_c = weak2.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = w_c.upgrade() {
                                w2.set_cub_user_code(SharedString::from(ucode.as_str()));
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
                            if st2.lock().unwrap().cub_auth_gen != my_gen {
                                return;
                            }
                            match api::cub::poll_device_token(&client_c, &dc.device_code).await {
                                Ok(api::cub::CubPollResult::Pending) => {}
                                Ok(api::cub::CubPollResult::SlowDown(iv)) => {
                                    wait_sec = iv.max(5);
                                }
                                Ok(api::cub::CubPollResult::Approved { token, email }) => {
                                    {
                                        let mut st = st2.lock().unwrap();
                                        st.cfg.cub_token = token;
                                        st.cfg.cub_email = email.clone();
                                        let _ = save_config(&st.root, &st.cfg);
                                    }
                                    let w_c = weak2.clone();
                                    let st_sync = Arc::clone(&st2);
                                    let _ = slint::invoke_from_event_loop(move || {
                                        if let Some(w2) = w_c.upgrade() {
                                            w2.set_cub_email(SharedString::from(email.as_str()));
                                            w2.set_cub_user_code(SharedString::default());
                                            w2.set_cub_verify_url(SharedString::default());
                                            w2.set_cub_auth_status(SharedString::default());
                                            w2.set_status_banner(SharedString::from("Аккаунт CUB успешно подключён!"));
                                            cub_sync_async(&w2, &st_sync);
                                        }
                                    });
                                    return;
                                }
                                Ok(api::cub::CubPollResult::Rejected(msg)) => {
                                    let w_c = weak2.clone();
                                    let _ = slint::invoke_from_event_loop(move || {
                                        if let Some(w2) = w_c.upgrade() {
                                            w2.set_cub_user_code(SharedString::default());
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
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_cub_logout(move || {
            let Some(w) = weak.upgrade() else { return };
            {
                let mut st = st_arc.lock().unwrap();
                st.cub_auth_gen += 1;
                st.cfg.cub_token.clear();
                st.cfg.cub_email.clear();
                st.cub_profile_id = None;
                st.cub_favs_cache.clear();
                st.cub_wath_cache.clear();
                st.cub_hist_cache.clear();
                st.cub_bookmark_ids.clear();
                st.cub_profiles_cache.clear();
                let _ = save_config(&st.root, &st.cfg);
            }
            w.set_cub_email(SharedString::default());
            w.set_cub_profile_name(SharedString::default());
            w.set_cub_profiles(ModelRc::default());
            w.set_cub_user_code(SharedString::default());
            w.set_cub_verify_url(SharedString::default());
            w.set_cub_auth_status(SharedString::default());
            w.set_status_banner(SharedString::from("Вы вышли из аккаунта CUB"));
        });
    }

    // CUB Profiles & Notifications & Back
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_open_cub_profiles(move || {
            let Some(w) = weak.upgrade() else { return };
            let profs = st_arc.lock().unwrap().cub_profiles_cache.clone();
            let cur_pid = st_arc.lock().unwrap().cub_profile_id;
            let ui_profs: Vec<TvCubProfileData> = profs
                .iter()
                .map(|p| TvCubProfileData {
                    id: p.id as i32,
                    name: SharedString::from(p.name.as_str()),
                    active: cur_pid.map(|id| id == p.id).unwrap_or(p.main),
                })
                .collect();
            w.set_cub_profiles(ModelRc::new(VecModel::from(ui_profs)));
            w.set_cub_picker_for_bookmark(false);
            w.set_tv_profile_idx(0);
            w.set_show_cub_profiles(true);
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_select_cub_profile(move |pid| {
            let Some(w) = weak.upgrade() else { return };
            w.set_show_cub_profiles(false);
            let pid64 = pid as i64;
            let (rt_handle, client, token) = {
                let mut st = st_arc.lock().unwrap();
                st.cub_profile_id = Some(pid64);
                st.cfg.cub_profile_id = pid64;
                let _ = save_config(&st.root, &st.cfg);
                (st.rt.handle().clone(), st.client.clone(), st.cfg.cub_token.clone())
            };
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            rt_handle.spawn(async move {
                let _ = api::cub::set_active_profile(&client, &token, pid64).await;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        cub_sync_async(&w2, &st2);
                    }
                });
            });
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_add_bookmark_to_profile(move |pid| {
            let Some(w) = weak.upgrade() else { return };
            w.set_show_cub_profiles(false);
            let pid64 = pid as i64;
            let (rt_handle, client, token, card_opt, cur_pid) = {
                let mut st = st_arc.lock().unwrap();
                let Some(card) = st.current_detail_card.clone() else { return };
                if st.cub_profile_id == Some(pid64) || st.cub_profile_id.is_none() {
                    if !st.lib.watch_later.iter().any(|x| x.id == card.id && x.media_type == card.media_type) {
                        st.lib.watch_later.insert(0, card.clone());
                        let _ = save_library(&st.root, &st.lib);
                    }
                    w.set_detail_is_wath(true);
                }
                (
                    st.rt.handle().clone(),
                    st.client.clone(),
                    st.cfg.cub_token.clone(),
                    Some(card),
                    st.cub_profile_id,
                )
            };
            if let Some(card) = card_opt {
                let weak2 = weak.clone();
                let st2 = Arc::clone(&st_arc);
                rt_handle.spawn(async move {
                    let _ = api::cub::cub_add_bookmark(&client, &token, Some(pid64), "wath", &card).await;
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w2) = weak2.upgrade() {
                            w2.set_status_banner(SharedString::from("Добавлено в «Смотреть позже»"));
                            if cur_pid == Some(pid64) {
                                cub_sync_async(&w2, &st2);
                            }
                        }
                    });
                });
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_open_notifs(move || {
            if let Some(w) = weak.upgrade() {
                check_notifs_async(&w, &st_arc, true);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_mark_notifs_read(move || {
            let Some(w) = weak.upgrade() else { return };
            {
                let mut st = st_arc.lock().unwrap();
                let alerts = st.notif_alerts.clone();
                let dev_news = st.notif_dev_news.clone();
                for dn in &dev_news {
                    if !st.cfg.seen_news_ids.iter().any(|k| k == &dn.id) {
                        st.cfg.seen_news_ids.push(dn.id.clone());
                    }
                }
                for a in &alerts {
                    let ek = format!("{}:S{:02}E{:02}", a.id, a.season, a.episode);
                    if !st.lib.seen_episode_keys.iter().any(|k| k == &ek) {
                        st.lib.seen_episode_keys.push(ek);
                    }
                }
                let _ = save_config(&st.root, &st.cfg);
                let _ = save_library(&st.root, &st.lib);
            }
            w.set_notif_items(ModelRc::default());
            w.set_notif_unread(0);
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_open_notif_series(move |sid| {
            let Some(w) = weak.upgrade() else { return };
            let sid64 = sid as i64;
            let found = {
                let st = st_arc.lock().unwrap();
                st.lib
                    .favorites
                    .iter()
                    .chain(st.lib.watch_later.iter())
                    .chain(st.lib.history.iter())
                    .find(|c| c.id == sid64 && c.media_type == "tv")
                    .cloned()
            };
            let card = found.unwrap_or_else(|| MediaCard {
                id: sid64,
                media_type: "tv".to_string(),
                ..Default::default()
            });
            w.invoke_open_card(to_tv_card(&card, Image::default(), Image::default()));
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_go_back(move || {
            let Some(w) = weak.upgrade() else { return };
            let prev_card = {
                let mut st = st_arc.lock().unwrap();
                st.detail_stack.pop()
            };
            if let Some(c) = prev_card {
                {
                    let mut st = st_arc.lock().unwrap();
                    st.current_detail_card = None;
                }
                w.set_active_tab(w.get_previous_tab());
                w.invoke_open_card(to_tv_card(&c, Image::default(), Image::default()));
            } else {
                w.set_active_tab(w.get_previous_tab());
                w.set_tv_zone(1);
            }
        });
    }

    // Hover hero
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_hover_hero(move |card| {
            let Some(w) = weak.upgrade() else { return };
            let bd_url = card.backdrop_url.to_string();
            w.set_hero_card(card);
            let cached = st_arc.lock().unwrap().img_cache.get(&bd_url).cloned();
            if let Some(buf) = cached {
                w.set_hero_backdrop(Image::from_rgba8(buf));
            } else if !bd_url.is_empty() {
                let weak2 = weak.clone();
                let st2 = Arc::clone(&st_arc);
                let (rt_handle, client_c) = {
                    let st = st_arc.lock().unwrap();
                    (st.rt.handle().clone(), st.client.clone())
                };
                rt_handle.spawn(async move {
                    let imgs = fetch_images_batch_sized(&client_c, vec![bd_url.clone()], &st2, true).await;
                    if let Some(buf) = imgs.get(&bd_url).cloned() {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                if w2.get_hero_card().backdrop_url.as_str() == bd_url {
                                    w2.set_hero_backdrop(Image::from_rgba8(buf));
                                }
                            }
                        });
                    }
                });
            }
        });
    }

    // Open card
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_open_card(move |card| {
            let Some(w) = weak.upgrade() else { return };
            if card.media_type == "collection" {
                let col_id = card.id as i64;
                let col_title = card.title.to_string();
                w.set_grid_title(SharedString::from(col_title.as_str()));
                w.set_grid_items(ModelRc::default());
                w.set_grid_has_prev(false);
                w.set_grid_has_next(false);
                let weak2 = weak.clone();
                let st2 = Arc::clone(&st_arc);
                let (rt_handle, client_c) = {
                    let st = st_arc.lock().unwrap();
                    (st.rt.handle().clone(), st.client.clone())
                };
                rt_handle.spawn(async move {
                    if let Ok(items) = api::cub::fetch_collection_items(&client_c, col_id, 1).await {
                        {
                            let mut st = st2.lock().unwrap();
                            st.grid_all = items;
                            st.grid_base_title = col_title;
                            st.grid_kind = "collection_items".to_string();
                            st.grid_col_id = col_id;
                            st.grid_api_page = 1;
                            st.grid_api_exhausted = false;
                            st.grid_loading_more = false;
                            st.grid_page = 0;
                        }
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w2) = weak2.upgrade() {
                                show_grid_page(&w2, &st2, 0);
                            }
                        });
                    }
                });
                return;
            }
            let cur = w.get_active_tab();
            if cur != "details" {
                w.set_previous_tab(cur.clone());
                st_arc.lock().unwrap().detail_stack.clear();
            } else {
                let mut st = st_arc.lock().unwrap();
                if let Some(prev_mc) = st.current_detail_card.take() {
                    if prev_mc.id != card.id as i64 || prev_mc.media_type != card.media_type.as_str() {
                        st.detail_stack.push(prev_mc);
                    }
                }
            }
            w.set_active_tab(SharedString::from("details"));
            w.set_detail_tab(0);
            w.set_tv_detail_tab_idx(0);
            w.set_tv_detail_zone(0);
            w.set_tv_detail_idx(0);
            w.set_mob_det_scroll_y(0.0);
            w.set_detail_card(card.clone());
            w.set_detail_short_overview(SharedString::from(short_overview(card.overview.as_str())));
            w.set_hero_backdrop(Image::default());
            w.set_detail_runtime(SharedString::default());
            w.set_detail_genres(SharedString::default());
            w.set_detail_kp_rating(SharedString::default());
            w.set_detail_seasons(ModelRc::default());
            w.set_detail_episodes(ModelRc::default());
            w.set_detail_rec_items(ModelRc::default());
            w.set_detail_rec_loading(false);
            w.set_detail_rec_error(SharedString::default());
            w.set_detail_rec_has_prev(false);
            w.set_detail_rec_has_next(false);
            w.set_detail_kp_awards(ModelRc::default());
            w.set_detail_kp_wins(0);
            w.set_detail_kp_noms(0);
            w.set_detail_kp_facts(ModelRc::default());
            w.set_detail_kp_images(ModelRc::default());
            w.set_detail_kp_sequels(ModelRc::default());
            w.set_detail_kp_tab(SharedString::from("info"));
            w.set_detail_kp_fact_filter(SharedString::from("ALL"));
            w.set_kp_lightbox_idx(-1);

            let mc = from_tv_card(&card);
            let bd_url = if same_image_file(&mc.backdrop_url, &mc.poster_url) {
                String::new()
            } else {
                mc.backdrop_url.clone()
            };
            let poster_url = mc.poster_url.clone();
            let id = mc.id;
            let mtype = mc.media_type.clone();
            let source = mc.source.clone();
            let title = mc.title.clone();
            let year = mc.year.clone();
            {
                let mut st = st_arc.lock().unwrap();
                let key = format!("{}:{}", mtype, id);
                let (saved_s, saved_e) = st
                    .lib
                    .progress
                    .get(&key)
                    .map(|p| (p.season.max(1), p.episode.max(1)))
                    .unwrap_or((1, 1));
                st.current_detail_card = Some(mc);
                st.selected_season = saved_s;
                st.selected_episode = saved_e;
                w.set_detail_is_fav(merged_favorites(&st).iter().any(|f| f.id == id && f.media_type == mtype));
                w.set_detail_is_wath(merged_watch_later(&st).iter().any(|f| f.id == id && f.media_type == mtype));
                if mtype == "tv" && st.lib.progress.contains_key(&key) {
                    w.set_detail_watch_label(SharedString::from(format!("▶  Смотреть S{saved_s:02}E{saved_e:02}")));
                } else {
                    w.set_detail_watch_label(SharedString::from("▶  Смотреть"));
                }
            }

            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c, cfg_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.cfg.clone())
            };
            rt_handle.spawn(async move {
                let mut resolved_id = id;
                let mut resolved_mtype = mtype.clone();
                if (resolved_id < 0
                    || (!source.is_empty()
                        && !source.eq_ignore_ascii_case("tmdb")
                        && !source.eq_ignore_ascii_case("cub")))
                    && !title.is_empty()
                {
                    if let Ok(found) = api::tmdb::search_multi(&client_c, &cfg_c, &title, 1).await {
                        if let Some(m) = found
                            .iter()
                            .find(|x| x.media_type == mtype && (year.is_empty() || x.year == year))
                            .or_else(|| found.first())
                        {
                            resolved_id = m.id;
                            resolved_mtype = m.media_type.clone();
                        }
                    }
                }
                let det_res = api::tmdb::fetch_details(&client_c, &cfg_c, &resolved_mtype, resolved_id).await;
                let (eff_title, eff_year, eff_imdb, eff_bd) = match &det_res {
                    Ok(d) => {
                        let b = if !d.card.backdrop_url.is_empty() && !same_image_file(&d.card.backdrop_url, &poster_url) {
                            d.card.backdrop_url.clone()
                        } else {
                            bd_url.clone()
                        };
                        (d.card.title.clone(), d.card.year.clone(), d.imdb_id.clone(), b)
                    }
                    Err(_) => (title.clone(), year.clone(), String::new(), bd_url.clone()),
                };
                let bd_urls = if eff_bd.is_empty() { vec![] } else { vec![eff_bd.clone()] };
                let (kp_det, bd_imgs) = tokio::join!(
                    api::kinopoisk::fetch_kp_details(&client_c, &cfg_c, &eff_imdb, &eff_title, &eff_year),
                    fetch_images_batch_sized(&client_c, bd_urls, &st2, true)
                );
                let kp_extras = if let Some(kp_id) = kp_det.as_ref().map(|k| k.kp_id).filter(|&id| id > 0) {
                    Some(api::kinopoisk::fetch_kp_extras(&client_c, &cfg_c, kp_id).await)
                } else {
                    None
                };
                let extra_imgs = if let Some(ref ex) = kp_extras {
                    let mut ex_urls = Vec::new();
                    for im in &ex.images {
                        let u = if !im.preview_url.is_empty() { &im.preview_url } else { &im.image_url };
                        if !u.is_empty() {
                            ex_urls.push(u.clone());
                        }
                    }
                    for sq in &ex.sequels {
                        if !sq.poster_url.is_empty() {
                            ex_urls.push(sq.poster_url.clone());
                        }
                    }
                    if ex_urls.is_empty() {
                        HashMap::new()
                    } else {
                        fetch_images_batch_sized(&client_c, ex_urls, &st2, false).await
                    }
                } else {
                    HashMap::new()
                };
                let bd_buf = bd_imgs.get(&eff_bd).cloned();
                if let Ok(det) = det_res {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w2) = weak2.upgrade() {
                            if !det.card.title.is_empty() && title.is_empty() {
                                w2.set_detail_card(to_tv_card(&det.card, Image::default(), Image::default()));
                                w2.set_detail_short_overview(SharedString::from(short_overview(&det.card.overview)));
                            } else if !det.card.overview.trim().is_empty() {
                                let mut cur = w2.get_detail_card();
                                if cur.overview.trim().is_empty() {
                                    cur.overview = SharedString::from(det.card.overview.as_str());
                                    w2.set_detail_card(cur);
                                    w2.set_detail_short_overview(SharedString::from(short_overview(&det.card.overview)));
                                }
                            }
                            if let Some(buf) = bd_buf {
                                w2.set_hero_backdrop(Image::from_rgba8(buf));
                            }
                            w2.set_detail_runtime(SharedString::from(det.runtime.as_str()));
                            w2.set_detail_genres(SharedString::from(det.genres.join(", ")));
                            if let Some(kp) = kp_det.and_then(|k| k.rating_kp) {
                                w2.set_detail_kp_rating(SharedString::from(format!("{kp:.1}")));
                            }
                            if let Some(ex) = kp_extras {
                                let aw_list: Vec<TvKpAwardData> = ex
                                    .awards
                                    .iter()
                                    .map(|a| TvKpAwardData {
                                        name: SharedString::from(a.name.as_str()),
                                        win: a.win,
                                        year: a.year,
                                        nomination: SharedString::from(a.nomination.as_str()),
                                        icon_kind: SharedString::from(api::kinopoisk::award_icon_kind(&a.name)),
                                    })
                                    .collect();
                                let f_list: Vec<TvKpFactData> = ex
                                    .facts
                                    .iter()
                                    .map(|f| TvKpFactData {
                                        text: SharedString::from(f.text.as_str()),
                                        kind: SharedString::from(f.kind.as_str()),
                                        spoiler: f.spoiler,
                                        revealed: !f.spoiler,
                                    })
                                    .collect();
                                let i_list: Vec<TvKpImageData> = ex
                                    .images
                                    .iter()
                                    .map(|im| {
                                        let u = if !im.preview_url.is_empty() { &im.preview_url } else { &im.image_url };
                                        let loaded = extra_imgs.get(u).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                                        TvKpImageData {
                                            image_url: SharedString::from(im.image_url.as_str()),
                                            preview_url: SharedString::from(im.preview_url.as_str()),
                                            kind: SharedString::from(im.kind.as_str()),
                                            img: loaded,
                                        }
                                    })
                                    .collect();
                                let s_list: Vec<TvCardData> = ex
                                    .sequels
                                    .iter()
                                    .map(|sq| {
                                        let sp = extra_imgs.get(&sq.poster_url).map(|b| Image::from_rgba8(b.clone())).unwrap_or_default();
                                        let mc = MediaCard {
                                            id: -(sq.kp_id.max(1)),
                                            media_type: "movie".to_string(),
                                            title: sq.title.clone(),
                                            year: sq.relation.clone(),
                                            poster_url: sq.poster_url.clone(),
                                            ..Default::default()
                                        };
                                        to_tv_card(&mc, sp, Image::default())
                                    })
                                    .collect();
                                let mob_def = if !f_list.is_empty() {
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
                                w2.set_mob_kp_tab(SharedString::from(mob_def));
                            }
                            if !det.seasons.is_empty() {
                                let (sel_s, sel_e, watched) = {
                                    let st = st2.lock().unwrap();
                                    let tv_key = format!("tv:{id}");
                                    (
                                        st.selected_season,
                                        st.selected_episode,
                                        st.lib.watched_episodes.get(&tv_key).cloned().unwrap_or_default(),
                                    )
                                };
                                let active_s = if det.seasons.contains(&sel_s) { sel_s } else { det.seasons[0] };
                                w2.set_detail_active_season(active_s);
                                w2.set_detail_seasons(ModelRc::new(VecModel::from(det.seasons.clone())));
                                if active_s == det.seasons[0] {
                                    let eps: Vec<TvEpisodeData> = det
                                        .episodes
                                        .iter()
                                        .map(|e| {
                                            let ek = format!("{}:{}", e.season, e.episode);
                                            TvEpisodeData {
                                                season: e.season,
                                                episode: e.episode,
                                                title: SharedString::from(e.title.as_str()),
                                                air_date: SharedString::from(e.air_date.as_str()),
                                                watched: watched.iter().any(|x| x == &ek),
                                                current: e.season == sel_s && e.episode == sel_e,
                                            }
                                        })
                                        .collect();
                                    w2.set_detail_episodes(ModelRc::new(VecModel::from(eps)));
                                } else {
                                    w2.invoke_select_season(active_s);
                                }
                            }
                        }
                    });
                }
            });
        });
    }

    // Reveal KP spoiler fact & open KP image lightbox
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
                        let imgs = fetch_images_batch_sized(&client_c, vec![full_url.clone()], &st2, true).await;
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

    // Select Season / Episode / Favorite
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
                            let (sel_s, sel_e, watched) = {
                                let st = st2.lock().unwrap();
                                let tv_key = format!("tv:{tv_id}");
                                (
                                    st.selected_season,
                                    st.selected_episode,
                                    st.lib.watched_episodes.get(&tv_key).cloned().unwrap_or_default(),
                                )
                            };
                            let list: Vec<TvEpisodeData> = eps
                                .iter()
                                .map(|e| {
                                    let ek = format!("{}:{}", e.season, e.episode);
                                    TvEpisodeData {
                                        season: e.season,
                                        episode: e.episode,
                                        title: SharedString::from(e.title.as_str()),
                                        air_date: SharedString::from(e.air_date.as_str()),
                                        watched: watched.iter().any(|x| x == &ek),
                                        current: e.season == sel_s && e.episode == sel_e,
                                    }
                                })
                                .collect();
                            w2.set_detail_episodes(ModelRc::new(VecModel::from(list)));
                        }
                    });
                }
            });
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_select_episode(move |season, episode| {
            {
                let mut st = st_arc.lock().unwrap();
                st.selected_season = season;
                st.selected_episode = episode;
            }
            if let Some(w) = weak.upgrade() {
                w.set_detail_watch_label(SharedString::from(format!("▶  Смотреть S{season:02}E{episode:02}")));
                let cur_eps: Vec<TvEpisodeData> = (0..w.get_detail_episodes().row_count())
                    .filter_map(|i| w.get_detail_episodes().row_data(i))
                    .map(|mut ep| {
                        ep.current = ep.season == season && ep.episode == episode;
                        ep
                    })
                    .collect();
                w.set_detail_episodes(ModelRc::new(VecModel::from(cur_eps)));
                w.invoke_open_torrent_picker();
            }
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_toggle_favorite(move || {
            let Some(w) = weak.upgrade() else { return };
            let (refresh_fav_page, cub_op) = {
                let mut st = st_arc.lock().unwrap();
                let Some(card) = st.current_detail_card.clone() else { return };
                let in_favs = merged_favorites(&st).iter().any(|f| f.id == card.id && f.media_type == card.media_type);
                let added = if in_favs {
                    st.lib.favorites.retain(|f| !(f.id == card.id && f.media_type == card.media_type));
                    st.cub_favs_cache.retain(|f| !(f.id == card.id && f.media_type == card.media_type));
                    w.set_detail_is_fav(false);
                    false
                } else {
                    st.lib.favorites.insert(0, card.clone());
                    w.set_detail_is_fav(true);
                    true
                };
                let _ = save_library(&st.root, &st.lib);
                let op = if !st.cfg.cub_token.trim().is_empty() {
                    let known = st.cub_bookmark_ids.get(&("book".to_string(), card.id)).cloned().unwrap_or_default();
                    Some((st.rt.handle().clone(), st.client.clone(), st.cfg.cub_token.clone(), st.cub_profile_id, card, added, known))
                } else {
                    None
                };
                let page = if w.get_previous_tab() == "favorites" {
                    st.grid_all = merged_favorites(&st);
                    Some(st.grid_page)
                } else {
                    None
                };
                (page, op)
            };
            if let Some((rt_h, cl, tok, pid, card, added, known)) = cub_op {
                rt_h.spawn(async move {
                    if added {
                        let _ = api::cub::cub_add_bookmark(&cl, &tok, pid, "book", &card).await;
                    } else {
                        let _ = api::cub::cub_remove_bookmark(&cl, &tok, pid, "book", card.id, known).await;
                    }
                });
            }
            if let Some(page) = refresh_fav_page {
                show_grid_page(&w, &st_arc, page);
            }
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_toggle_watch_later(move || {
            let Some(w) = weak.upgrade() else { return };
            let (show_picker, refresh_page, cub_op) = {
                let mut st = st_arc.lock().unwrap();
                let Some(card) = st.current_detail_card.clone() else { return };
                let exists = merged_watch_later(&st).iter().any(|f| f.id == card.id && f.media_type == card.media_type);
                if !exists && st.cub_profiles_cache.len() > 1 && !st.cfg.cub_token.trim().is_empty() {
                    (true, None, None)
                } else {
                    let added = if exists {
                        st.lib.watch_later.retain(|f| !(f.id == card.id && f.media_type == card.media_type));
                        st.cub_wath_cache.retain(|f| !(f.id == card.id && f.media_type == card.media_type));
                        w.set_detail_is_wath(false);
                        false
                    } else {
                        st.lib.watch_later.insert(0, card.clone());
                        w.set_detail_is_wath(true);
                        true
                    };
                    let _ = save_library(&st.root, &st.lib);
                    let op = if !st.cfg.cub_token.trim().is_empty() {
                        let known = st.cub_bookmark_ids.get(&("wath".to_string(), card.id)).cloned().unwrap_or_default();
                        Some((st.rt.handle().clone(), st.client.clone(), st.cfg.cub_token.clone(), st.cub_profile_id, card, added, known))
                    } else {
                        None
                    };
                    let page = if w.get_previous_tab() == "watch_later" {
                        st.grid_all = merged_watch_later(&st);
                        Some(st.grid_page)
                    } else {
                        None
                    };
                    (false, page, op)
                }
            };
            if show_picker {
                let (profs, cur_pid) = {
                    let st = st_arc.lock().unwrap();
                    (st.cub_profiles_cache.clone(), st.cub_profile_id)
                };
                let ui_profs: Vec<TvCubProfileData> = profs
                    .iter()
                    .map(|p| TvCubProfileData {
                        id: p.id as i32,
                        name: SharedString::from(p.name.as_str()),
                        active: cur_pid.map(|id| id == p.id).unwrap_or(p.main),
                    })
                    .collect();
                w.set_cub_profiles(ModelRc::new(VecModel::from(ui_profs)));
                w.set_cub_picker_for_bookmark(true);
                w.set_tv_profile_idx(0);
                w.set_show_cub_profiles(true);
                return;
            }
            if let Some((rt_h, cl, tok, pid, card, added, known)) = cub_op {
                rt_h.spawn(async move {
                    if added {
                        let _ = api::cub::cub_add_bookmark(&cl, &tok, pid, "wath", &card).await;
                    } else {
                        let _ = api::cub::cub_remove_bookmark(&cl, &tok, pid, "wath", card.id, known).await;
                    }
                });
            }
            if let Some(page) = refresh_page {
                show_grid_page(&w, &st_arc, page);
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
            let (new_len, cub_op) = {
                let mut st = st_arc.lock().unwrap();
                st.lib.history.retain(|h| !(h.id == id && h.media_type == mtype));
                st.cub_hist_cache.retain(|h| !(h.id == id && h.media_type == mtype));
                st.lib.progress.remove(&key);
                st.lib.watched_episodes.remove(&key);
                let _ = save_library(&st.root, &st.lib);
                let op = if !st.cfg.cub_token.trim().is_empty() {
                    let known = st.cub_bookmark_ids.get(&("history".to_string(), id)).cloned().unwrap_or_default();
                    Some((st.rt.handle().clone(), st.client.clone(), st.cfg.cub_token.clone(), st.cub_profile_id, known))
                } else {
                    None
                };
                (st.lib.history.len().min(4) as i32, op)
            };
            if let Some((rt_h, cl, tok, pid, known)) = cub_op {
                rt_h.spawn(async move {
                    let _ = api::cub::cub_remove_bookmark(&cl, &tok, pid, "history", id, known).await;
                });
            }
            let cur_idx = w.get_tv_col_idx();
            let next_idx = if new_len <= 0 { 0 } else { cur_idx.min(new_len - 1) };
            w.set_tv_col_idx(next_idx);
            w.set_tv_del_focus(false);
            load_home_async(&w, &st_arc);
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_remove_from_favorites(move |card| {
            let Some(w) = weak.upgrade() else { return };
            let id = card.id as i64;
            let mtype = card.media_type.to_string();
            let (cur_page, prev_idx, cub_op) = {
                let mut st = st_arc.lock().unwrap();
                st.lib.favorites.retain(|f| !(f.id == id && f.media_type == mtype));
                st.cub_favs_cache.retain(|f| !(f.id == id && f.media_type == mtype));
                let _ = save_library(&st.root, &st.lib);
                st.grid_all = merged_favorites(&st);
                let op = if !st.cfg.cub_token.trim().is_empty() {
                    let known = st.cub_bookmark_ids.get(&("book".to_string(), id)).cloned().unwrap_or_default();
                    Some((st.rt.handle().clone(), st.client.clone(), st.cfg.cub_token.clone(), st.cub_profile_id, known))
                } else {
                    None
                };
                (st.grid_page, w.get_tv_grid_idx(), op)
            };
            if let Some((rt_h, cl, tok, pid, known)) = cub_op {
                rt_h.spawn(async move {
                    let _ = api::cub::cub_remove_bookmark(&cl, &tok, pid, "book", id, known).await;
                });
            }
            w.set_tv_del_focus(false);
            show_grid_page(&w, &st_arc, cur_page);
            let visible = w.get_grid_items().row_count() as i32;
            if visible > 0 {
                w.set_tv_grid_idx(prev_idx.min(visible - 1));
            }
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_remove_from_watch_later(move |card| {
            let Some(w) = weak.upgrade() else { return };
            let id = card.id as i64;
            let mtype = card.media_type.to_string();
            let (cur_page, prev_idx, cub_op) = {
                let mut st = st_arc.lock().unwrap();
                st.lib.watch_later.retain(|f| !(f.id == id && f.media_type == mtype));
                st.cub_wath_cache.retain(|f| !(f.id == id && f.media_type == mtype));
                let _ = save_library(&st.root, &st.lib);
                st.grid_all = merged_watch_later(&st);
                let op = if !st.cfg.cub_token.trim().is_empty() {
                    let known = st.cub_bookmark_ids.get(&("wath".to_string(), id)).cloned().unwrap_or_default();
                    Some((st.rt.handle().clone(), st.client.clone(), st.cfg.cub_token.clone(), st.cub_profile_id, known))
                } else {
                    None
                };
                (st.grid_page, w.get_tv_grid_idx(), op)
            };
            if let Some((rt_h, cl, tok, pid, known)) = cub_op {
                rt_h.spawn(async move {
                    let _ = api::cub::cub_remove_bookmark(&cl, &tok, pid, "wath", id, known).await;
                });
            }
            w.set_tv_del_focus(false);
            show_grid_page(&w, &st_arc, cur_page);
            let visible = w.get_grid_items().row_count() as i32;
            if visible > 0 {
                w.set_tv_grid_idx(prev_idx.min(visible - 1));
            }
        });
    }

    // Quick Watch (auto-pick best torrent and launch external player)
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_quick_watch(move || {
            let Some(w) = weak.upgrade() else { return };
            w.set_launch_status(SharedString::from("Подключение к TorrServe MatriX..."));
            let card = w.get_detail_card();
            let mc = from_tv_card(&card);
            let title = card.title.to_string();
            let orig = card.original_title.to_string();
            let year = card.year.to_string();
            let mtype = card.media_type.to_string();
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c, cfg_c, sel_s, sel_e, saved_tor) = {
                let st = st_arc.lock().unwrap();
                let key = format!("{mtype}:{}", mc.id);
                let saved = st
                    .lib
                    .progress
                    .get(&key)
                    .filter(|p| !p.magnet.is_empty())
                    .map(|p| (p.magnet.clone(), p.torrent_title.clone()));
                (
                    st.rt.handle().clone(),
                    st.client.clone(),
                    st.cfg.clone(),
                    st.selected_season,
                    st.selected_episode,
                    saved,
                )
            };
            rt_handle.spawn(async move {
                if !torrserve_api::is_alive(&client_c, &cfg_c).await {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w2) = weak2.upgrade() {
                            w2.set_torrserve_alive(false);
                            w2.set_launch_status(SharedString::default());
                            w2.set_status_banner(SharedString::from(
                                "TorrServe MatriX не отвечает! Запустите TorrServe на приставке.",
                            ));
                        }
                    });
                    return;
                }
                let (tor_magnet, tor_title) = if let Some((m, t)) = saved_tor {
                    (m, t)
                } else {
                    let w_srch = weak2.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w2) = w_srch.upgrade() {
                            w2.set_launch_status(SharedString::from("Поиск лучшей раздачи..."));
                        }
                    });
                    let res = api::jacred::search_torrents_with_opts(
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
                    .await;
                    let items = res.items;
                    let best = items
                        .iter()
                        .filter(|t| api::jacred::torrent_matches_media(&t.title, &title, &orig, &year))
                        .find(|t| t.seeders > 0 && t.quality.eq_ignore_ascii_case("1080p"))
                        .or_else(|| {
                            items
                                .iter()
                                .filter(|t| api::jacred::torrent_matches_media(&t.title, &title, &orig, &year))
                                .find(|t| t.seeders > 0)
                        })
                        .cloned();
                    let Some(tor) = best else {
                        if !items.is_empty() {
                            st2.lock().unwrap().current_torrents = items;
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(w2) = weak2.upgrade() {
                                    w2.set_launch_status(SharedString::default());
                                    w2.set_torrents_loading(false);
                                    w2.set_show_torrents(true);
                                    let flt = w2.get_torrent_filter();
                                    w2.invoke_filter_torrents(flt);
                                    w2.set_status_banner(SharedString::from(
                                        "Нет точного совпадения — выберите раздачу вручную",
                                    ));
                                }
                            });
                        } else {
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(w2) = weak2.upgrade() {
                                    w2.set_launch_status(SharedString::default());
                                    w2.set_status_banner(SharedString::from("Раздачи не найдены"));
                                }
                            });
                        }
                        return;
                    };
                    (tor.magnet, tor.title)
                };
                let w_files = weak2.clone();
                let files = torrserve_api::fetch_torrent_files_with_progress(&client_c, &cfg_c, &tor_magnet, 18, move |att, tot| {
                    let w_c = w_files.clone();
                    let msg = if att == 1 {
                        "Получение списка файлов торрента...".to_string()
                    } else {
                        format!("Ожидание метаданных TorrServe ({att}/{tot})...")
                    };
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w2) = w_c.upgrade() {
                            w2.set_launch_status(SharedString::from(msg.as_str()));
                        }
                    });
                }).await;
                let (idx, matched_name) = if mtype == "tv" {
                    torrserve_api::try_match_episode_file(&files, sel_s, sel_e)
                        .unwrap_or_else(|| (files.first().map(|f| f.id).unwrap_or(1), String::new()))
                } else {
                    (
                        files.first().map(|f| f.id).unwrap_or(1),
                        files.first().map(|f| f.path.clone()).unwrap_or_default(),
                    )
                };
                let short_name = matched_name.rsplit(['/', '\\']).next().unwrap_or(&matched_name).to_string();
                let launch_msg = if mtype == "tv" && !short_name.is_empty() {
                    format!("Запуск S{sel_s:02}E{sel_e:02} • файл #{idx}: {short_name}")
                } else {
                    format!("Запуск файла #{idx} в плеере...")
                };
                let w_pre = weak2.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = w_pre.upgrade() {
                        w2.set_launch_status(SharedString::from(launch_msg.as_str()));
                    }
                });
                let url = torrserve_api::stream_url(&cfg_c, &tor_magnet, idx);
                let display_title = if mtype == "tv" {
                    format!("{title} S{sel_s:02}E{sel_e:02}")
                } else {
                    title
                };
                let player_pkg = cfg_c.android_player_pkg.clone();
                let (mkey, resume_ms) = record_watch_history(&st2, &mc, sel_s, sel_e, &tor_magnet, &tor_title);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        w2.set_torrserve_alive(true);
                        w2.set_launch_status(SharedString::default());
                        w2.set_status_banner(SharedString::default());
                        if let Err(e) = open_external_player_android(&url, &display_title, &player_pkg, &mkey, resume_ms) {
                            w2.set_status_banner(SharedString::from(format!("Ошибка запуска плеера: {e}")));
                        }
                    }
                });
            });
        });
    }

    // Torrent picker & launch External Player
    fn spawn_tv_torrent_search(
        w: &TvMainWindow,
        st_arc: &Arc<Mutex<TvState>>,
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
        let st2 = Arc::clone(st_arc);
        let (rt_handle, client_c, cfg_c, sel_s, ranked_c) = {
            let st = st_arc.lock().unwrap();
            (
                st.rt.handle().clone(),
                st.client.clone(),
                st.cfg.clone(),
                st.selected_season,
                st.jacred_ranked_urls.clone(),
            )
        };
        let is_best_mode = server_filter == "best";
        let update_statuses = server_filter == "all" || is_best_mode;
        rt_handle.spawn(async move {
            let best_url = if is_best_mode {
                ranked_c.first().cloned().unwrap_or_else(|| "all".to_string())
            } else {
                server_filter.clone()
            };
            let mut effective_srv = best_url.clone();
            let mut res = api::jacred::search_torrents_with_opts(
                &client_c,
                &cfg_c,
                &title,
                &orig,
                &year,
                &mtype,
                sel_s,
                &best_url,
                &custom_query,
            )
            .await;
            if is_best_mode && res.items.is_empty() && best_url != "all" {
                effective_srv = "all".to_string();
                res = api::jacred::search_torrents_with_opts(
                    &client_c,
                    &cfg_c,
                    &title,
                    &orig,
                    &year,
                    &mtype,
                    sel_s,
                    "all",
                    &custom_query,
                )
                .await;
            }
            {
                st2.lock().unwrap().current_torrents = res.items;
            }
            let statuses: Vec<TvJacredServerData> = cfg_c
                .jacred_urls
                .iter()
                .map(|url| {
                    let st_opt = res.server_statuses.iter().find(|(su, _, _)| su == url);
                    let label = url
                        .trim_start_matches("https://")
                        .trim_start_matches("http://")
                        .trim_end_matches('/')
                        .to_string();
                    let (alive, cnt) = st_opt
                        .map(|(_, ok, c)| (*ok, *c as i32))
                        .unwrap_or_else(|| (ranked_c.iter().any(|r| r == url), 0));
                    TvJacredServerData {
                        url: SharedString::from(url.as_str()),
                        label: SharedString::from(label.as_str()),
                        alive,
                        count: cnt,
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
                    if update_statuses {
                        w2.set_jacred_servers(ModelRc::new(VecModel::from(statuses)));
                    }
                    if is_best_mode {
                        w2.set_active_jacred_server(SharedString::from(effective_srv.as_str()));
                        w2.set_active_jacred_label(SharedString::from(eff_label.as_str()));
                        w2.set_active_jacred_alive(true);
                    }
                    let flt = w2.get_torrent_filter();
                    w2.invoke_filter_torrents(flt);
                }
            });
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_open_torrent_picker(move || {
            let Some(w) = weak.upgrade() else { return };
            w.set_show_torrents(true);
            w.set_jacred_dropdown_open(false);
            w.set_torrent_filter(SharedString::from("all"));
            w.set_torrent_text_filter(SharedString::default());
            w.set_active_jacred_server(SharedString::from("all"));
            w.set_active_jacred_label(SharedString::from("Все серверы"));
            w.set_active_jacred_alive(true);
            w.set_jacred_servers(ModelRc::default());
            spawn_tv_torrent_search(&w, &st_arc, "best".to_string(), String::new());
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_select_jacred_server(move |srv| {
            let Some(w) = weak.upgrade() else { return };
            w.set_active_jacred_server(srv.clone());
            let q = w.get_torrent_text_filter().to_string();
            spawn_tv_torrent_search(&w, &st_arc, srv.to_string(), q);
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_search_torrents_query(move |q| {
            let Some(w) = weak.upgrade() else { return };
            let srv = w.get_active_jacred_server().to_string();
            spawn_tv_torrent_search(&w, &st_arc, srv, q.to_string());
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_filter_torrents(move |flt| {
            let Some(w) = weak.upgrade() else { return };
            w.set_torrent_filter(flt.clone());
            let txt = w.get_torrent_text_filter().to_string().to_lowercase();
            let words: Vec<&str> = txt.split_whitespace().collect();
            let items = st_arc.lock().unwrap().current_torrents.clone();
            let list: Vec<TvTorrentData> = items
                .into_iter()
                .filter(|t| flt == "all" || t.quality.eq_ignore_ascii_case(flt.as_str()))
                .filter(|t| {
                    if words.is_empty() {
                        return true;
                    }
                    let hay = format!("{} {} {}", t.title, t.voices, t.tracker).to_lowercase();
                    words.iter().all(|w| {
                        if *w == "дубляж" {
                            hay.contains("дубляж") || hay.contains("дублирован")
                        } else {
                            hay.contains(w)
                        }
                    })
                })
                .map(|t| TvTorrentData {
                    title: SharedString::from(t.title.as_str()),
                    magnet: SharedString::from(t.magnet.as_str()),
                    quality: SharedString::from(t.quality.as_str()),
                    size: SharedString::from(t.size.as_str()),
                    seeders: t.seeders as i32,
                    peers: t.peers as i32,
                    tracker: SharedString::from(t.tracker.as_str()),
                    voices: SharedString::from(t.voices.as_str()),
                })
                .collect();
            w.set_torrents(ModelRc::new(VecModel::from(list)));
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_play_torrent(move |tor| {
            let Some(w) = weak.upgrade() else { return };
            w.set_show_torrents(false);
            w.set_launch_status(SharedString::from("Подключение к TorrServe MatriX..."));

            let magnet = tor.magnet.to_string();
            let tor_title = tor.title.to_string();
            let card = w.get_detail_card();
            let mc = from_tv_card(&card);
            let title = card.title.to_string();
            let mtype = card.media_type.to_string();
            let weak2 = weak.clone();
            let st2 = Arc::clone(&st_arc);
            let (rt_handle, client_c, cfg_c, sel_s, sel_e) = {
                let st = st_arc.lock().unwrap();
                (
                    st.rt.handle().clone(),
                    st.client.clone(),
                    st.cfg.clone(),
                    st.selected_season,
                    st.selected_episode,
                )
            };
            rt_handle.spawn(async move {
                if !torrserve_api::is_alive(&client_c, &cfg_c).await {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w2) = weak2.upgrade() {
                            w2.set_torrserve_alive(false);
                            w2.set_launch_status(SharedString::default());
                            w2.set_status_banner(SharedString::from(
                                "TorrServe MatriX не отвечает! Запустите TorrServe на приставке или проверьте IP в Настройках.",
                            ));
                        }
                    });
                    return;
                }
                let w_files = weak2.clone();
                let files = torrserve_api::fetch_torrent_files_with_progress(&client_c, &cfg_c, &magnet, 18, move |att, tot| {
                    let w_c = w_files.clone();
                    let msg = if att == 1 {
                        "Получение списка файлов торрента...".to_string()
                    } else {
                        format!("Ожидание метаданных TorrServe ({att}/{tot})...")
                    };
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w2) = w_c.upgrade() {
                            w2.set_launch_status(SharedString::from(msg.as_str()));
                        }
                    });
                }).await;
                let (idx, matched_name) = if mtype == "tv" {
                    torrserve_api::try_match_episode_file(&files, sel_s, sel_e)
                        .unwrap_or_else(|| (files.first().map(|f| f.id).unwrap_or(1), String::new()))
                } else {
                    (
                        files.first().map(|f| f.id).unwrap_or(1),
                        files.first().map(|f| f.path.clone()).unwrap_or_default(),
                    )
                };
                let short_name = matched_name.rsplit(['/', '\\']).next().unwrap_or(&matched_name).to_string();
                let launch_msg = if mtype == "tv" && !short_name.is_empty() {
                    format!("Запуск S{sel_s:02}E{sel_e:02} • файл #{idx}: {short_name}")
                } else {
                    format!("Запуск файла #{idx} в плеере...")
                };
                let w_pre = weak2.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = w_pre.upgrade() {
                        w2.set_launch_status(SharedString::from(launch_msg.as_str()));
                    }
                });
                let url = torrserve_api::stream_url(&cfg_c, &magnet, idx);
                let display_title = if mtype == "tv" {
                    format!("{title} S{sel_s:02}E{sel_e:02}")
                } else {
                    title
                };
                let player_pkg = cfg_c.android_player_pkg.clone();
                let (mkey, resume_ms) = record_watch_history(&st2, &mc, sel_s, sel_e, &magnet, &tor_title);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        w2.set_torrserve_alive(true);
                        w2.set_launch_status(SharedString::default());
                        w2.set_status_banner(SharedString::default());
                        if let Err(e) = open_external_player_android(&url, &display_title, &player_pkg, &mkey, resume_ms) {
                            w2.set_status_banner(SharedString::from(format!("Ошибка запуска плеера: {e}")));
                        }
                    }
                });
            });
        });
    }

    // Settings
    {
        let weak = win.as_weak();
        win.on_open_settings_input(move |tag, title, init| {
            if let Err(e) = open_native_settings_input_android(tag.as_str(), title.as_str(), init.as_str()) {
                if let Some(w) = weak.upgrade() {
                    w.set_status_banner(SharedString::from(format!("Ошибка ввода: {e}")));
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_save_settings(move || {
            let Some(w) = weak.upgrade() else { return };
            {
                let mut st = st_arc.lock().unwrap();
                st.cfg.torrserve_url = w.get_cfg_torrserve_url().to_string().trim().to_string();
                st.cfg.kinopoisk_api_key = w.get_cfg_kp_key().to_string().trim().to_string();
                st.cfg.android_player_pkg = w.get_cfg_player_pkg().to_string().trim().to_string();
                st.cfg.log_level = w.get_cfg_log_level().to_string();
                st.cfg.auto_report_crashes = w.get_cfg_auto_report();
                st.cfg.low_memory_mode = w.get_cfg_low_memory();
                kinolampa_core::logger::set_level(if st.cfg.log_level.eq_ignore_ascii_case("debug") {
                    kinolampa_core::logger::LogLevel::Debug
                } else {
                    kinolampa_core::logger::LogLevel::Info
                });
                let jr_raw = w.get_cfg_jacred_urls().to_string();
                let jr_list: Vec<String> = jr_raw
                    .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                if !jr_list.is_empty() {
                    st.cfg.jacred_disabled_urls.retain(|d| !jr_list.iter().any(|a| a.eq_ignore_ascii_case(d)));
                    st.cfg.jacred_urls = jr_list;
                }
                let _ = save_config(&st.root, &st.cfg);
                sync_android_jacred_items(&w, &st.cfg);
            }
            w.set_status_banner(SharedString::from("Настройки сохранены!"));
            w.invoke_check_torrserve();
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_send_diagnostic_report(move || {
            let Some(w) = weak.upgrade() else { return };
            w.set_report_busy(true);
            w.set_report_status(SharedString::from("Сбор логов и отправка..."));
            let dev_extra = call_main_activity_ret_string("getDeviceInfo");
            let (rt_h, client_c, root_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.root.clone())
            };
            let w2 = w.as_weak();
            rt_h.spawn(async move {
                let hw = kinolampa_core::logger::collect_hardware_info(&dev_extra);
                let tail = kinolampa_core::logger::log_tail(&root_c, 120);
                let outcome = kinolampa_core::logger::send_report_to_bot(
                    &client_c,
                    "https://kinolampa-bot.npantyukhin.workers.dev",
                    "manual",
                    &hw,
                    &tail,
                    env!("CARGO_PKG_VERSION"),
                )
                .await;
                let msg = match outcome {
                    kinolampa_core::logger::ReportOutcome::Sent => "Отчёт отправлен разработчику!",
                    kinolampa_core::logger::ReportOutcome::Duplicate => "Похожий отчёт уже отправлен за 24 ч.",
                    kinolampa_core::logger::ReportOutcome::RateLimited => "Слишком много отчётов, попробуйте позже.",
                    kinolampa_core::logger::ReportOutcome::Failed(e) => {
                        kinolampa_core::logger::log(&format!("Manual report failed: {e}"));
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
        win.on_toggle_jacred_url(move |raw| {
            let Some(w) = weak.upgrade() else { return };
            let u = raw.trim().to_string();
            let cfg_clone = {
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
                st.cfg.clone()
            };
            w.set_cfg_jacred_urls(SharedString::from(cfg_clone.jacred_urls.join(", ")));
            sync_android_jacred_items(&w, &cfg_clone);
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_check_torrserve(move || {
            let Some(_w) = weak.upgrade() else { return };
            let weak2 = weak.clone();
            let (rt_handle, client_c, cfg_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.cfg.clone())
            };
            rt_handle.spawn(async move {
                let alive = torrserve_api::is_alive(&client_c, &cfg_c).await;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        w2.set_torrserve_alive(alive);
                        w2.set_status_banner(SharedString::from(if alive {
                            "TorrServe подключён!"
                        } else {
                            "TorrServe не отвечает"
                        }));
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
        win.set_qr_kp(make_qr("https://kinopoiskapiunofficial.tech"));
        win.set_qr_cub_reg(make_qr("https://cub.red"));
        win.set_qr_bot(make_qr("https://t.me/Kinolampa_bot"));
        win.set_qr_github(make_qr("https://github.com/npantyukhin/KinoLampa"));
    }

    {
        let weak = win.as_weak();
        win.on_copy_text(move |txt| {
            let s = txt.as_str();
            if let Err(e) = call_main_activity_str("copyToClipboard", s) {
                if let Some(w) = weak.upgrade() {
                    w.set_status_banner(SharedString::from(format!("Ошибка копирования: {e}")));
                }
            }
        });
    }

    {
        let weak = win.as_weak();
        win.on_open_url(move |url| {
            if let Err(e) = call_main_activity_str("openUrl", url.as_str()) {
                if let Some(w) = weak.upgrade() {
                    w.set_status_banner(SharedString::from(format!("Ошибка открытия ссылки: {e}")));
                }
            }
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_install_app(move |which| {
            let Some(w) = weak.upgrade() else { return };
            let which_s = which.to_string();
            let (rt_handle, _client_c, root_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.root.clone())
            };
            w.set_launch_status(SharedString::from(if which_s == "torrserve" {
                "Скачивание TorrServe MatriX..."
            } else {
                "Скачивание Just Player..."
            }));
            let weak2 = weak.clone();
            rt_handle.spawn(async move {
                let res: Result<String, String> = async {
                    let dl_client = api::http_client(120);
                    let dl_url = if which_s == "torrserve" {
                        let fallback_url = "https://github.com/YouROK/TorrServe/releases/download/MatriX.145.Client/TorrServe_MatriX.145.Client.apk".to_string();
                        let api_res = dl_client
                            .get("https://api.github.com/repos/YouROK/TorrServe/releases?per_page=5")
                            .header("User-Agent", "Kinolampa-TV")
                            .send()
                            .await;
                        match api_res {
                            Ok(resp) if resp.status().is_success() => {
                                match resp.json::<serde_json::Value>().await {
                                    Ok(val) => val
                                        .as_array()
                                        .into_iter()
                                        .flatten()
                                        .flat_map(|rel| {
                                            rel.get("assets")
                                                .and_then(|a| a.as_array())
                                                .into_iter()
                                                .flatten()
                                        })
                                        .filter_map(|a| {
                                            let name = a.get("name")?.as_str()?.to_lowercase();
                                            let url = a.get("browser_download_url")?.as_str()?.to_string();
                                            if name.ends_with(".apk") && name.contains("matrix") {
                                                Some(url)
                                            } else {
                                                None
                                            }
                                        })
                                        .next()
                                        .unwrap_or(fallback_url),
                                    Err(_) => fallback_url,
                                }
                            }
                            _ => fallback_url,
                        }
                    } else {
                        let fallback_url = "https://github.com/moneytoo/Player/releases/download/v0.220/Just.Player.v0.220.apk".to_string();
                        let api_res = dl_client
                            .get("https://api.github.com/repos/MoneyToo/Player/releases/latest")
                            .header("User-Agent", "Kinolampa-TV")
                            .send()
                            .await;
                        match api_res {
                            Ok(resp) if resp.status().is_success() => {
                                match resp.json::<serde_json::Value>().await {
                                    Ok(rel) => rel
                                        .get("assets")
                                        .and_then(|a| a.as_array())
                                        .into_iter()
                                        .flatten()
                                        .filter_map(|a| {
                                            let name = a.get("name")?.as_str()?.to_lowercase();
                                            let url = a.get("browser_download_url")?.as_str()?.to_string();
                                            if !name.ends_with(".apk") {
                                                return None;
                                            }
                                            let score = if name.contains("universal") || (!name.contains("arm64") && !name.contains("legacy")) {
                                                2
                                            } else {
                                                1
                                            };
                                            Some((score, url))
                                        })
                                        .max_by_key(|(s, _)| *s)
                                        .map(|(_, u)| u)
                                        .unwrap_or(fallback_url),
                                    Err(_) => fallback_url,
                                }
                            }
                            _ => fallback_url,
                        }
                    };
                    let resp = dl_client
                        .get(&dl_url)
                        .header("User-Agent", "Kinolampa-TV")
                        .send()
                        .await
                        .map_err(|e| e.to_string())?;
                    if !resp.status().is_success() {
                        return Err(format!("HTTP {} при загрузке APK", resp.status()));
                    }
                    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
                    let cache_dir = root_c.join("cache");
                    let _ = std::fs::create_dir_all(&cache_dir);
                    let fname = if which_s == "torrserve" { "torrserve_latest.apk" } else { "justplayer_latest.apk" };
                    let path = cache_dir.join(fname);
                    std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
                    Ok(format!("cache/{fname}"))
                }
                .await;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w2) = weak2.upgrade() {
                        w2.set_launch_status(SharedString::default());
                        match res {
                            Ok(rel) => {
                                if let Err(e) = call_main_activity_str("installApkFile", &rel) {
                                    w2.set_status_banner(SharedString::from(format!("Ошибка установки: {e}")));
                                }
                            }
                            Err(e) => {
                                w2.set_status_banner(SharedString::from(format!("Ошибка скачивания: {e}")));
                            }
                        }
                    }
                });
            });
        });
    }

    // Background auto-update check at startup
    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        let (rt_handle, client_c) = {
            let st = st_arc.lock().unwrap();
            (st.rt.handle().clone(), st.client.clone())
        };
        rt_handle.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            let current = env!("CARGO_PKG_VERSION");
            if let Ok(rel) = kinolampa_core::updater::fetch_latest_release(&client_c).await {
                let newer = kinolampa_core::updater::is_newer_version(current, &rel.version)
                    && kinolampa_core::updater::pick_android_asset(&rel, std::env::consts::ARCH).is_some();
                let ver = rel.version;
                let notes = rel.notes;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = weak.upgrade() {
                        if newer {
                            w.set_update_available_version(SharedString::from(&ver));
                            w.set_update_notes(SharedString::from(&notes));
                            w.set_update_status(SharedString::from(format!(
                                "Доступна новая версия {ver} (текущая {current})"
                            )));
                            if w.get_status_banner().is_empty() {
                                w.set_status_banner(SharedString::from(format!(
                                    "Доступно обновление {ver} — откройте Настройки"
                                )));
                            }
                        } else {
                            w.set_update_available_version(SharedString::default());
                            w.set_update_notes(SharedString::default());
                            w.set_update_status(SharedString::from(format!(
                                "Установлена актуальная версия ({current})"
                            )));
                        }
                    }
                });
            }
        });
    }

    {
        let weak = win.as_weak();
        let st_arc = Arc::clone(&state);
        win.on_check_updates(move || {
            let Some(w) = weak.upgrade() else { return };
            let (rt_handle, client_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone())
            };
            w.set_update_busy(true);
            w.set_update_status(SharedString::from("Проверка обновлений..."));
            let weak2 = weak.clone();
            rt_handle.spawn(async move {
                let current = env!("CARGO_PKG_VERSION");
                let res = kinolampa_core::updater::fetch_latest_release(&client_c).await;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = weak2.upgrade() {
                        w.set_update_busy(false);
                        match res {
                            Ok(rel) => {
                                let has_asset = kinolampa_core::updater::pick_android_asset(
                                    &rel,
                                    std::env::consts::ARCH,
                                )
                                .is_some();
                                if kinolampa_core::updater::is_newer_version(current, &rel.version)
                                    && has_asset
                                {
                                    w.set_update_available_version(SharedString::from(&rel.version));
                                    w.set_update_notes(SharedString::from(&rel.notes));
                                    w.set_update_status(SharedString::from(format!(
                                        "Доступна новая версия {} (текущая {current})",
                                        rel.version
                                    )));
                                } else if kinolampa_core::updater::is_newer_version(current, &rel.version) {
                                    w.set_update_available_version(SharedString::default());
                                    w.set_update_notes(SharedString::default());
                                    w.set_update_status(SharedString::from(format!(
                                        "Вышла версия {}, но APK для {} не найден",
                                        rel.version,
                                        std::env::consts::ARCH
                                    )));
                                } else {
                                    w.set_update_available_version(SharedString::default());
                                    w.set_update_notes(SharedString::default());
                                    w.set_update_status(SharedString::from(format!(
                                        "Установлена актуальная версия ({current})"
                                    )));
                                }
                            }
                            Err(e) => {
                                w.set_update_status(SharedString::from(format!(
                                    "Ошибка проверки: {e}"
                                )));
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
            let (rt_handle, client_c, root_c) = {
                let st = st_arc.lock().unwrap();
                (st.rt.handle().clone(), st.client.clone(), st.root.clone())
            };
            w.set_update_busy(true);
            w.set_update_status(SharedString::from("Загрузка обновления APK..."));
            w.set_launch_progress(0.0);
            w.set_launch_status(SharedString::from("Загрузка обновления Kinolampa..."));
            let weak2 = weak.clone();
            rt_handle.spawn(async move {
                let res: Result<String, String> = async {
                    let rel = kinolampa_core::updater::fetch_latest_release(&client_c).await?;
                    let asset = kinolampa_core::updater::pick_android_asset(&rel, std::env::consts::ARCH)
                        .ok_or_else(|| "APK для этой архитектуры не найден в релизе".to_string())?
                        .clone();
                    let dl_client = api::http_client(180);
                    let cache_dir = root_c.join("cache");
                    let _ = std::fs::create_dir_all(&cache_dir);
                    let apk_path = cache_dir.join("kinolampa_update.apk");
                    let ver_c = rel.version.clone();
                    let known_size = (asset.size > 0).then_some(asset.size);
                    let weak_p = weak2.clone();
                    kinolampa_core::updater::download_asset_with_progress(
                        &dl_client,
                        &asset.download_url,
                        &apk_path,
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
                                    w.set_launch_progress(pct);
                                    w.set_launch_status(SharedString::from(msg.as_str()));
                                    w.set_update_status(SharedString::from(msg.as_str()));
                                }
                            });
                        },
                    )
                    .await?;
                    Ok(rel.version)
                }
                .await;

                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = weak2.upgrade() {
                        w.set_update_busy(false);
                        w.set_launch_progress(-1.0);
                        w.set_launch_status(SharedString::default());
                        match res {
                            Ok(ver) => {
                                if let Err(e) = call_main_activity_str("installApkFile", "cache/kinolampa_update.apk") {
                                    w.set_update_status(SharedString::from(format!("Ошибка запуска установки: {e}")));
                                    w.set_status_banner(SharedString::from(format!("Ошибка установки APK: {e}")));
                                } else {
                                    w.set_update_status(SharedString::from(format!("Запущена установка {ver}")));
                                }
                            }
                            Err(e) => {
                                w.set_update_status(SharedString::from(format!("Ошибка загрузки: {e}")));
                                w.set_status_banner(SharedString::from(format!("Ошибка загрузки обновления: {e}")));
                            }
                        }
                    }
                });
            });
        });
    }

    win.run().expect("Android TV event loop error");
}

fn sync_android_jacred_items(win: &TvMainWindow, cfg: &AppConfig) {
    let short_label = |u: &str| -> String {
        u.trim()
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_end_matches('/')
            .to_string()
    };
    let mut items: Vec<TvJacredConfigItem> = cfg
        .jacred_urls
        .iter()
        .map(|u| TvJacredConfigItem {
            url: SharedString::from(u.as_str()),
            label: SharedString::from(short_label(u)),
            enabled: true,
        })
        .collect();
    for u in &cfg.jacred_disabled_urls {
        if !cfg.jacred_urls.iter().any(|x| x.eq_ignore_ascii_case(u)) {
            items.push(TvJacredConfigItem {
                url: SharedString::from(u.as_str()),
                label: SharedString::from(short_label(u)),
                enabled: false,
            });
        }
    }
    win.set_cfg_jacred_items(ModelRc::new(VecModel::from(items)));
}
