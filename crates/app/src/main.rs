#![windows_subsystem = "windows"]

mod engine;
mod settings;

use engine::{
    apply_update_and_relaunch, build_ytdlp_args, download_app_update, ensure_tools_extracted,
    fetch_latest_app_release, kill_process_tree, now_timestamp, open_path, open_url,
    read_clipboard_text, read_ffmpeg_version, read_lines_lossy, read_ytdlp_version, ToolPaths,
};
use serde_json::{json, Value};
use settings::{
    is_version_newer, load_history, load_settings, save_history, save_settings,
    set_start_with_windows, AppSettings, HistoryItem, APP_VERSION,
};
use std::io::BufReader;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};
use tao::{
    dpi::LogicalSize,
    event::{Event, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    platform::windows::WindowExtWindows,
    window::{Icon, WindowBuilder},
};
use wry::{http::Response, WebViewBuilder};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const APP_HTML: &str = include_str!("../../../ui/app.html");
const APP_CSS: &str = include_str!("../../../ui/app.css");
const APP_JS: &str = include_str!("../../../ui/app.js");
const QR_PNG: &[u8] = include_bytes!("../../../assets/qr_code.png");
const ICON_ICO: &[u8] = include_bytes!("../../../assets/icon.ico");

#[link(name = "dwmapi")]
extern "system" {
    fn DwmSetWindowAttribute(
        hwnd: isize,
        dw_attribute: u32,
        pv_attribute: *const std::ffi::c_void,
        cb_attribute: u32,
    ) -> i32;
}

fn set_window_dark_titlebar(hwnd: isize, dark: bool) {
    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    let val: i32 = if dark { 1 } else { 0 };
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&val as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        );
    }
}

fn system_prefers_dark() -> bool {
    use winreg::enums::*;
    use winreg::RegKey;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    hkcu.open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize")
        .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme"))
        .map(|v| v == 0)
        .unwrap_or(true)
}

fn load_window_icon() -> Option<Icon> {
    // Parse standard 32x32 or largest entry via embedded ICO? Fallback gracefully if unsupported.
    let _ = ICON_ICO;
    None
}

#[derive(Debug)]
enum UserEvent {
    JsDispatch(Value),
    IpcMessage(String),
    Exit,
}

struct AppState {
    settings: AppSettings,
    history: Vec<HistoryItem>,
    active_pid: Arc<AtomicU32>,
    cancelled: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
    job_id: Arc<AtomicU64>,
    hwnd: isize,
}

fn send_js(proxy: &EventLoopProxy<UserEvent>, payload: Value) {
    let _ = proxy.send_event(UserEvent::JsDispatch(payload));
}

fn debug_log(msg: &str) {
    let dir = settings::app_data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("last_run.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        use std::io::Write;
        let _ = writeln!(f, "{msg}");
    }
}

