#![windows_subsystem = "windows"]

use serde_json::{json, Value};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    platform::windows::WindowExtWindows,
    window::WindowBuilder,
};
use wry::WebViewBuilder;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const APP_VERSION: &str = "5.0.0";
const APP_NAME: &str = "FortyFetch";
const SETUP_HTML: &str = include_str!("../../../ui/setup.html");
const APP_EXE_BYTES: &[u8] = include_bytes!("../../../dist/FortyFetch.exe");

#[link(name = "dwmapi")]
extern "system" {
    fn DwmSetWindowAttribute(
        hwnd: isize,
        dw_attribute: u32,
        pv_attribute: *const std::ffi::c_void,
        cb_attribute: u32,
    ) -> i32;
}

fn default_install_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("AppData\\Local")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join(APP_NAME)
}

fn ps_escape(s: &str) -> String {
    s.replace('\'', "''")
}

fn create_shortcut(target: &Path, shortcut: &Path) -> Result<(), String> {
    let t = ps_escape(&target.to_string_lossy());
    let s = ps_escape(&shortcut.to_string_lossy());
    let wd = ps_escape(&target.parent().unwrap_or_else(|| Path::new(".")).to_string_lossy());
    let script = format!(
        "$WshShell = New-Object -ComObject WScript.Shell; \
         $Shortcut = $WshShell.CreateShortcut('{s}'); \
         $Shortcut.TargetPath = '{t}'; \
         $Shortcut.WorkingDirectory = '{wd}'; \
         $Shortcut.Save()"
    );
    let status = Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("Shortcut error: {e}"))?;
    if !status.success() {
        return Err("PowerShell shortcut creation failed".to_string());
    }
    Ok(())
}

fn register_uninstall_entry(install_dir: &Path, exe_path: &Path) {
    use winreg::enums::*;
    use winreg::RegKey;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok((key, _)) = hkcu.create_subkey(format!(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{APP_NAME}"
    )) {
        let _ = key.set_value("DisplayName", &APP_NAME);
        let _ = key.set_value("DisplayVersion", &APP_VERSION);
        let _ = key.set_value("Publisher", &"FortyFetch");
        let _ = key.set_value("InstallLocation", &install_dir.to_string_lossy().to_string());
        let _ = key.set_value("DisplayIcon", &exe_path.to_string_lossy().to_string());
        let _ = key.set_value("NoModify", &1u32);
        let _ = key.set_value("NoRepair", &1u32);
        let cmd = format!(
            "powershell -NoProfile -Command \"taskkill /F /IM FortyFetch.exe 2>$null; Remove-Item -LiteralPath '{}' -Recurse -Force -ErrorAction SilentlyContinue; Remove-Item -Path 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{APP_NAME}' -ErrorAction SilentlyContinue\"",
            ps_escape(&install_dir.to_string_lossy())
        );
        let _ = key.set_value("UninstallString", &cmd);
    }
}

