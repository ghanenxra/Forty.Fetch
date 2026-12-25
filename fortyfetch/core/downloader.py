from fortyfetch.core.common import *
import customtkinter as ctk
import threading
import os
import time
import json
import traceback
import subprocess
import re
import shutil
import webbrowser
from tkinter import filedialog, messagebox

class CustomYtLogger:
    def __init__(self, console_text, after_method):
        self.console_text = console_text
        self.after = after_method

    def _write_log(self, msg: str):
        # Strip ANSI escape sequences and guard against closed widgets on exit
        clean_msg = re.sub(r'\x1b\[[0-9;]*m', '', str(msg))
        def _update():
            try:
                if not self.console_text.winfo_exists():
                    return
                self.console_text.configure(state="normal")
                self.console_text.insert("end", clean_msg + "\n")
                self.console_text.see("end")
                self.console_text.configure(state="disabled")
            except Exception:
                pass
        try:
            self.after(0, _update)
        except Exception:
            pass

    def debug(self, msg):
        if not msg.startswith("[debug] "):
            self._write_log(f"fortyfetch@engine:~$ {msg}")

    def info(self, msg):
        self._write_log(f"fortyfetch@engine:~$ {msg}")

    def warning(self, msg):
        self._write_log(f"fortyfetch@engine:~$ [WARN] {msg}")

    def error(self, msg):
        self._write_log(f"fortyfetch@engine:~$ [ERROR] {msg}")

