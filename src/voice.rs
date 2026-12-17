use reqwest::Client;
use serde_json::Value;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const VOSK_ZIP_URL: &str =
    "https://github.com/alphacep/vosk-api/releases/download/v0.3.45/vosk-win64-0.3.45.zip";
const VOSK_MODEL_URL: &str =
    "https://alphacephei.com/vosk/models/vosk-model-small-ru-0.22.zip";

pub fn vosk_dir(root: &Path) -> PathBuf {
    root.join("bin").join("vosk")
}

pub fn vosk_dll_path(root: &Path) -> PathBuf {
    vosk_dir(root).join("libvosk.dll")
}

pub fn vosk_model_dir(root: &Path) -> PathBuf {
    vosk_dir(root).join("model")
}

pub fn is_vosk_ready(root: &Path) -> bool {
    vosk_dll_path(root).exists() && vosk_model_dir(root).join("conf").exists()
}

pub async fn ensure_vosk_installed<F>(
    client: &Client,
    root: &Path,
    mut on_status: F,
) -> Result<(), String>
where
    F: FnMut(&str),
{
    let vdir = vosk_dir(root);
    std::fs::create_dir_all(&vdir).map_err(|e| e.to_string())?;

    if !vosk_dll_path(root).exists() {
        on_status("Скачивание движка Vosk (~15 МБ)...");
        let bytes = client
            .get(VOSK_ZIP_URL)
            .timeout(Duration::from_secs(120))
            .send()
            .await
            .map_err(|e| format!("Ошибка скачивания Vosk: {e}"))?
            .bytes()
            .await
            .map_err(|e| format!("Ошибка чтения Vosk: {e}"))?;

        let archive = vdir.join("vosk-win64.zip");
        std::fs::write(&archive, &bytes).map_err(|e| e.to_string())?;

        on_status("Распаковка Vosk...");
        let mut cmd = Command::new("tar");
        cmd.args([
            "-xf",
            &archive.to_string_lossy(),
            "-C",
            &vdir.to_string_lossy(),
            "--strip-components=1",
        ]);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        let status = cmd.status().map_err(|e| format!("Ошибка tar: {e}"))?;
        let _ = std::fs::remove_file(&archive);

        if !status.success() || !vosk_dll_path(root).exists() {
            return Err("Не удалось распаковать libvosk.dll".to_string());
        }
    }

    let mdir = vosk_model_dir(root);
    if !mdir.join("conf").exists() {
        std::fs::create_dir_all(&mdir).map_err(|e| e.to_string())?;
        on_status("Скачивание русской модели речи (~45 МБ)...");
        let bytes = client
            .get(VOSK_MODEL_URL)
            .timeout(Duration::from_secs(180))
            .send()
            .await
            .map_err(|e| format!("Ошибка скачивания модели Vosk: {e}"))?
            .bytes()
            .await
            .map_err(|e| format!("Ошибка чтения модели Vosk: {e}"))?;

        let archive = vdir.join("vosk-model-ru.zip");
        std::fs::write(&archive, &bytes).map_err(|e| e.to_string())?;

        on_status("Распаковка модели речи...");
        let mut cmd = Command::new("tar");
        cmd.args([
            "-xf",
            &archive.to_string_lossy(),
            "-C",
            &mdir.to_string_lossy(),
            "--strip-components=1",
        ]);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        let status = cmd.status().map_err(|e| format!("Ошибка tar: {e}"))?;
        let _ = std::fs::remove_file(&archive);

        if !status.success() || !mdir.join("conf").exists() {
            return Err("Не удалось распаковать модель Vosk".to_string());
        }
    }

    Ok(())
}

struct VoskEngine {
    _lib: libloading::Library,
    model: *mut c_void,
    fn_rec_new: unsafe extern "C" fn(*mut c_void, f32) -> *mut c_void,
    fn_rec_free: unsafe extern "C" fn(*mut c_void),
    fn_accept: unsafe extern "C" fn(*mut c_void, *const c_char, c_int) -> c_int,
    fn_result: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    fn_partial: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    fn_final: unsafe extern "C" fn(*mut c_void) -> *const c_char,
}

unsafe impl Send for VoskEngine {}
unsafe impl Sync for VoskEngine {}

