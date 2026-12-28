use std::fs;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::process::Command;
use tauri::Emitter;

/// Embedded Bob application payload created by `scripts/build-windows-packages.mjs`.
static PAYLOAD: &[u8] = include_bytes!("../payload.zip");

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[tauri::command]
fn get_app_version() -> String {
    format!("v{APP_VERSION}")
}

#[tauri::command]
fn get_default_install_dir(portable: Option<bool>) -> String {
    if portable.unwrap_or(false) {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            return format!("{profile}\\Desktop\\BobAgent-Portable");
        }
    }
    let local_app_data = std::env::var("LOCALAPPDATA")
        .unwrap_or_else(|_| "C:\\Users\\Default\\AppData\\Local".to_string());
    format!("{local_app_data}\\Programs\\BobAgent")
}

#[tauri::command]
async fn select_install_dir(
    app: tauri::AppHandle,
    portable: Option<bool>,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;

    let dir = app
        .dialog()
        .file()
        .set_title("选择安装目录")
        .blocking_pick_folder();

    let suffix = if portable.unwrap_or(false) {
        "BobAgent-Portable"
    } else {
        "BobAgent"
    };

    Ok(dir.map(|p| {
        let selected = PathBuf::from(p.to_string());
        let existing_name = selected
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if matches!(
            existing_name.as_str(),
            "bobagent" | "bob-agent" | "bobagent-portable"
        ) {
            selected.to_string_lossy().to_string()
        } else {
            selected.join(suffix).to_string_lossy().to_string()
        }
    }))
}

#[cfg(target_os = "windows")]
fn ensure_bob_not_running(app: &tauri::AppHandle) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    for exe_name in ["Bob.exe", "bob.exe", "bob-app.exe"] {
        if let Ok(output) = Command::new("tasklist")
            .args(["/FI", &format!("IMAGENAME eq {exe_name}")])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            let text = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
            if text.contains(&exe_name.to_ascii_lowercase()) {
                let confirmed = app
                    .dialog()
                    .message("检测到 Bob 正在运行，需先关闭后才能继续安装。\n是否现在关闭它？")
                    .title("Bob 安装向导")
                    .kind(MessageDialogKind::Warning)
                    .buttons(MessageDialogButtons::OkCancel)
                    .blocking_show();
                if confirmed {
                    let _ = Command::new("taskkill")
                        .args(["/F", "/IM", exe_name, "/T"])
                        .creation_flags(CREATE_NO_WINDOW)
                        .output();
                    std::thread::sleep(std::time::Duration::from_millis(900));
                } else {
                    return Err("用户取消了安装。".to_string());
                }
            }
        }
    }
    Ok(())
}

