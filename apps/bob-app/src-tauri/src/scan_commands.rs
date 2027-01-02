//! Scanning is an explicit action; it never implicitly accepts or connects a peer.
pub(crate) fn validate(code: String) -> Result<String, &'static str> {
    if code.is_empty() || code.len() > 8192 || code.contains('\0') { return Err("SCAN_INVALID"); }
    Ok(code)
}

#[tauri::command]
pub(crate) async fn app_scan_pairing_code<R: tauri::Runtime>(app: tauri::AppHandle<R>) -> Result<String, &'static str> {
    #[cfg(target_os = "android")]
    { crate::android_scanner::scan(&app).await }
    #[cfg(not(target_os = "android"))]
    { let _ = app; Err("SCAN_UNSUPPORTED") }
}

#[tauri::command]
pub(crate) async fn app_scan_code<R: tauri::Runtime>(app: tauri::AppHandle<R>) -> Result<serde_json::Value, &'static str> {
    #[cfg(target_os = "android")]
    {
        let res = crate::android_scanner::scan_any(&app).await?;
        serde_json::to_value(res).map_err(|_| "SCAN_INVALID")
    }
    #[cfg(not(target_os = "android"))]
    { let _ = app; Err("SCAN_UNSUPPORTED") }
}

#[tauri::command]
pub(crate) async fn app_take_photo<R: tauri::Runtime>(app: tauri::AppHandle<R>) -> Result<serde_json::Value, &'static str> {
    #[cfg(target_os = "android")]
    {
        let res = crate::android_vault::take_photo(&app).await?;
        match res.status.as_str() {
            "ok" => {
                let mime = res.mime.ok_or("CAMERA_CAPTURE_FAILED")?;
                let base64 = res.base64.ok_or("CAMERA_CAPTURE_FAILED")?;
                if base64.is_empty() || base64.len() > 12 * 1024 * 1024 {
                    return Err("CAMERA_CAPTURE_FAILED");
                }
                Ok(serde_json::json!({ "status": "ok", "mime": mime, "base64": base64 }))
            }
            "cancelled" => Err("CAMERA_CANCELLED"),
            "permission_denied" => Err("CAMERA_PERMISSION_DENIED"),
            "busy" => Err("CAMERA_BUSY"),
            _ => Err("CAMERA_UNAVAILABLE"),
        }
    }
    #[cfg(not(target_os = "android"))]
    { let _ = app; Err("CAMERA_UNSUPPORTED") }
}

#[tauri::command]
pub(crate) async fn app_recognize_speech<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    lang: Option<String>,
    prompt: Option<String>,
) -> Result<serde_json::Value, &'static str> {
    #[cfg(target_os = "android")]
    {
        let res = crate::android_vault::recognize_speech(
            &app,
            lang.unwrap_or_default(),
            prompt.unwrap_or_default(),
        )
        .await?;
        match res.status.as_str() {
            "ok" => {
                let text = res.text.unwrap_or_default().trim().to_owned();
                if text.is_empty() {
                    return Err("SPEECH_CANCELLED");
                }
                Ok(serde_json::json!({ "status": "ok", "text": text }))
            }
            "cancelled" => Err("SPEECH_CANCELLED"),
            "busy" => Err("SPEECH_BUSY"),
            _ => Err("SPEECH_UNAVAILABLE"),
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, lang, prompt);
        Err("SPEECH_UNSUPPORTED")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scanner_data_is_bounded_and_not_an_authorization() {
        assert!(validate(String::new()).is_err());
        assert!(validate("x".repeat(8193)).is_err());
        assert!(validate("before\0after".into()).is_err());
        assert_eq!(validate("opaque-public-pairing-code".into()).unwrap(), "opaque-public-pairing-code");
    }
}
