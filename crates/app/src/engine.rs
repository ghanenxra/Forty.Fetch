use crate::settings::{tools_dir, AppSettings, APP_VERSION};
use std::fs::{self, File};
use std::io::{self, Cursor};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use zip::ZipArchive;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const TOOLS_ZIP: &[u8] = include_bytes!("../../../assets/tools.zip");

pub struct ToolPaths {
    pub dir: PathBuf,
    pub ytdlp: PathBuf,
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

impl ToolPaths {
    pub fn resolve() -> Self {
        let dir = tools_dir();
        Self {
            ytdlp: dir.join("yt-dlp.exe"),
            ffmpeg: dir.join("ffmpeg.exe"),
            ffprobe: dir.join("ffprobe.exe"),
            dir,
        }
    }

    pub fn ready(&self) -> bool {
        self.ytdlp.exists() && self.ffmpeg.exists() && self.ffprobe.exists()
    }
}

pub fn ensure_tools_extracted() -> Result<ToolPaths, String> {
    let paths = ToolPaths::resolve();
    let stamp_path = paths.dir.join(".bundle_version");
    let current_stamp = fs::read_to_string(&stamp_path).unwrap_or_default();
    let needs_ffmpeg = !paths.ffmpeg.exists() || !paths.ffprobe.exists() || current_stamp.trim() != APP_VERSION;
    let needs_ytdlp = !paths.ytdlp.exists();

    if !needs_ffmpeg && !needs_ytdlp {
        return Ok(paths);
    }

    fs::create_dir_all(&paths.dir).map_err(|e| format!("Cannot create tools directory: {e}"))?;

    let mut archive = ZipArchive::new(Cursor::new(TOOLS_ZIP))
        .map_err(|e| format!("Corrupt embedded tools archive: {e}"))?;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let name = entry.name().to_string();
        let should_extract = match name.as_str() {
            "ffmpeg.exe" | "ffprobe.exe" => needs_ffmpeg,
            "yt-dlp.exe" => needs_ytdlp,
            _ => false,
        };
        if !should_extract {
            continue;
        }
        let target = paths.dir.join(&name);
        let tmp = paths.dir.join(format!("{name}.tmp"));
        let mut out = File::create(&tmp).map_err(|e| format!("Failed writing {name}: {e}"))?;
        io::copy(&mut entry, &mut out).map_err(|e| format!("Failed extracting {name}: {e}"))?;
        drop(out);
        if target.exists() {
            let _ = fs::remove_file(&target);
        }
        fs::rename(&tmp, &target).map_err(|e| format!("Failed finalizing {name}: {e}"))?;
    }

    let _ = fs::write(&stamp_path, APP_VERSION);
    Ok(paths)
}

pub fn read_ytdlp_version(paths: &ToolPaths) -> String {
    Command::new(&paths.ytdlp)
        .arg("--version")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "missing".to_string())
}

pub fn read_ffmpeg_version(paths: &ToolPaths) -> String {
    Command::new(&paths.ffmpeg)
        .arg("-version")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.lines().next().map(str::to_string))
        .and_then(|line| {
            line.split_whitespace()
                .nth(2)
                .map(|v| v.split('-').next().unwrap_or(v).trim_start_matches(['n', 'N']).to_string())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "missing".to_string())
}

pub fn format_args_for_quality(quality: &str) -> (String, bool) {
    if quality.contains("MP3") || quality.contains("Audio") {
        return ("bestaudio/best".to_string(), true);
    }
    let height: String = quality
        .split('p')
        .next()
        .unwrap_or("1080")
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect();
    let h = if height.is_empty() { "1080" } else { &height };

    if quality.contains("60fps") {
        (
            format!("bestvideo[height<={h}][fps<=60]+bestaudio/best[height<={h}][fps<=60]/best"),
            false,
        )
    } else {
        (
            format!("bestvideo[height<={h}]+bestaudio/best[height<={h}]/best"),
            false,
        )
    }
}