#[tauri::command]
async fn install(
    app: tauri::AppHandle,
    install_dir: String,
    portable: Option<bool>,
) -> Result<(), String> {
    let is_portable = portable.unwrap_or(false);
    let install_path = Path::new(&install_dir);

    #[cfg(target_os = "windows")]
    ensure_bob_not_running(&app)?;

    fs::create_dir_all(install_path).map_err(|e| format!("无法创建安装目录: {e}"))?;

    let cursor = Cursor::new(PAYLOAD);
    let mut archive =
        zip::ZipArchive::new(cursor).map_err(|e| format!("无法解析内嵌安装包: {e}"))?;

    let mut total_uncompressed: u64 = 0;
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            total_uncompressed = total_uncompressed.saturating_add(entry.size());
        }
    }
    let total_bytes = total_uncompressed.max(1);
    let mut written_bytes: u64 = 0;
    let mut last_pct: u32 = 5;
    let _ = app.emit("install-progress", last_pct);

    let mut buf = [0u8; 256 * 1024];
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("读取压缩条目失败: {e}"))?;
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        let out_path = install_path.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out_path).map_err(|e| format!("创建目录失败: {e}"))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("创建父目录失败: {e}"))?;
            }
            let mut out_file =
                fs::File::create(&out_path).map_err(|e| format!("写入文件失败: {e}"))?;
            loop {
                let n = io::Read::read(&mut entry, &mut buf)
                    .map_err(|e| format!("读取解压流失败: {e}"))?;
                if n == 0 {
                    break;
                }
                io::Write::write_all(&mut out_file, &buf[..n])
                    .map_err(|e| format!("写入文件失败: {e}"))?;
                written_bytes = written_bytes.saturating_add(n as u64);
                let pct = 5 + (((written_bytes as f64 / total_bytes as f64) * 90.0).min(90.0) as u32);
                if pct >= last_pct + 2 {
                    last_pct = pct;
                    let _ = app.emit("install-progress", pct);
                }
            }
        }
    }
    let _ = app.emit("install-progress", 96u32);

    if is_portable {
        fs::write(
            install_path.join("portable.flag"),
            "Bob Portable Mode: data & WebView2 cache stay inside ./bob-data\n",
        )
        .map_err(|e| format!("写入便携标记失败: {e}"))?;
        let _ = fs::create_dir_all(install_path.join("bob-data"));
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    {
        let bob_exe = resolve_bob_exe(install_path);
        if bob_exe.exists() {
            if let Ok(desktop) = std::env::var("USERPROFILE") {
                let desktop_lnk = PathBuf::from(desktop).join("Desktop").join("Bob Agent.lnk");
                if let (Some(src), Some(dst)) = (bob_exe.to_str(), desktop_lnk.to_str()) {
                    let _ = mslnk::ShellLink::new(src).map(|sl| sl.create_lnk(dst));
                }
            }
            if let Ok(appdata) = std::env::var("APPDATA") {
                let start_dir = PathBuf::from(appdata)
                    .join("Microsoft\\Windows\\Start Menu\\Programs\\Bob Agent");
                let _ = fs::create_dir_all(&start_dir);
                let start_lnk = start_dir.join("Bob Agent.lnk");
                if let (Some(src), Some(dst)) = (bob_exe.to_str(), start_lnk.to_str()) {
                    let _ = mslnk::ShellLink::new(src).map(|sl| sl.create_lnk(dst));
                }
            }
            write_uninstall_registry(&install_dir, &bob_exe)?;
        }
    }

    Ok(())
}

fn resolve_bob_exe(install_path: &Path) -> PathBuf {
    for name in ["Bob.exe", "bob.exe", "bob-app.exe"] {
        let p = install_path.join(name);
        if p.exists() {
            return p;
        }
    }
    install_path.join("Bob.exe")
}

#[cfg(target_os = "windows")]
fn write_uninstall_registry(install_dir: &str, bob_exe: &Path) -> Result<(), String> {
    use winreg::enums::*;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu
        .create_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\BobAgent")
        .map_err(|e| format!("无法写入卸载信息: {e}"))?;

    let _ = key.set_value("DisplayName", &"Bob Agent");
    let _ = key.set_value("DisplayVersion", &APP_VERSION);
    let _ = key.set_value("Publisher", &"Bob Agent");
    let _ = key.set_value("DisplayIcon", &format!("{},0", bob_exe.display()));
    let _ = key.set_value("InstallLocation", &install_dir);
    let _ = key.set_value(
        "UninstallString",
        &format!("\"{}\" --uninstall", bob_exe.display()),
    );
    let _ = key.set_value("NoModify", &1u32);
    let _ = key.set_value("NoRepair", &1u32);
    Ok(())
}

#[tauri::command]
fn launch_bob(install_dir: String) -> Result<(), String> {
    let install_path = Path::new(&install_dir);
    let bob_exe = resolve_bob_exe(install_path);
    if !bob_exe.exists() {
        return Err("Bob.exe 不存在".to_string());
    }
    Command::new(&bob_exe)
        .current_dir(install_path)
        .spawn()
        .map_err(|e| format!("启动 Bob 失败: {e}"))?;
    std::process::exit(0);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            get_app_version,
            get_default_install_dir,
            select_install_dir,
            install,
            launch_bob,
        ])
        .run(tauri::generate_context!())
        .expect("error while running bob-installer");
}