fn perform_install(
    install_dir: &Path,
    desktop: bool,
    start_menu: bool,
    mut on_progress: impl FnMut(f64, &str),
) -> Result<PathBuf, String> {
    on_progress(0.15, "Closing running instances...");
    let _ = Command::new("taskkill")
        .args(["/F", "/IM", "FortyFetch.exe"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    thread::sleep(Duration::from_millis(400));

    on_progress(0.35, "Creating destination folder...");
    fs::create_dir_all(install_dir).map_err(|e| format!("Cannot create folder: {e}"))?;

    on_progress(0.65, "Writing FortyFetch.exe...");
    let dest_exe = install_dir.join("FortyFetch.exe");
    let mut last_err = None;
    for _ in 0..8 {
        match fs::write(&dest_exe, APP_EXE_BYTES) {
            Ok(()) => {
                last_err = None;
                break;
            }
            Err(e) => {
                last_err = Some(e);
                thread::sleep(Duration::from_millis(450));
            }
        }
    }
    if let Some(e) = last_err {
        return Err(format!("Failed writing FortyFetch.exe: {e}"));
    }

    on_progress(0.85, "Creating shortcuts...");
    let profile = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    if desktop {
        let desk = profile.join("Desktop");
        if desk.exists() {
            create_shortcut(&dest_exe, &desk.join(format!("{APP_NAME}.lnk")))?;
        }
    }
    if start_menu {
        let appdata = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| profile.join("AppData\\Roaming"));
        let sm = appdata.join("Microsoft\\Windows\\Start Menu\\Programs");
        if sm.exists() {
            create_shortcut(&dest_exe, &sm.join(format!("{APP_NAME}.lnk")))?;
        }
    }

    on_progress(0.95, "Registering installation...");
    register_uninstall_entry(install_dir, &dest_exe);
    on_progress(1.0, "Done");
    Ok(dest_exe)
}

#[derive(Debug)]
enum SetupEvent {
    Js(Value),
    Ipc(String),
    Exit,
}

fn send_js(proxy: &EventLoopProxy<SetupEvent>, val: Value) {
    let _ = proxy.send_event(SetupEvent::Js(val));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).map(|a| a.to_uppercase()).collect();
    if args.iter().any(|a| a == "/SILENT" || a == "/VERYSILENT") {
        let dir = default_install_dir();
        let code = match perform_install(&dir, true, true, |_, _| {}) {
            Ok(_) => 0,
            Err(_) => 1,
        };
        std::process::exit(code);
    }

    let event_loop = EventLoopBuilder::<SetupEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("FortyFetch Setup")
        .with_inner_size(LogicalSize::new(560.0, 390.0))
        .with_resizable(false)
        .build(&event_loop)
        .expect("Failed to create installer window");

    let hwnd = window.hwnd() as isize;
    let dark: i32 = 1;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            20,
            (&dark as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        );
    }

    let ipc_proxy = proxy.clone();
    let webview = WebViewBuilder::new()
        .with_html(SETUP_HTML)
        .with_ipc_handler(move |req| {
            let _ = ipc_proxy.send_event(SetupEvent::Ipc(req.body().to_string()));
        })
        .build(&window)
        .expect("Failed to initialize WebView2");

    let proxy_loop = proxy.clone();
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(SetupEvent::Js(val)) => {
                if let Ok(s) = serde_json::to_string(&val) {
                    let _ = webview.evaluate_script(&format!("window.__setupDispatch && window.__setupDispatch({s});"));
                }
            }
            Event::UserEvent(SetupEvent::Exit) => {
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(SetupEvent::Ipc(raw)) => {
                if let Ok(msg) = serde_json::from_str::<Value>(&raw) {
                    match msg.get("cmd").and_then(|v| v.as_str()).unwrap_or("") {
                        "ready" => send_js(
                            &proxy_loop,
                            json!({
                                "type": "init",
                                "version": APP_VERSION,
                                "default_dir": default_install_dir().to_string_lossy(),
                            }),
                        ),
                        "browse" => {
                            let cur = msg.get("current").and_then(|v| v.as_str()).unwrap_or("").to_string();
                            let p = proxy_loop.clone();
                            thread::spawn(move || {
                                let mut dlg = rfd::FileDialog::new();
                                if !cur.is_empty() && Path::new(&cur).exists() {
                                    dlg = dlg.set_directory(&cur);
                                }
                                if let Some(folder) = dlg.pick_folder() {
                                    send_js(&p, json!({ "type": "dir", "path": folder.to_string_lossy() }));
                                }
                            });
                        }
                        "install" => {
                            let dir = msg
                                .get("dir")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.trim().is_empty())
                                .map(PathBuf::from)
                                .unwrap_or_else(default_install_dir);
                            let desktop = msg.get("desktop").and_then(|v| v.as_bool()).unwrap_or(true);
                            let start_menu = msg.get("start_menu").and_then(|v| v.as_bool()).unwrap_or(true);
                            let p = proxy_loop.clone();
                            thread::spawn(move || {
                                let res = perform_install(&dir, desktop, start_menu, |f, label| {
                                    send_js(&p, json!({ "type": "progress", "fraction": f, "label": label }));
                                });
                                match res {
                                    Ok(_) => send_js(&p, json!({ "type": "done" })),
                                    Err(err) => send_js(&p, json!({ "type": "error", "message": err })),
                                }
                            });
                        }
                        "launch" => {
                            let dir = msg
                                .get("dir")
                                .and_then(|v| v.as_str())
                                .map(PathBuf::from)
                                .unwrap_or_else(default_install_dir);
                            let exe = dir.join("FortyFetch.exe");
                            if exe.exists() {
                                let _ = Command::new(exe).spawn();
                            }
                            let _ = proxy_loop.send_event(SetupEvent::Exit);
                        }
                        "close" => {
                            let _ = proxy_loop.send_event(SetupEvent::Exit);
                        }
                        _ => {}
                    }
                }
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *control_flow = ControlFlow::Exit,
            _ => {}
        }
    });
}