fn main() {
    let _ = std::fs::create_dir_all(settings::app_data_dir());
    let _ = std::fs::write(settings::app_data_dir().join("last_run.log"), format!("FortyFetch v{APP_VERSION} started\n"));
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let loaded_settings = load_settings();
    let loaded_history = load_history();

    let window = WindowBuilder::new()
        .with_title("FortyFetch")
        .with_inner_size(LogicalSize::new(1080.0, 740.0))
        .with_min_inner_size(LogicalSize::new(820.0, 600.0))
        .with_window_icon(load_window_icon())
        .build(&event_loop)
        .expect("Failed to create application window");

    let hwnd = window.hwnd() as isize;
    let dark_init = match loaded_settings.theme.as_str() {
        "light" => false,
        "system" => system_prefers_dark(),
        _ => true,
    };
    set_window_dark_titlebar(hwnd, dark_init);

    let ipc_proxy = proxy.clone();
    let webview = WebViewBuilder::new()
        .with_custom_protocol("fortyfetch".into(), |_id, req| {
            let path = req.uri().path();
            let (mime, body): (&str, Vec<u8>) = match path {
                "/" | "/index.html" | "/app.html" => {
                    ("text/html; charset=utf-8", APP_HTML.as_bytes().to_vec())
                }
                "/app.css" => ("text/css; charset=utf-8", APP_CSS.as_bytes().to_vec()),
                "/app.js" => (
                    "application/javascript; charset=utf-8",
                    APP_JS.as_bytes().to_vec(),
                ),
                "/qr_code.png" => ("image/png", QR_PNG.to_vec()),
                _ => ("text/plain", b"Not found".to_vec()),
            };
            Response::builder()
                .header("Content-Type", mime)
                .body(body.into())
                .unwrap()
        })
        .with_url("http://fortyfetch.localhost/index.html")
        .with_ipc_handler(move |req| {
            let _ = ipc_proxy.send_event(UserEvent::IpcMessage(req.body().to_string()));
        })
        .build(&window)
        .expect("Failed to initialize WebView2. Ensure Microsoft Edge WebView2 Runtime is installed.");

    let state = Arc::new(Mutex::new(AppState {
        settings: loaded_settings,
        history: loaded_history,
        active_pid: Arc::new(AtomicU32::new(0)),
        cancelled: Arc::new(AtomicBool::new(false)),
        busy: Arc::new(AtomicBool::new(false)),
        job_id: Arc::new(AtomicU64::new(0)),
        hwnd,
    }));

    let state_for_loop = Arc::clone(&state);
    let proxy_for_loop = proxy.clone();

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::NewEvents(StartCause::Init) => {}
            Event::UserEvent(UserEvent::JsDispatch(val)) => {
                if let Ok(json_str) = serde_json::to_string(&val) {
                    let script = format!("window.__ffDispatch && window.__ffDispatch({json_str});");
                    if let Err(e) = webview.evaluate_script(&script) {
                        debug_log(&format!("evaluate_script error: {e}"));
                    }
                }
            }
            Event::UserEvent(UserEvent::IpcMessage(raw)) => {
                let preview: String = raw.chars().take(300).collect();
                debug_log(&format!("IPC recv: {preview}"));
                if let Ok(msg) = serde_json::from_str::<Value>(&raw) {
                    handle_ipc(msg, &state_for_loop, &proxy_for_loop);
                } else {
                    debug_log("IPC JSON parse failed");
                }
            }
            Event::UserEvent(UserEvent::Exit) => {
                *control_flow = ControlFlow::Exit;
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                let pid = state_for_loop
                    .lock()
                    .map(|s| s.active_pid.load(Ordering::SeqCst))
                    .unwrap_or(0);
                if pid != 0 {
                    kill_process_tree(pid);
                }
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
}

fn handle_ipc(msg: Value, state: &Arc<Mutex<AppState>>, proxy: &EventLoopProxy<UserEvent>) {
    let cmd = msg.get("cmd").and_then(|v| v.as_str()).unwrap_or("");
    match cmd {
        "js_error" => {
            debug_log(&format!("JS ERROR: {msg}"));
        }
        "ready" => {
            let (settings, history) = {
                let s = state.lock().unwrap();
                (s.settings.clone(), s.history.clone())
            };
            let existing = ToolPaths::resolve();
            let ready_now = existing.ready();
            send_js(
                proxy,
                json!({
                    "type": "init",
                    "app_version": APP_VERSION,
                    "settings": settings,
                    "history": history,
                    "engine_ready": ready_now,
                    "ytdlp_version": if ready_now { "..." } else { "extracting" },
                    "ffmpeg_version": if ready_now { "..." } else { "extracting" },
                }),
            );

            let p = proxy.clone();
            thread::spawn(move || {
                send_js(
                    &p,
                    json!({
                        "type": "engine_status",
                        "state": "busy",
                        "label": if ready_now { "Checking engine" } else { "Extracting tools" }
                    }),
                );
                match ensure_tools_extracted() {
                    Ok(paths) => {
                        let yv = read_ytdlp_version(&paths);
                        let fv = read_ffmpeg_version(&paths);
                        send_js(
                            &p,
                            json!({
                                "type": "engine_status",
                                "state": "ok",
                                "label": "Ready",
                                "ytdlp_version": yv,
                                "ffmpeg_version": fv,
                            }),
                        );
                    }
                    Err(err) => {
                        send_js(
                            &p,
                            json!({
                                "type": "engine_status",
                                "state": "err",
                                "label": "Tools error",
                            }),
                        );
                        send_js(
                            &p,
                            json!({
                                "type": "toast",
                                "kind": "error",
                                "message": err
                            }),
                        );
                    }
                }
            });
        }
        "update_setting" => {
            let key = msg.get("key").and_then(|v| v.as_str()).unwrap_or("");
            let val = msg.get("value").cloned().unwrap_or(Value::Null);
            let mut s = state.lock().unwrap();
            match key {
                "theme" => {
                    if let Some(t) = val.as_str() {
                        s.settings.theme = t.to_string();
                        let dark = match t {
                            "light" => false,
                            "system" => system_prefers_dark(),
                            _ => true,
                        };
                        set_window_dark_titlebar(s.hwnd, dark);
                    }
                }
                "default_quality" => {
                    if let Some(q) = val.as_str() {
                        s.settings.default_quality = q.to_string();
                    }
                }
                "download_subtitles" => {
                    if let Some(b) = val.as_bool() {
                        s.settings.download_subtitles = b;
                    }
                }
                "embed_thumbnail" => {
                    if let Some(b) = val.as_bool() {
                        s.settings.embed_thumbnail = b;
                    }
                }
                "embed_metadata" => {
                    if let Some(b) = val.as_bool() {
                        s.settings.embed_metadata = b;
                    }
                }
                "max_connections" => {
                    if let Some(c) = val.as_str() {
                        s.settings.max_connections = c.to_string();
                    }
                }
                "start_with_windows" => {
                    if let Some(b) = val.as_bool() {
                        match set_start_with_windows(b) {
                            Ok(()) => s.settings.start_with_windows = b,
                            Err(e) => {
                                send_js(
                                    proxy,
                                    json!({ "type": "toast", "kind": "error", "message": e }),
                                );
                            }
                        }
                    }
                }
                _ => {}
            }
            save_settings(&s.settings);
        }
        "pick_folder" => {
            let current = state.lock().unwrap().settings.save_path.clone();
            let p = proxy.clone();
            let st = Arc::clone(state);
            thread::spawn(move || {
                let mut dialog = rfd::FileDialog::new();
                if !current.is_empty() && std::path::Path::new(&current).exists() {
                    dialog = dialog.set_directory(&current);
                }
                if let Some(folder) = dialog.pick_folder() {
                    let path_str = folder.to_string_lossy().to_string();
                    {
                        let mut s = st.lock().unwrap();
                        s.settings.save_path = path_str.clone();
                        save_settings(&s.settings);
                    }
                    send_js(&p, json!({ "type": "folder_selected", "path": path_str }));
                }
            });
        }
        "read_clipboard" => {
            let p = proxy.clone();
            thread::spawn(move || {
                let text = read_clipboard_text();
                send_js(&p, json!({ "type": "clipboard", "text": text }));
            });
        }
        "open_folder" => {
            if let Some(path) = msg.get("path").and_then(|v| v.as_str()) {
                if std::path::Path::new(path).exists() {
                    open_path(path);
                } else {
                    send_js(
                        proxy,
                        json!({ "type": "toast", "kind": "error", "message": "Folder does not exist" }),
                    );
                }
            }
        }
        "open_tools_folder" => {
            let paths = ToolPaths::resolve();
            let _ = std::fs::create_dir_all(&paths.dir);
            open_path(&paths.dir.to_string_lossy());
        }
        "open_url" => {
            if let Some(url) = msg.get("url").and_then(|v| v.as_str()) {
                open_url(url);
            }
        }
        "clear_history" => {
            let mut s = state.lock().unwrap();
            s.history.clear();
            save_history(&s.history);
            send_js(proxy, json!({ "type": "history_updated", "history": [] }));
        }
        "cancel_download" => {
            let (cancelled, active_pid) = {
                let s = state.lock().unwrap();
                (Arc::clone(&s.cancelled), Arc::clone(&s.active_pid))
            };
            cancelled.store(true, Ordering::SeqCst);
            send_js(
                proxy,
                json!({
                    "type": "progress",
                    "percent": 0,
                    "status": "Cancelling...",
                    "metrics": "Stopping",
                    "meta": "Stopping active download"
                }),
            );
            let pid = active_pid.swap(0, Ordering::SeqCst);
            if pid != 0 {
                thread::spawn(move || {
                    kill_process_tree(pid);
                });
            }
        }
        "start_download" => {
            let url = msg
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let quality = msg
                .get("quality")
                .and_then(|v| v.as_str())
                .unwrap_or("1080p 60fps")
                .to_string();
            let save_path_req = msg
                .get("save_path")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();

            let (settings, active_pid, cancelled, busy, job_id_arc) = {
                let s = state.lock().unwrap();
                (
                    s.settings.clone(),
                    Arc::clone(&s.active_pid),
                    Arc::clone(&s.cancelled),
                    Arc::clone(&s.busy),
                    Arc::clone(&s.job_id),
                )
            };

            if busy.swap(true, Ordering::SeqCst) {
                return;
            }
            cancelled.store(false, Ordering::SeqCst);
            let my_job_id = job_id_arc.fetch_add(1, Ordering::SeqCst) + 1;

            let save_path = if save_path_req.is_empty() {
                settings.save_path.clone()
            } else {
                save_path_req
            };

            let st = Arc::clone(state);
            let p = proxy.clone();
            thread::spawn(move || {
                run_download(
                    url,
                    quality,
                    save_path,
                    settings,
                    st,
                    p,
                    active_pid,
                    cancelled,
                    busy,
                    job_id_arc,
                    my_job_id,
                );
            });
        }
        "check_updates" => {
            let p = proxy.clone();
            thread::spawn(move || {
                send_js(
                    &p,
                    json!({ "type": "update_state", "busy": true, "label": "Checking..." }),
                );
                match fetch_latest_app_release() {
                    Ok(info) => {
                        if !info.tag.is_empty() && is_version_newer(&info.tag, APP_VERSION) {
                            if let Some(exe_url) = info.exe_url {
                                send_js(
                                    &p,
                                    json!({
                                        "type": "update_available",
                                        "version": info.tag,
                                        "size": info.exe_size,
                                        "notes": info.notes,
                                        "download_url": exe_url
                                    }),
                                );
                            } else {
                                send_js(
                                    &p,
                                    json!({
                                        "type": "toast",
                                        "kind": "info",
                                        "message": format!("FortyFetch v{} is available, but no executable asset was found.", info.tag)
                                    }),
                                );
                            }
                        } else {
                            send_js(
                                &p,
                                json!({
                                    "type": "toast",
                                    "kind": "success",
                                    "message": format!("FortyFetch v{APP_VERSION} is up to date")
                                }),
                            );
                        }
                    }
                    Err(err) => {
                        send_js(
                            &p,
                            json!({
                                "type": "toast",
                                "kind": "error",
                                "message": err
                            }),
                        );
                    }
                }
                send_js(
                    &p,
                    json!({ "type": "update_state", "busy": false, "label": "Check updates" }),
                );
            });
        }
        "apply_update" => {
            let version = msg.get("version").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let download_url = msg
                .get("download_url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if download_url.is_empty() || !download_url.starts_with("https://") {
                send_js(
                    proxy,
                    json!({ "type": "update_error", "message": "Invalid update download URL." }),
                );
                return;
            }
            let p = proxy.clone();
            let active_pid = Arc::clone(&state.lock().unwrap().active_pid);
            thread::spawn(move || {
                let mut last_emit = Instant::now() - Duration::from_millis(200);
                let result = download_app_update(&download_url, &version, |pct, done, total| {
                    if last_emit.elapsed() >= Duration::from_millis(70) || pct >= 100.0 {
                        last_emit = Instant::now();
                        send_js(
                            &p,
                            json!({
                                "type": "update_progress",
                                "percent": pct,
                                "downloaded": done,
                                "total": total
                            }),
                        );
                    }
                });
                match result {
                    Ok(tmp_exe) => {
                        let pid = active_pid.load(Ordering::SeqCst);
                        if pid != 0 {
                            kill_process_tree(pid);
                        }
                        match apply_update_and_relaunch(&tmp_exe) {
                            Ok(()) => {
                                let _ = p.send_event(UserEvent::Exit);
                            }
                            Err(err) => {
                                send_js(&p, json!({ "type": "update_error", "message": err }));
                            }
                        }
                    }
                    Err(err) => {
                        send_js(&p, json!({ "type": "update_error", "message": err }));
                    }
                }
            });
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn run_download(
    url: String,
    quality: String,
    save_path: String,
    settings: AppSettings,
    state: Arc<Mutex<AppState>>,
    proxy: EventLoopProxy<UserEvent>,
    active_pid: Arc<AtomicU32>,
    cancelled: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
    job_id: Arc<AtomicU64>,
    my_job_id: u64,
) {
    let finish = |status: &str, title: String, msg: Option<String>| {
        debug_log(&format!("finish status={status} title={title} msg={msg:?}"));
        if job_id.load(Ordering::SeqCst) != my_job_id {
            return;
        }
        busy.store(false, Ordering::SeqCst);
        active_pid.store(0, Ordering::SeqCst);
        let item = HistoryItem {
            title: title.clone(),
            url: url.clone(),
            quality: quality.clone(),
            status: status.to_string(),
            timestamp: now_timestamp(),
            save_path: save_path.clone(),
        };
        let history_snapshot = {
            let mut s = state.lock().unwrap();
            s.history.insert(0, item);
            if s.history.len() > 100 {
                s.history.truncate(100);
            }
            save_history(&s.history);
            s.history.clone()
        };
        match status {
            "completed" => send_js(
                &proxy,
                json!({ "type": "download_done", "title": title, "history": history_snapshot }),
            ),
            "cancelled" => send_js(
                &proxy,
                json!({ "type": "download_cancelled", "history": history_snapshot }),
            ),
            _ => send_js(
                &proxy,
                json!({
                    "type": "download_error",
                    "message": msg.unwrap_or_else(|| "Download failed".to_string()),
                    "history": history_snapshot
                }),
            ),
        }
    };

    if cancelled.load(Ordering::SeqCst) {
        finish("cancelled", url.clone(), None);
        return;
    }

    if let Err(e) = std::fs::create_dir_all(&save_path) {
        finish("failed", url.clone(), Some(format!("Cannot access folder: {e}")));
        return;
    }

    let paths = match ensure_tools_extracted() {
        Ok(p) => p,
        Err(e) => {
            debug_log(&format!("ensure_tools_extracted failed: {e}"));
            finish("failed", url.clone(), Some(e));
            return;
        }
    };

    if cancelled.load(Ordering::SeqCst) {
        debug_log("cancelled before spawn");
        finish("cancelled", url.clone(), None);
        return;
    }

    let (args, is_mp3) = build_ytdlp_args(&paths, &settings, &url, &quality, &save_path);
    debug_log(&format!("spawning {:?} {:?}", paths.ytdlp, args));

    let mut child = match Command::new(&paths.ytdlp)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            debug_log(&format!("spawn failed: {e}"));
            finish("failed", url.clone(), Some(format!("Failed to start yt-dlp: {e}")));
            return;
        }
    };
    debug_log(&format!("spawned pid={}", child.id()));

    let pid = child.id();
    active_pid.store(pid, Ordering::SeqCst);

    // Close the race window if Cancel arrived during spawn()
    if cancelled.load(Ordering::SeqCst) {
        active_pid.store(0, Ordering::SeqCst);
        kill_process_tree(pid);
        let _ = child.wait();
        finish("cancelled", url.clone(), None);
        return;
    }

    let stderr = child.stderr.take();
    let err_buf = Arc::new(Mutex::new(Vec::<String>::new()));
    let err_buf_t = Arc::clone(&err_buf);
    let err_proxy = proxy.clone();
    let stderr_handle = thread::spawn(move || {
        if let Some(se) = stderr {
            read_lines_lossy(BufReader::new(se), |line| {
                if line.is_empty() {
                    return;
                }
                let level = if line.contains("ERROR") {
                    "error"
                } else if line.contains("WARNING") {
                    "warn"
                } else {
                    "info"
                };
                send_js(&err_proxy, json!({ "type": "log", "line": line, "level": level }));
                if let Ok(mut b) = err_buf_t.lock() {
                    b.push(line);
                    if b.len() > 20 {
                        b.remove(0);
                    }
                }
            });
        }
    });

    let mut title = String::new();
    let mut last_emit = Instant::now() - Duration::from_millis(200);

    if let Some(stdout) = child.stdout.take() {
        read_lines_lossy(BufReader::new(stdout), |line| {
            if line.is_empty() || cancelled.load(Ordering::SeqCst) {
                return;
            }
            if let Some(t) = line.strip_prefix("FFTITLE|") {
                title = t.trim().to_string();
                send_js(
                    &proxy,
                    json!({
                        "type": "progress",
                        "percent": 0,
                        "status": "Starting download...",
                        "metrics": "0%",
                        "meta": title
                    }),
                );
                return;
            }
            if let Some(rest) = line.strip_prefix("FFPROG|") {
                let parts: Vec<&str> = rest.split('|').collect();
                let pct_raw = parts.first().copied().unwrap_or("0").replace('%', "");
                let pct: f64 = pct_raw.trim().parse::<f64>().unwrap_or(0.0).clamp(0.0, 100.0);
                let speed_raw = parts.get(1).copied().unwrap_or("").trim();
                let eta_raw = parts.get(2).copied().unwrap_or("").trim();
                let speed = if speed_raw.is_empty() || speed_raw == "NA" || speed_raw.contains("Unknown") {
                    ""
                } else {
                    speed_raw
                };
                let eta = if eta_raw.is_empty() || eta_raw == "NA" || eta_raw.contains("Unknown") {
                    ""
                } else {
                    eta_raw
                };
                if last_emit.elapsed() >= Duration::from_millis(65) || pct >= 100.0 {
                    last_emit = Instant::now();
                    let metrics = if !speed.is_empty() && !eta.is_empty() {
                        format!("{speed} · ETA {eta}")
                    } else if !speed.is_empty() {
                        speed.to_string()
                    } else {
                        format!("{pct:.0}%")
                    };
                    send_js(
                        &proxy,
                        json!({
                            "type": "progress",
                            "percent": pct,
                            "status": "Downloading...",
                            "metrics": metrics,
                            "meta": if title.is_empty() { &url } else { &title }
                        }),
                    );
                }
                return;
            }

            let meta = if title.is_empty() { &url } else { &title };
            if line.contains("Downloading webpage") || line.contains("Extracting URL") {
                send_js(&proxy, json!({ "type": "progress", "percent": 0, "status": "Fetching video info...", "metrics": "Connecting", "meta": meta }));
            } else if line.contains("Solving JS") {
                send_js(&proxy, json!({ "type": "progress", "percent": 0, "status": "Solving YouTube challenge...", "metrics": "Preparing", "meta": meta }));
            } else if line.contains("Sleeping") {
                send_js(&proxy, json!({ "type": "progress", "percent": 0, "status": "Waiting for site cooldown...", "metrics": "Rate limit", "meta": meta }));
            } else if line.contains("Downloading subtitles") || line.contains("Writing video subtitles") {
                send_js(&proxy, json!({ "type": "progress", "percent": 0, "status": "Downloading subtitles...", "metrics": "Preparing", "meta": meta }));
            } else if line.contains("[Merger]") || line.contains("[ExtractAudio]") || line.contains("[EmbedThumbnail]") || line.contains("[Metadata]") {
                let label = if is_mp3 && line.contains("[ExtractAudio]") {
                    "Converting to MP3..."
                } else if line.contains("[Merger]") {
                    "Merging streams with FFmpeg..."
                } else if line.contains("[EmbedThumbnail]") {
                    "Embedding thumbnail..."
                } else {
                    "Writing metadata..."
                };
                send_js(
                    &proxy,
                    json!({
                        "type": "progress",
                        "percent": 99,
                        "status": label,
                        "metrics": "Post-processing",
                        "meta": meta
                    }),
                );
            }

            send_js(&proxy, json!({ "type": "log", "line": line, "level": "info" }));
        });
    }

    let status = child.wait();
    let _ = stderr_handle.join();
    debug_log(&format!("child exited: {status:?}"));

    if cancelled.load(Ordering::SeqCst) {
        finish("cancelled", if title.is_empty() { url.clone() } else { title }, None);
        return;
    }

    match status {
        Ok(s) if s.success() => {
            finish("completed", if title.is_empty() { "Download complete".to_string() } else { title }, None);
        }
        Ok(s) => {
            let last_err = err_buf
                .lock()
                .ok()
                .and_then(|b| b.iter().rev().find(|l| l.contains("ERROR")).cloned().or_else(|| b.last().cloned()))
                .unwrap_or_else(|| format!("yt-dlp exited with code {}", s.code().unwrap_or(-1)));
            finish("failed", if title.is_empty() { url.clone() } else { title }, Some(last_err));
        }
        Err(e) => {
            finish("failed", if title.is_empty() { url.clone() } else { title }, Some(e.to_string()));
        }
    }
}