pub fn build_ytdlp_args(
    paths: &ToolPaths,
    settings: &AppSettings,
    url: &str,
    quality: &str,
    save_path: &str,
) -> (Vec<String>, bool) {
    let (fmt, is_mp3) = format_args_for_quality(quality);
    let conns: u32 = settings
        .max_connections
        .trim()
        .parse::<u32>()
        .unwrap_or(5)
        .clamp(1, 16);

    let outtmpl = PathBuf::from(save_path)
        .join("%(title).180B [%(id)s].%(ext)s")
        .to_string_lossy()
        .to_string();

    let mut args = vec![
        "--newline".to_string(),
        "--progress".to_string(),
        "--no-color".to_string(),
        "--no-check-certificates".to_string(),
        "--retries".to_string(),
        "10".to_string(),
        "--fragment-retries".to_string(),
        "10".to_string(),
        "--concurrent-fragments".to_string(),
        conns.to_string(),
        "--ffmpeg-location".to_string(),
        paths.dir.to_string_lossy().to_string(),
        "--format".to_string(),
        fmt,
        "--output".to_string(),
        outtmpl,
        "--progress-template".to_string(),
        "download:FFPROG|%(progress._percent_str)s|%(progress._speed_str)s|%(progress._eta_str)s".to_string(),
        "--print".to_string(),
        "before_dl:FFTITLE|%(title)s".to_string(),
    ];

    if !url.to_lowercase().contains("/playlist") {
        args.push("--no-playlist".to_string());
    }

    // Use any installed JS runtime (Node, Deno, Bun, QuickJS) for YouTube challenges
    for rt in ["deno", "node", "bun", "quickjs"] {
        args.push("--js-runtimes".to_string());
        args.push(rt.to_string());
    }

    if is_mp3 {
        args.extend([
            "--extract-audio".to_string(),
            "--audio-format".to_string(),
            "mp3".to_string(),
            "--audio-quality".to_string(),
            "320K".to_string(),
        ]);
    } else {
        args.extend(["--merge-output-format".to_string(), "mp4".to_string()]);
    }

    if settings.download_subtitles {
        args.extend([
            "--write-subs".to_string(),
            "--write-auto-subs".to_string(),
            "--sub-langs".to_string(),
            "en.*".to_string(),
        ]);
    }
    if settings.embed_thumbnail {
        args.push("--embed-thumbnail".to_string());
    }
    if settings.embed_metadata {
        args.extend(["--embed-metadata".to_string(), "--embed-chapters".to_string()]);
    }

    args.push("--".to_string());
    args.push(url.to_string());
    (args, is_mp3)
}

pub fn kill_process_tree(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

pub fn update_ytdlp(paths: &ToolPaths) -> Result<String, String> {
    let output = Command::new(&paths.ytdlp)
        .arg("-U")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Failed to run yt-dlp updater: {e}"))?;

    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
    .trim()
    .to_string();

    if output.status.success() {
        Ok(text)
    } else {
        Err(if text.is_empty() {
            "yt-dlp update failed".to_string()
        } else {
            text.chars().take(240).collect()
        })
    }
}

pub fn fetch_latest_app_release() -> Result<(String, Option<String>), String> {
    let resp = ureq::get("https://api.github.com/repos/ghanenxra/Forty.Fetch/releases/latest")
        .set("User-Agent", &format!("FortyFetch/{APP_VERSION}"))
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("GitHub check failed: {e}"))?;

    let json: serde_json::Value = resp.into_json().map_err(|e| e.to_string())?;
    let tag = json
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();

    let url = json
        .get("html_url")
        .and_then(|v| v.as_str())
        .map(str::to_string);

    Ok((tag, url))
}

pub fn now_timestamp() -> String {
    // Lightweight local HH:MM string without pulling chrono
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command", "Get-Date -Format 'HH:mm:ss'"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    output
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_default()
}

pub fn open_path(target: &str) {
    let _ = Command::new("explorer")
        .arg(target)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

pub fn open_url(url: &str) {
    if url.starts_with("https://") || url.starts_with("http://") {
        let _ = Command::new("cmd")
            .args(["/C", "start", "", url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

pub fn read_clipboard_text() -> String {
    Command::new("powershell")
        .args(["-NoProfile", "-Command", "Get-Clipboard -Raw"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_formats() {
        let (f, mp3) = format_args_for_quality("2160p 60fps (4K)");
        assert!(!mp3);
        assert!(f.contains("height<=2160") && f.contains("fps<=60"));
        let (fa, is_a) = format_args_for_quality("Audio Only (MP3)");
        assert!(is_a);
        assert_eq!(fa, "bestaudio/best");
    }

    #[test]
    fn ytdlp_args_respect_settings() {
        let paths = ToolPaths::resolve();
        let mut s = AppSettings::default();
        s.max_connections = "99".to_string();
        s.download_subtitles = true;
        let (args, is_mp3) = build_ytdlp_args(
            &paths,
            &s,
            "https://www.youtube.com/watch?v=abc",
            "Audio Only (MP3)",
            r"C:\Downloads",
        );
        assert!(is_mp3);
        assert!(args.contains(&"16".to_string()));
        assert!(args.contains(&"--extract-audio".to_string()));
        assert!(!args.contains(&"--merge-output-format".to_string()));
        assert!(args.contains(&"--write-subs".to_string()));
        assert!(args.contains(&"--no-playlist".to_string()));
        assert!(args.contains(&"node".to_string()));
        assert!(!args.contains(&"deno,node,bun,quickjs".to_string()));
    }
}
