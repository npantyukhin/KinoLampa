use libloading::{Library, Symbol};
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_double, c_int, c_void};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

const MPV_FORMAT_INT64: c_int = 4;
const MPV_FORMAT_DOUBLE: c_int = 5;
const MPV_FORMAT_FLAG: c_int = 3;
const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;

type TrackList = Vec<(i64, String)>;

#[repr(C)]
struct MpvRenderParam {
    type_: c_int,
    data: *mut c_void,
}

type FnMpvCreate = unsafe extern "C" fn() -> *mut c_void;
type FnMpvInitialize = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnMpvTerminateDestroy = unsafe extern "C" fn(*mut c_void);
type FnMpvSetOptionString = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
type FnMpvCommand = unsafe extern "C" fn(*mut c_void, *const *const c_char) -> c_int;
type FnMpvSetProperty = unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int;
type FnMpvGetProperty = unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int;
type FnMpvGetPropertyString = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char;
type FnMpvFree = unsafe extern "C" fn(*mut c_void);
type FnMpvRenderContextCreate =
    unsafe extern "C" fn(*mut *mut c_void, *mut c_void, *const MpvRenderParam) -> c_int;
type FnMpvRenderContextFree = unsafe extern "C" fn(*mut c_void);
type FnMpvRenderContextRender =
    unsafe extern "C" fn(*mut c_void, *const MpvRenderParam) -> c_int;
type FnMpvRenderContextUpdate = unsafe extern "C" fn(*mut c_void) -> u64;

pub struct MpvState {
    pub position: f64,
    pub duration: f64,
    pub paused: bool,
    pub paused_for_cache: bool,
    pub cache_buffering: i64,
    #[allow(dead_code)]
    pub volume: i64,
    pub active_audio_id: i64,
    pub active_sub_id: i64,
    pub audio_tracks: Vec<(i64, String)>,
    pub sub_tracks: Vec<(i64, String)>,
}

pub struct MpvPlayer {
    _lib: Library,
    mpv: *mut c_void,
    render_ctx: *mut c_void,
    fn_destroy: FnMpvTerminateDestroy,
    fn_render_free: FnMpvRenderContextFree,
    fn_command: FnMpvCommand,
    fn_set_prop: FnMpvSetProperty,
    fn_get_prop: FnMpvGetProperty,
    fn_get_prop_str: FnMpvGetPropertyString,
    fn_free: FnMpvFree,
    fn_render_update: FnMpvRenderContextUpdate,
    fn_render: FnMpvRenderContextRender,
    frame_buf: Mutex<Vec<u8>>,
}

unsafe impl Send for MpvPlayer {}
unsafe impl Sync for MpvPlayer {}

#[derive(Debug, Clone, Default)]
pub struct MpvMediaInfo {
    pub width: i64,
    pub height: i64,
    pub fps: f64,
    pub video_codec: String,
    pub audio_codec: String,
    pub file_format: String,
    pub primaries: String,
    pub gamma: String,
    pub hwdec: String,
    pub video_bitrate: f64,
    pub audio_bitrate: f64,
    pub channels: i64,
    pub samplerate: i64,
    pub cache_sec: f64,
}

