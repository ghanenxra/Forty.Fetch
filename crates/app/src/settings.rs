use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

pub const APP_VERSION: &str = "5.0.3";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme: String,
    pub default_quality: String,
    pub save_path: String,
    pub download_subtitles: bool,
    pub embed_thumbnail: bool,
    pub embed_metadata: bool,
    pub max_connections: String,
    pub start_with_windows: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: "dark".to_string(),
            default_quality: "1080p 60fps".to_string(),
            save_path: default_downloads_dir().to_string_lossy().to_string(),
            download_subtitles: false,
            embed_thumbnail: false,
            embed_metadata: true,
            max_connections: "5".to_string(),
            start_with_windows: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryItem {
    pub title: String,
    pub url: String,
    pub quality: String,
    pub status: String,
    pub timestamp: String,
    pub save_path: String,
}

pub fn user_home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn default_downloads_dir() -> PathBuf {
    user_home_dir().join("Downloads")
}

pub fn app_data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(user_home_dir);
    base.join("FortyFetch")
}

pub fn tools_dir() -> PathBuf {
    app_data_dir().join("bin")
}

fn settings_path() -> PathBuf {
    user_home_dir().join(".fortyfetch_settings.json")
}

fn history_path() -> PathBuf {
    app_data_dir().join("history.json")
}

pub fn load_settings() -> AppSettings {
    let path = settings_path();
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(mut s) = serde_json::from_str::<AppSettings>(&raw) {
            if s.save_path.trim().is_empty() {
                s.save_path = default_downloads_dir().to_string_lossy().to_string();
            }
            return s;
        }
    }
    AppSettings::default()
}

pub fn save_settings(settings: &AppSettings) {
    if let Ok(json) = serde_json::to_string_pretty(settings) {
        let _ = fs::write(settings_path(), json);
    }
}

pub fn load_history() -> Vec<HistoryItem> {
    if let Ok(raw) = fs::read_to_string(history_path()) {
        if let Ok(items) = serde_json::from_str::<Vec<HistoryItem>>(&raw) {
            return items;
        }
    }
    Vec::new()
}

pub fn save_history(items: &[HistoryItem]) {
    let dir = app_data_dir();
    let _ = fs::create_dir_all(&dir);
    if let Ok(json) = serde_json::to_string_pretty(items) {
        let _ = fs::write(history_path(), json);
    }
}

pub fn set_start_with_windows(enabled: bool) -> Result<(), String> {
    use winreg::enums::*;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu
        .create_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Run")
        .map_err(|e| format!("Registry error: {e}"))?;

    if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let val = format!("\"{}\"", exe.to_string_lossy());
        key.set_value("FortyFetch", &val)
            .map_err(|e| format!("Failed to register startup entry: {e}"))?;
    } else {
        let _ = key.delete_value("FortyFetch");
    }
    Ok(())
}

pub fn is_version_newer(new_ver: &str, old_ver: &str) -> bool {
    let parse = |s: &str| -> Vec<u32> {
        let mut nums = Vec::new();
        let mut cur = String::new();
        for ch in s.chars() {
            if ch.is_ascii_digit() {
                cur.push(ch);
            } else if !cur.is_empty() {
                if let Ok(n) = cur.parse::<u32>() {
                    nums.push(n);
                }
                cur.clear();
            }
        }
        if !cur.is_empty() {
            if let Ok(n) = cur.parse::<u32>() {
                nums.push(n);
            }
        }
        nums.truncate(4);
        if nums.is_empty() {
            nums.push(0);
        }
        nums
    };

    let mut a = parse(new_ver);
    let mut b = parse(old_ver);
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    a > b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare() {
        assert!(is_version_newer("5.0.2", "5.0.0"));
        assert!(is_version_newer("v5.1.0", "5.0.9"));
        assert!(!is_version_newer("5.0.0", "5.0.0"));
        assert!(!is_version_newer("4.0.1", "5.0.0"));
    }
}