class DownloaderMixin:
        def _resolve_ffmpeg_location(self) -> str | None:
            if os.path.exists(self.ffmpeg_exe) and os.path.exists(self.ffprobe_exe):
                return self.assets_dir
            fallback = shutil.which("ffmpeg")
            if fallback:
                return os.path.dirname(fallback)
            return None

        def _update_download_progress(self, percent: float) -> None:
            p_val = max(0.0, min(100.0, percent))
            self.progress_bar.set(p_val / 100)
            self.percent_label.configure(text=f"{int(p_val)}%")
            self.circular_progress.set_progress(p_val)
            self.speed_label.configure(text="Downloading setup files...")

        def progress_hook(self, data: dict) -> None:
            status = data.get("status")
            if status == "downloading":
                raw_p = str(data.get("_percent_str") or "0%").replace("%", "").strip()
                speed = re.sub(r'\x1b\[[0-9;]*m', '', str(data.get("_speed_str") or "Waiting...")).strip()
                eta = re.sub(r'\x1b\[[0-9;]*m', '', str(data.get("_eta_str") or "")).strip()
                try:
                    clean_p_str = re.sub(r'\x1b\[[0-9;]*m', '', raw_p)
                    match = re.search(r'\d+\.\d+|\d+', clean_p_str)
                    p_val = float(match.group(0)) if match else 0.0
                    p_val = max(0.0, min(100.0, p_val))
                except Exception:
                    p_val = 0.0

                # Throttle UI updates to ~10 FPS (every 100ms) to prevent GUI thread stutter
                now = time.perf_counter()
                if now - self._last_progress_time < 0.1 and p_val < 100.0:
                    return
                self._last_progress_time = now

                eta_text = f" • ETA {eta}" if eta else ""

                def _update():
                    self.progress_bar.set(p_val / 100)
                    self.percent_label.configure(text=f"{int(p_val)}%")
                    self.circular_progress.set_progress(p_val)
                    self.speed_label.configure(text=f"Speed: {speed}{eta_text}")
                    self.status_label.configure(text="Downloading stream...", text_color=ACCENT_CYAN)

                try:
                    self.after(0, _update)
                except Exception:
                    pass

            elif status == "finished":
                msg = (
                    "Extracting MP3 audio with FFmpeg..."
                    if getattr(self, "_current_is_mp3", False)
                    else "Merging streams with FFmpeg..."
                )
                try:
                    self.after(0, lambda m=msg: self.status_label.configure(text=m, text_color=ACCENT_CYAN))
                except Exception:
                    pass

        def start_download_thread(self) -> None:
            url = self.url_entry.get().strip()
            if not url:
                messagebox.showwarning("FortyFetch", "Please paste a YouTube video link.")
                return

            if not self.save_path:
                messagebox.showwarning("FortyFetch", "Please select a save folder.")
                return

            if not self.ffmpeg_location:
                messagebox.showerror("FortyFetch", "FFmpeg not available. Ensure ffmpeg.exe and ffprobe.exe are present in assets.")
                return

            self.download_btn.configure(state="disabled", text="FETCHING DATA...", fg_color=PANEL_ELEVATED)
            self.status_label.configure(text="Fetching video information...", text_color=ACCENT_CYAN)
            self.progress_bar.set(0)
            self.percent_label.configure(text="0%")
            self.circular_progress.set_progress(0)
            self.speed_label.configure(text="Establishing stream connection...")

            if hasattr(self, "console_text"):
                self.console_text.configure(state="normal")
                self.console_text.delete("0.0", "end")
                self.console_text.insert("0.0", f"fortyfetch@engine:~$ Initializing core network sequence...\nfortyfetch@engine:~$ Target Stream: {url}\n")
                self.console_text.configure(state="disabled")

            choice = self.selected_quality.get()
            threading.Thread(target=self.download_video, args=(url, choice), daemon=True).start()

        def _format_for_quality(self, choice: str) -> tuple[str, bool]:
            if "MP3" in choice or "Audio" in choice:
                return "bestaudio/best", True

            match = re.search(r"(\d+)p", choice)
            height = match.group(1) if match else "1080"

            if "60fps" in choice:
                fmt = (
                    f"bestvideo[height<={height}][fps<=60]+bestaudio/"
                    f"best[height<={height}][fps<=60]/best"
                )
            else:
                fmt = (
                    f"bestvideo[height<={height}]+bestaudio/"
                    f"best[height<={height}]/best"
                )
            return fmt, False

        def download_video(self, url: str, choice: str) -> None:
            save_path = self.save_path
            logger = None
            try:
                os.makedirs(save_path, exist_ok=True)
                # Lazy import of yt_dlp on background worker thread (zero startup impact)
                import yt_dlp

                fmt, is_mp3 = self._format_for_quality(choice)
                self._current_is_mp3 = is_mp3
                try:
                    max_conns = max(1, min(16, int(self.settings.get("max_connections", 5))))
                except (TypeError, ValueError):
                    max_conns = 5

                is_console = bool(getattr(self, "console_mode_var", None) and self.console_mode_var.get())

                ydl_opts: dict = {
                    "progress_hooks": [self.progress_hook],
                    "outtmpl": os.path.join(save_path, "%(title).180B [%(id)s].%(ext)s"),
                    "noplaylist": True,
                    "quiet": not is_console,
                    "no_color": True,
                    "ffmpeg_location": self.ffmpeg_location,
                    "format": fmt,
                    "nocheckcertificate": True,
                    "retries": 10,
                    "fragment_retries": 10,
                    "concurrent_fragment_downloads": max_conns,
                    "js_runtimes": {"deno": {}, "node": {}, "bun": {}, "quickjs": {}},
                }

                if not is_mp3:
                    ydl_opts["merge_output_format"] = "mp4"

                if is_console and hasattr(self, "console_text"):
                    logger = CustomYtLogger(self.console_text, self.after)
                    ydl_opts["logger"] = logger

                if is_mp3:
                    ydl_opts["postprocessors"] = [
                        {
                            "key": "FFmpegExtractAudio",
                            "preferredcodec": "mp3",
                            "preferredquality": "320",
                        }
                    ]

                with yt_dlp.YoutubeDL(ydl_opts) as ydl:
                    info = ydl.extract_info(url, download=True)
                    title = info.get("title", "YouTube Download") if isinstance(info, dict) else "YouTube Download"

                def _success():
                    self.status_label.configure(text="Completed ✓", text_color=ACCENT_GREEN)
                    self.progress_bar.set(1.0)
                    self.percent_label.configure(text="100%")
                    self.circular_progress.set_progress(100)
                    self.speed_label.configure(text=f"Saved to: {os.path.basename(save_path) or save_path}")

                    # Add to history
                    item = {
                        "title": title,
                        "format": choice,
                        "status": "Completed ✓",
                        "progress": 1.0,
                        "date": time.strftime("%H:%M:%S"),
                        "path": save_path,
                    }
                    self.downloads_history.insert(0, item)
                    self._render_download_card(item)

                    messagebox.showinfo("FortyFetch", f"Download completed successfully!\n\n{title}")

                self.after(0, _success)
            except Exception as exc:
                if sys.stderr is not None:
                    traceback.print_exc()
                error_msg = re.sub(r'\x1b\[[0-9;]*m', '', str(exc)).strip()[:500]
                if logger is not None:
                    logger.error(error_msg)

                def _error(msg=error_msg):
                    self.status_label.configure(text="Failed ✕", text_color="#FF6B6B")
                    self.speed_label.configure(text="Download encountered an error")
                    messagebox.showerror("FortyFetch", f"Error:\n{msg}")

                try:
                    self.after(0, _error)
                except Exception:
                    pass
            finally:
                try:
                    self.after(0, self._reset_after_download)
                except Exception:
                    pass

        def _reset_after_download(self) -> None:
            self.download_btn.configure(state="normal", text="⬇   START FETCH", fg_color=ACCENT_CYAN)