impl MpvPlayer {
    pub fn new(root: &Path) -> Result<Arc<Self>, String> {
        let dll_path = root.join("bin").join("libmpv-2.dll");
        if !dll_path.exists() {
            return Err("Не найден bin\\libmpv-2.dll".to_string());
        }

        unsafe {
            let lib = Library::new(&dll_path).map_err(|e| format!("Ошибка загрузки libmpv-2.dll: {e}"))?;

            let fn_create: Symbol<FnMpvCreate> = lib.get(b"mpv_create\0").map_err(|e| e.to_string())?;
            let fn_init: Symbol<FnMpvInitialize> = lib.get(b"mpv_initialize\0").map_err(|e| e.to_string())?;
            let fn_destroy: FnMpvTerminateDestroy = *lib.get(b"mpv_terminate_destroy\0").map_err(|e| e.to_string())?;
            let fn_set_opt: Symbol<FnMpvSetOptionString> = lib.get(b"mpv_set_option_string\0").map_err(|e| e.to_string())?;
            let fn_command: FnMpvCommand = *lib.get(b"mpv_command\0").map_err(|e| e.to_string())?;
            let fn_set_prop: FnMpvSetProperty = *lib.get(b"mpv_set_property\0").map_err(|e| e.to_string())?;
            let fn_get_prop: FnMpvGetProperty = *lib.get(b"mpv_get_property\0").map_err(|e| e.to_string())?;
            let fn_get_prop_str: FnMpvGetPropertyString = *lib.get(b"mpv_get_property_string\0").map_err(|e| e.to_string())?;
            let fn_free: FnMpvFree = *lib.get(b"mpv_free\0").map_err(|e| e.to_string())?;
            let fn_render_create: Symbol<FnMpvRenderContextCreate> =
                lib.get(b"mpv_render_context_create\0").map_err(|e| e.to_string())?;
            let fn_render_free: FnMpvRenderContextFree =
                *lib.get(b"mpv_render_context_free\0").map_err(|e| e.to_string())?;
            let fn_render_update: FnMpvRenderContextUpdate =
                *lib.get(b"mpv_render_context_update\0").map_err(|e| e.to_string())?;
            let fn_render: FnMpvRenderContextRender =
                *lib.get(b"mpv_render_context_render\0").map_err(|e| e.to_string())?;

            let mpv = fn_create();
            if mpv.is_null() {
                return Err("mpv_create вернул null".to_string());
            }

            let set_opt = |k: &str, v: &str| {
                let ck = CString::new(k).unwrap();
                let cv = CString::new(v).unwrap();
                fn_set_opt(mpv, ck.as_ptr(), cv.as_ptr());
            };
            set_opt("vo", "libmpv");
            set_opt("hwdec", "d3d11va-copy,auto-copy");
            set_opt("alang", "rus,ru,eng,en");
            set_opt("slang", "rus,ru");
            set_opt("cache", "yes");
            set_opt("demuxer-max-bytes", "150MiB");
            set_opt("keep-open", "yes");

            if fn_init(mpv) < 0 {
                fn_destroy(mpv);
                return Err("mpv_initialize не удался".to_string());
            }

            let sw_api = CString::new("sw").unwrap();
            let params = [
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_API_TYPE,
                    data: sw_api.as_ptr() as *mut c_void,
                },
                MpvRenderParam {
                    type_: 0,
                    data: std::ptr::null_mut(),
                },
            ];
            let mut render_ctx: *mut c_void = std::ptr::null_mut();
            if fn_render_create(&mut render_ctx, mpv, params.as_ptr()) < 0 || render_ctx.is_null() {
                fn_destroy(mpv);
                return Err("mpv_render_context_create не удался".to_string());
            }

            Ok(Arc::new(Self {
                _lib: lib,
                mpv,
                render_ctx,
                fn_destroy,
                fn_render_free,
                fn_command,
                fn_set_prop,
                fn_get_prop,
                fn_get_prop_str,
                fn_free,
                fn_render_update,
                fn_render,
                frame_buf: Mutex::new(vec![0u8; 1280 * 720 * 4]),
            }))
        }
    }

    pub fn load_url(&self, url: &str) {
        kinolampa_core::logger::log(&format!("mpv load_url: {url}"));
        let cmd = CString::new("loadfile").unwrap();
        let curl = CString::new(url).unwrap();
        let args = [cmd.as_ptr(), curl.as_ptr(), std::ptr::null()];
        unsafe {
            (self.fn_command)(self.mpv, args.as_ptr());
        }
        self.set_paused(false);
    }

    pub fn stop(&self) {
        kinolampa_core::logger::log("mpv stop");
        let cmd = CString::new("stop").unwrap();
        let args = [cmd.as_ptr(), std::ptr::null()];
        unsafe {
            (self.fn_command)(self.mpv, args.as_ptr());
        }
    }

    pub fn toggle_pause(&self) {
        let cmd = CString::new("cycle").unwrap();
        let prop = CString::new("pause").unwrap();
        let args = [cmd.as_ptr(), prop.as_ptr(), std::ptr::null()];
        unsafe {
            (self.fn_command)(self.mpv, args.as_ptr());
        }
    }

    pub fn set_paused(&self, paused: bool) {
        let prop = CString::new("pause").unwrap();
        let mut flag: c_int = if paused { 1 } else { 0 };
        unsafe {
            (self.fn_set_prop)(self.mpv, prop.as_ptr(), MPV_FORMAT_FLAG, &mut flag as *mut c_int as *mut c_void);
        }
    }

    pub fn seek_relative(&self, seconds: f64) {
        let cmd = CString::new("seek").unwrap();
        let sec = CString::new(format!("{seconds:.1}")).unwrap();
        let mode = CString::new("relative").unwrap();
        let args = [cmd.as_ptr(), sec.as_ptr(), mode.as_ptr(), std::ptr::null()];
        unsafe {
            (self.fn_command)(self.mpv, args.as_ptr());
        }
    }

    pub fn seek_absolute(&self, seconds: f64) {
        let cmd = CString::new("seek").unwrap();
        let sec = CString::new(format!("{seconds:.1}")).unwrap();
        let mode = CString::new("absolute").unwrap();
        let args = [cmd.as_ptr(), sec.as_ptr(), mode.as_ptr(), std::ptr::null()];
        unsafe {
            (self.fn_command)(self.mpv, args.as_ptr());
        }
    }

    pub fn set_volume(&self, vol: i64) {
        let prop = CString::new("volume").unwrap();
        let mut v = vol.clamp(0, 150);
        unsafe {
            (self.fn_set_prop)(self.mpv, prop.as_ptr(), MPV_FORMAT_INT64, &mut v as *mut i64 as *mut c_void);
        }
    }

    pub fn set_audio_id(&self, id: i64) {
        let prop = CString::new("aid").unwrap();
        let mut v = id;
        unsafe {
            (self.fn_set_prop)(self.mpv, prop.as_ptr(), MPV_FORMAT_INT64, &mut v as *mut i64 as *mut c_void);
        }
    }

    pub fn set_sub_id(&self, id: i64) {
        let prop = CString::new("sid").unwrap();
        let mut v = id;
        unsafe {
            (self.fn_set_prop)(self.mpv, prop.as_ptr(), MPV_FORMAT_INT64, &mut v as *mut i64 as *mut c_void);
        }
    }

    pub fn render_frame(&self, width: u32, height: u32) -> Option<Vec<u8>> {
        let w = width.clamp(320, 1920) as c_int;
        let h = height.clamp(180, 1080) as c_int;
        let needed = (w * h * 4) as usize;
        let mut buf = self.frame_buf.lock().ok()?;
        if buf.len() != needed {
            buf.resize(needed, 0);
        }

        unsafe {
            let flags = (self.fn_render_update)(self.render_ctx);
            if flags & 1 == 0 {
                return None;
            }
            let mut size: [c_int; 2] = [w, h];
            let mut stride: usize = (w * 4) as usize;
            let fmt = CString::new("rgba").unwrap();
            let params = [
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_SW_SIZE,
                    data: size.as_mut_ptr() as *mut c_void,
                },
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_SW_FORMAT,
                    data: fmt.as_ptr() as *mut c_void,
                },
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_SW_STRIDE,
                    data: &mut stride as *mut usize as *mut c_void,
                },
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_SW_POINTER,
                    data: buf.as_mut_ptr() as *mut c_void,
                },
                MpvRenderParam {
                    type_: 0,
                    data: std::ptr::null_mut(),
                },
            ];
            if (self.fn_render)(self.render_ctx, params.as_ptr()) >= 0 {
                return Some(buf.clone());
            }
        }
        None
    }

    pub fn get_state(&self) -> MpvState {
        let mut pos: c_double = 0.0;
        let mut dur: c_double = 0.0;
        let mut paused: c_int = 0;
        let mut paused_cache: c_int = 0;
        let mut cache_buf: i64 = 100;
        let mut vol: i64 = 100;
        let mut aid: i64 = 0;
        let mut sid: i64 = 0;

        unsafe {
            let p_pos = CString::new("time-pos").unwrap();
            let p_dur = CString::new("duration").unwrap();
            let p_pause = CString::new("pause").unwrap();
            let p_pcache = CString::new("paused-for-cache").unwrap();
            let p_cbuf = CString::new("cache-buffering-state").unwrap();
            let p_vol = CString::new("volume").unwrap();
            let p_aid = CString::new("aid").unwrap();
            let p_sid = CString::new("sid").unwrap();
            (self.fn_get_prop)(self.mpv, p_pos.as_ptr(), MPV_FORMAT_DOUBLE, &mut pos as *mut f64 as *mut c_void);
            (self.fn_get_prop)(self.mpv, p_dur.as_ptr(), MPV_FORMAT_DOUBLE, &mut dur as *mut f64 as *mut c_void);
            (self.fn_get_prop)(self.mpv, p_pause.as_ptr(), MPV_FORMAT_FLAG, &mut paused as *mut c_int as *mut c_void);
            (self.fn_get_prop)(self.mpv, p_pcache.as_ptr(), MPV_FORMAT_FLAG, &mut paused_cache as *mut c_int as *mut c_void);
            (self.fn_get_prop)(self.mpv, p_cbuf.as_ptr(), MPV_FORMAT_INT64, &mut cache_buf as *mut i64 as *mut c_void);
            (self.fn_get_prop)(self.mpv, p_vol.as_ptr(), MPV_FORMAT_INT64, &mut vol as *mut i64 as *mut c_void);
            (self.fn_get_prop)(self.mpv, p_aid.as_ptr(), MPV_FORMAT_INT64, &mut aid as *mut i64 as *mut c_void);
            (self.fn_get_prop)(self.mpv, p_sid.as_ptr(), MPV_FORMAT_INT64, &mut sid as *mut i64 as *mut c_void);
        }

        let (audio_tracks, sub_tracks) = self.get_tracks();
        MpvState {
            position: if pos.is_finite() { pos.max(0.0) } else { 0.0 },
            duration: if dur.is_finite() { dur.max(0.0) } else { 0.0 },
            paused: paused != 0,
            paused_for_cache: paused_cache != 0,
            cache_buffering: cache_buf.clamp(0, 100),
            volume: vol,
            active_audio_id: aid,
            active_sub_id: sid,
            audio_tracks,
            sub_tracks,
        }
    }

    fn get_str_prop(&self, name: &str) -> String {
        unsafe {
            let Ok(p) = CString::new(name) else { return String::new() };
            let ptr = (self.fn_get_prop_str)(self.mpv, p.as_ptr());
            if ptr.is_null() {
                return String::new();
            }
            let s = CStr::from_ptr(ptr).to_string_lossy().into_owned();
            (self.fn_free)(ptr as *mut c_void);
            s
        }
    }

    pub fn get_media_info(&self) -> MpvMediaInfo {
        let mut info = MpvMediaInfo::default();
        let mut vbr: c_double = 0.0;
        let mut abr: c_double = 0.0;
        let mut fps: c_double = 0.0;
        let mut cache_sec: c_double = 0.0;
        unsafe {
            let p_w = CString::new("video-params/w").unwrap();
            let p_h = CString::new("video-params/h").unwrap();
            let p_fps = CString::new("container-fps").unwrap();
            let p_vbr = CString::new("video-bitrate").unwrap();
            let p_abr = CString::new("audio-bitrate").unwrap();
            let p_ch = CString::new("audio-params/channel-count").unwrap();
            let p_sr = CString::new("audio-params/samplerate").unwrap();
            let p_cs = CString::new("demuxer-cache-duration").unwrap();
            (self.fn_get_prop)(self.mpv, p_w.as_ptr(), MPV_FORMAT_INT64, &mut info.width as *mut i64 as *mut c_void);
            (self.fn_get_prop)(self.mpv, p_h.as_ptr(), MPV_FORMAT_INT64, &mut info.height as *mut i64 as *mut c_void);
            (self.fn_get_prop)(self.mpv, p_fps.as_ptr(), MPV_FORMAT_DOUBLE, &mut fps as *mut f64 as *mut c_void);
            (self.fn_get_prop)(self.mpv, p_vbr.as_ptr(), MPV_FORMAT_DOUBLE, &mut vbr as *mut f64 as *mut c_void);
            (self.fn_get_prop)(self.mpv, p_abr.as_ptr(), MPV_FORMAT_DOUBLE, &mut abr as *mut f64 as *mut c_void);
            (self.fn_get_prop)(self.mpv, p_ch.as_ptr(), MPV_FORMAT_INT64, &mut info.channels as *mut i64 as *mut c_void);
            (self.fn_get_prop)(self.mpv, p_sr.as_ptr(), MPV_FORMAT_INT64, &mut info.samplerate as *mut i64 as *mut c_void);
            (self.fn_get_prop)(self.mpv, p_cs.as_ptr(), MPV_FORMAT_DOUBLE, &mut cache_sec as *mut f64 as *mut c_void);
        }
        info.fps = if fps.is_finite() { fps } else { 0.0 };
        info.video_bitrate = if vbr.is_finite() { vbr.max(0.0) } else { 0.0 };
        info.audio_bitrate = if abr.is_finite() { abr.max(0.0) } else { 0.0 };
        info.cache_sec = if cache_sec.is_finite() { cache_sec.max(0.0) } else { 0.0 };
        info.video_codec = self.get_str_prop("video-codec");
        info.audio_codec = self.get_str_prop("audio-codec-name");
        info.file_format = self.get_str_prop("file-format");
        info.primaries = self.get_str_prop("video-params/primaries");
        info.gamma = self.get_str_prop("video-params/gamma");
        info.hwdec = self.get_str_prop("hwdec-current");
        info
    }

    fn get_tracks(&self) -> (TrackList, TrackList) {
        let mut audio = Vec::new();
        let mut subs = Vec::new();
        unsafe {
            let prop = CString::new("track-list").unwrap();
            let ptr = (self.fn_get_prop_str)(self.mpv, prop.as_ptr());
            if ptr.is_null() {
                return (audio, subs);
            }
            if let Ok(json_str) = CStr::from_ptr(ptr).to_str() {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str) {
                    if let Some(arr) = val.as_array() {
                        for t in arr {
                            let ttype = t.get("type").and_then(|x| x.as_str()).unwrap_or("");
                            let id = t.get("id").and_then(|x| x.as_i64()).unwrap_or(0);
                            let lang = t.get("lang").and_then(|x| x.as_str()).unwrap_or("");
                            let title = t.get("title").and_then(|x| x.as_str()).unwrap_or("");
                            let label = match (lang.is_empty(), title.is_empty()) {
                                (false, false) => format!("{lang} — {title}"),
                                (false, true) => format!("Дорожка {id} ({lang})"),
                                (true, false) => title.to_string(),
                                (true, true) => format!("Дорожка {id}"),
                            };
                            if ttype == "audio" {
                                audio.push((id, label));
                            } else if ttype == "sub" {
                                subs.push((id, label));
                            }
                        }
                    }
                }
            }
            (self.fn_free)(ptr as *mut c_void);
        }
        (audio, subs)
    }
}

impl Drop for MpvPlayer {
    fn drop(&mut self) {
        unsafe {
            (self.fn_render_free)(self.render_ctx);
            (self.fn_destroy)(self.mpv);
        }
    }
}

pub fn launch_external_vlc(vlc_path: &str, stream_url: &str, title: &str) -> Result<(), String> {
    kinolampa_core::logger::log(&format!("Launching external VLC ({vlc_path}) for: {title}"));
    if !Path::new(vlc_path).exists() {
        return Err(format!("VLC не найден по пути: {vlc_path}"));
    }
    Command::new(vlc_path)
        .arg(stream_url)
        .arg(format!("--meta-title={title}"))
        .spawn()
        .map_err(|e| format!("Не удалось запустить VLC: {e}"))?;
    Ok(())
}