static VOSK_ENGINE: OnceLock<Mutex<Option<VoskEngine>>> = OnceLock::new();

#[cfg(windows)]
fn set_dll_dir(dir: Option<&Path>) {
    if let Ok(k32) = unsafe { libloading::Library::new("kernel32.dll") } {
        type SetDllDirW = unsafe extern "system" fn(*const u16) -> i32;
        if let Ok(func) = unsafe { k32.get::<SetDllDirW>(b"SetDllDirectoryW\0") } {
            match dir {
                Some(p) => {
                    let wide: Vec<u16> = p
                        .as_os_str()
                        .to_string_lossy()
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .collect();
                    unsafe { func(wide.as_ptr()) };
                }
                None => {
                    unsafe { func(std::ptr::null()) };
                }
            }
        }
    }
}

fn load_engine(root: &Path) -> Result<(), String> {
    let cell = VOSK_ENGINE.get_or_init(|| Mutex::new(None));
    let mut guard = cell.lock().unwrap();
    if guard.is_some() {
        return Ok(());
    }

    let vdir = vosk_dir(root);
    let dll = vosk_dll_path(root);
    let model_dir = vosk_model_dir(root);

    #[cfg(windows)]
    set_dll_dir(Some(&vdir));
    let lib_res = unsafe { libloading::Library::new(&dll) };
    #[cfg(windows)]
    set_dll_dir(None);

    let lib = lib_res.map_err(|e| format!("Не удалось загрузить libvosk.dll: {e}"))?;

    unsafe {
        type SetLogFn = unsafe extern "C" fn(c_int);
        type ModelNewFn = unsafe extern "C" fn(*const c_char) -> *mut c_void;
        type RecNewFn = unsafe extern "C" fn(*mut c_void, f32) -> *mut c_void;
        type RecFreeFn = unsafe extern "C" fn(*mut c_void);
        type AcceptFn = unsafe extern "C" fn(*mut c_void, *const c_char, c_int) -> c_int;
        type ResFn = unsafe extern "C" fn(*mut c_void) -> *const c_char;

        if let Ok(set_log) = lib.get::<SetLogFn>(b"vosk_set_log_level\0") {
            set_log(-1);
        }
        let fn_model_new: ModelNewFn = *lib
            .get(b"vosk_model_new\0")
            .map_err(|e| format!("vosk_model_new: {e}"))?;
        let fn_rec_new: RecNewFn = *lib
            .get(b"vosk_recognizer_new\0")
            .map_err(|e| format!("vosk_recognizer_new: {e}"))?;
        let fn_rec_free: RecFreeFn = *lib
            .get(b"vosk_recognizer_free\0")
            .map_err(|e| format!("vosk_recognizer_free: {e}"))?;
        let fn_accept: AcceptFn = *lib
            .get(b"vosk_recognizer_accept_waveform\0")
            .map_err(|e| format!("vosk_recognizer_accept_waveform: {e}"))?;
        let fn_result: ResFn = *lib
            .get(b"vosk_recognizer_result\0")
            .map_err(|e| format!("vosk_recognizer_result: {e}"))?;
        let fn_partial: ResFn = *lib
            .get(b"vosk_recognizer_partial_result\0")
            .map_err(|e| format!("vosk_recognizer_partial_result: {e}"))?;
        let fn_final: ResFn = *lib
            .get(b"vosk_recognizer_final_result\0")
            .map_err(|e| format!("vosk_recognizer_final_result: {e}"))?;

        let c_model_path =
            CString::new(model_dir.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let model = fn_model_new(c_model_path.as_ptr());
        if model.is_null() {
            return Err("Не удалось инициализировать модель Vosk".to_string());
        }

        *guard = Some(VoskEngine {
            _lib: lib,
            model,
            fn_rec_new,
            fn_rec_free,
            fn_accept,
            fn_result,
            fn_partial,
            fn_final,
        });
    }
    Ok(())
}

#[cfg(windows)]
#[repr(C)]
struct WaveFormatEx {
    w_format_tag: u16,
    n_channels: u16,
    n_samples_per_sec: u32,
    n_avg_bytes_per_sec: u32,
    n_block_align: u16,
    w_bits_per_sample: u16,
    cb_size: u16,
}

#[cfg(windows)]
#[repr(C)]
struct WaveHdr {
    lp_data: *mut u8,
    dw_buffer_length: u32,
    dw_bytes_recorded: u32,
    dw_user: usize,
    dw_flags: u32,
    dw_loops: u32,
    lp_next: *mut WaveHdr,
    reserved: usize,
}

#[cfg(windows)]
pub fn listen_and_recognize<F>(
    root: &Path,
    cancel: Arc<AtomicBool>,
    mut on_partial: F,
) -> Result<String, String>
where
    F: FnMut(&str),
{
    load_engine(root)?;
    let cell = VOSK_ENGINE.get().unwrap();
    let guard = cell.lock().unwrap();
    let eng = guard.as_ref().ok_or("Vosk не инициализирован")?;

    let winmm = unsafe { libloading::Library::new("winmm.dll") }
        .map_err(|e| format!("winmm.dll: {e}"))?;

    type WaveInOpenFn =
        unsafe extern "system" fn(*mut isize, u32, *const WaveFormatEx, usize, usize, u32) -> u32;
    type WaveInPrepFn = unsafe extern "system" fn(isize, *mut WaveHdr, u32) -> u32;
    type WaveInStartFn = unsafe extern "system" fn(isize) -> u32;
    type WaveInResetFn = unsafe extern "system" fn(isize) -> u32;
    type WaveInCloseFn = unsafe extern "system" fn(isize) -> u32;

    let (w_open, w_prep, w_unprep, w_add, w_start, w_stop, w_reset, w_close) = unsafe {
        (
            *winmm.get::<WaveInOpenFn>(b"waveInOpen\0").map_err(|e| e.to_string())?,
            *winmm.get::<WaveInPrepFn>(b"waveInPrepareHeader\0").map_err(|e| e.to_string())?,
            *winmm.get::<WaveInPrepFn>(b"waveInUnprepareHeader\0").map_err(|e| e.to_string())?,
            *winmm.get::<WaveInPrepFn>(b"waveInAddBuffer\0").map_err(|e| e.to_string())?,
            *winmm.get::<WaveInStartFn>(b"waveInStart\0").map_err(|e| e.to_string())?,
            *winmm.get::<WaveInStartFn>(b"waveInStop\0").map_err(|e| e.to_string())?,
            *winmm.get::<WaveInResetFn>(b"waveInReset\0").map_err(|e| e.to_string())?,
            *winmm.get::<WaveInCloseFn>(b"waveInClose\0").map_err(|e| e.to_string())?,
        )
    };

    const SAMPLE_RATE: u32 = 16000;
    const CHUNK_BYTES: usize = 3200; // 100ms of 16kHz 16-bit mono
    const NUM_BUFS: usize = 4;
    const WAVE_MAPPER: u32 = 0xFFFF_FFFF;
    const WHDR_DONE: u32 = 0x0000_0001;

    let fmt = WaveFormatEx {
        w_format_tag: 1, // PCM
        n_channels: 1,
        n_samples_per_sec: SAMPLE_RATE,
        n_avg_bytes_per_sec: SAMPLE_RATE * 2,
        n_block_align: 2,
        w_bits_per_sample: 16,
        cb_size: 0,
    };

    let mut hwi: isize = 0;
    let rc = unsafe { w_open(&mut hwi, WAVE_MAPPER, &fmt, 0, 0, 0) };
    if rc != 0 {
        return Err(format!("Микрофон недоступен (код {rc})"));
    }

    let rec = unsafe { (eng.fn_rec_new)(eng.model, SAMPLE_RATE as f32) };
    if rec.is_null() {
        unsafe { w_close(hwi) };
        return Err("Не удалось создать распознаватель Vosk".to_string());
    }

    let hdr_size = std::mem::size_of::<WaveHdr>() as u32;
    let mut bufs: Vec<Vec<u8>> = (0..NUM_BUFS).map(|_| vec![0u8; CHUNK_BYTES]).collect();
    let mut hdrs: Vec<WaveHdr> = bufs
        .iter_mut()
        .map(|b| WaveHdr {
            lp_data: b.as_mut_ptr(),
            dw_buffer_length: CHUNK_BYTES as u32,
            dw_bytes_recorded: 0,
            dw_user: 0,
            dw_flags: 0,
            dw_loops: 0,
            lp_next: std::ptr::null_mut(),
            reserved: 0,
        })
        .collect();

    for h in hdrs.iter_mut() {
        unsafe {
            w_prep(hwi, h as *mut WaveHdr, hdr_size);
            w_add(hwi, h as *mut WaveHdr, hdr_size);
        }
    }

    unsafe { w_start(hwi) };

    let started = Instant::now();
    let mut last_voice = Instant::now();
    let mut heard_speech = false;
    let mut last_partial = String::new();
    let mut final_parts: Vec<String> = Vec::new();
    let mut idx = 0usize;

    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if started.elapsed() > Duration::from_secs(12) {
            break;
        }
        if !heard_speech && started.elapsed() > Duration::from_secs(6) {
            break;
        }
        if heard_speech && last_voice.elapsed() > Duration::from_millis(1200) {
            break;
        }

        let h = &mut hdrs[idx];
        if (h.dw_flags & WHDR_DONE) != 0 {
            let len = h.dw_bytes_recorded as usize;
            if len > 0 {
                let slice = &bufs[idx][..len];
                // Check peak amplitude for VAD
                let mut peak: i32 = 0;
                for pair in slice.as_chunks::<2>().0 {
                    let s = i16::from_le_bytes([pair[0], pair[1]]) as i32;
                    let a = s.abs();
                    if a > peak {
                        peak = a;
                    }
                }
                if peak > 420 {
                    last_voice = Instant::now();
                    heard_speech = true;
                }

                let accepted = unsafe {
                    (eng.fn_accept)(rec, slice.as_ptr() as *const c_char, len as c_int)
                };
                if accepted != 0 {
                    let ptr = unsafe { (eng.fn_result)(rec) };
                    if !ptr.is_null() {
                        if let Ok(s) = unsafe { CStr::from_ptr(ptr) }.to_str() {
                            if let Ok(v) = serde_json::from_str::<Value>(s) {
                                let t = v.get("text").and_then(|x| x.as_str()).unwrap_or("").trim();
                                if !t.is_empty() {
                                    final_parts.push(t.to_string());
                                    let joined = final_parts.join(" ");
                                    on_partial(&joined);
                                }
                            }
                        }
                    }
                } else {
                    let ptr = unsafe { (eng.fn_partial)(rec) };
                    if !ptr.is_null() {
                        if let Ok(s) = unsafe { CStr::from_ptr(ptr) }.to_str() {
                            if let Ok(v) = serde_json::from_str::<Value>(s) {
                                let part = v.get("partial").and_then(|x| x.as_str()).unwrap_or("").trim();
                                if !part.is_empty() {
                                    heard_speech = true;
                                    last_voice = Instant::now();
                                    if part != last_partial {
                                        last_partial = part.to_string();
                                        on_partial(part);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            h.dw_flags &= !WHDR_DONE;
            h.dw_bytes_recorded = 0;
            unsafe { w_add(hwi, h as *mut WaveHdr, hdr_size) };
            idx = (idx + 1) % NUM_BUFS;
        } else {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    unsafe {
        w_stop(hwi);
        w_reset(hwi);
        for h in hdrs.iter_mut() {
            w_unprep(hwi, h as *mut WaveHdr, hdr_size);
        }
        w_close(hwi);
    }

    let fin_ptr = unsafe { (eng.fn_final)(rec) };
    if !fin_ptr.is_null() {
        if let Ok(s) = unsafe { CStr::from_ptr(fin_ptr) }.to_str() {
            if let Ok(v) = serde_json::from_str::<Value>(s) {
                let t = v.get("text").and_then(|x| x.as_str()).unwrap_or("").trim();
                if !t.is_empty() {
                    final_parts.push(t.to_string());
                }
            }
        }
    }
    unsafe { (eng.fn_rec_free)(rec) };

    let text = final_parts.join(" ").trim().to_string();
    if text.is_empty() && !last_partial.is_empty() {
        Ok(last_partial)
    } else {
        Ok(text)
    }
}

#[cfg(not(windows))]
pub fn listen_and_recognize<F>(
    _root: &Path,
    _cancel: Arc<AtomicBool>,
    _on_partial: F,
) -> Result<String, String>
where
    F: FnMut(&str),
{
    Err("Голосовой поиск поддерживается только на Windows".to_string())
}
