//! Desktop portable-mode storage resolver & Windows clean uninstaller.
//!
//! When `portable.flag` or a `bob-data/` folder sits beside the desktop executable
//! (or when `BOB_DATA_DIR` is set), all SQLite databases, vaults, settings, and
//! WebView2 browser storage stay strictly inside `./bob-data/` without touching
//! `%APPDATA%` or the Windows registry.

use std::path::{Path, PathBuf};
use tauri::{Manager, Runtime};

/// Returns the portable data directory when running in portable mode.
pub fn detect_portable_data_dir() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("BOB_DATA_DIR") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(exe_dir) = exe.parent() {
                return detect_portable_in_dir(exe_dir);
            }
        }
    }
    None
}

pub fn detect_portable_in_dir(exe_dir: &Path) -> Option<PathBuf> {
    let flag = exe_dir.join("portable.flag");
    let data_dir = exe_dir.join("bob-data");
    if flag.is_file() || data_dir.is_dir() {
        Some(data_dir)
    } else {
        None
    }
}

/// Resolves the active application data directory, preferring portable `./bob-data`
/// when portable mode is enabled, and falling back to Tauri's standard `app_data_dir()`.
pub fn resolve_app_data_dir<R: Runtime, M: Manager<R>>(mgr: &M) -> Result<PathBuf, tauri::Error> {
    if let Some(dir) = detect_portable_data_dir() {
        let _ = std::fs::create_dir_all(&dir);
        return Ok(dir);
    }
    mgr.path().app_data_dir()
}

pub trait BobPortablePath<R: Runtime> {
    fn bob_data_dir(&self) -> Result<PathBuf, tauri::Error>;
}

impl<R: Runtime, M: Manager<R>> BobPortablePath<R> for M {
    fn bob_data_dir(&self) -> Result<PathBuf, tauri::Error> {
        resolve_app_data_dir(self)
    }
}

/// Configures `WEBVIEW2_USER_DATA_FOLDER` before Tauri creates the WebView2 runtime
/// so portable builds leave zero WebView2 cache files in `%LOCALAPPDATA%`.
pub fn configure_portable_env_early() {
    #[cfg(target_os = "windows")]
    if let Some(data_dir) = detect_portable_data_dir() {
        let wv_dir = data_dir.join("webview2");
        let _ = std::fs::create_dir_all(&wv_dir);
        if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_none() {
            std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", &wv_dir);
        }
    }
}

/// Handles `--uninstall` invoked from Windows "Apps & Features" (HKCU UninstallString).
/// Returns `true` if uninstall mode was handled and the process should exit.
pub fn maybe_handle_uninstall_cli() -> bool {
    if !std::env::args().any(|arg| arg == "--uninstall") {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let silent = std::env::args().any(|arg| arg == "--silent" || arg == "/S");
        if !silent {
            let prompt = "Add-Type -AssemblyName System.Windows.Forms; $r=[System.Windows.Forms.MessageBox]::Show('确定要卸载 Bob Agent 吗？（您的个人对话与数据目录将保留，仅移除程序与快捷方式）','卸载 Bob Agent',[System.Windows.Forms.MessageBoxButtons]::YesNo,[System.Windows.Forms.MessageBoxIcon]::Question); if($r -eq [System.Windows.Forms.DialogResult]::Yes){exit 0}else{exit 1}";
            let confirmed = Command::new("powershell.exe")
                .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", prompt])
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !confirmed {
                return true;
            }
        }

        // 1. Remove Desktop & Start Menu shortcuts.
        if let Ok(profile) = std::env::var("USERPROFILE") {
            let _ = std::fs::remove_file(PathBuf::from(profile).join("Desktop").join("Bob Agent.lnk"));
        }
        if let Ok(appdata) = std::env::var("APPDATA") {
            let _ = std::fs::remove_dir_all(
                PathBuf::from(appdata)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs")
                    .join("Bob Agent"),
            );
        }

        // 2. Remove HKCU Uninstall registry key.
        let _ = Command::new("reg.exe")
            .args([
                "delete",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\BobAgent",
                "/f",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output();

        // 3. Schedule delayed deletion of install directory ONLY when it looks like a dedicated Bob install folder.
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let name = dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(name.as_str(), "bobagent" | "bob-agent" | "bob") {
                    let dir_str = dir.to_string_lossy().replace('"', "");
                    let cleanup = format!(
                        "ping 127.0.0.1 -n 3 > nul & rmdir /S /Q \"{dir_str}\""
                    );
                    let _ = Command::new("cmd.exe")
                        .args(["/C", &cleanup])
                        .creation_flags(CREATE_NO_WINDOW)
                        .spawn();
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_mode_activates_only_with_marker_or_bob_data_dir() {
        let tmp = std::env::temp_dir().join(format!(
            "bob-portable-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        assert!(detect_portable_in_dir(&tmp).is_none());

        std::fs::write(tmp.join("portable.flag"), "portable").unwrap();
        assert_eq!(detect_portable_in_dir(&tmp), Some(tmp.join("bob-data")));

        std::fs::remove_file(tmp.join("portable.flag")).unwrap();
        std::fs::create_dir_all(tmp.join("bob-data")).unwrap();
        assert_eq!(detect_portable_in_dir(&tmp), Some(tmp.join("bob-data")));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
