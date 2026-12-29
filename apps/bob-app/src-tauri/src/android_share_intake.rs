//! Native Android share intake bridge (`org.bobagent.share.ShareIntakePlugin`).
//! Strictly Rust-facing (`NATIVE_ONLY`); WebView goes through validated Tauri commands
//! in `share_intake_commands.rs`.

use crate::share_intake_commands::ShareIntakePayload;
use serde::{Deserialize, Serialize};
use tauri::{
    plugin::{Builder, PluginHandle, TauriPlugin},
    AppHandle, Manager, Runtime,
};

struct AndroidShareIntake<R: Runtime>(PluginHandle<R>);

#[derive(Serialize)]
struct BatchIdArgs<'a> {
    batch_id: Option<&'a str>,
}

#[derive(Deserialize)]
struct SharePayloadResponse {
    payload: Option<ShareIntakePayload>,
}

#[derive(Deserialize)]
pub(crate) struct DiscardPluginResponse {
    pub batch_id: Option<String>,
    #[serde(default)]
    pub acknowledged: bool,
    #[serde(default)]
    pub discarded: bool,
    pub cleaned_staged_files: usize,
}

pub(crate) fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("bob-share-intake")
        .invoke_handler(|invoke| {
            invoke.resolver.reject("NATIVE_ONLY");
            true
        })
        .setup(|app, api| {
            let handle =
                api.register_android_plugin("org.bobagent.share", "ShareIntakePlugin")?;
            app.manage(AndroidShareIntake(handle));
            Ok(())
        })
        .build()
}

pub(crate) async fn peek_pending<R: Runtime>(
    app: &AppHandle<R>,
) -> Result<Option<ShareIntakePayload>, &'static str> {
    let handle = app.state::<AndroidShareIntake<R>>().0.clone();
    let response: SharePayloadResponse = handle
        .run_mobile_plugin_async("peekPendingShare", serde_json::json!({}))
        .await
        .map_err(|_| "SHARE_INTAKE_UNAVAILABLE")?;
    Ok(response.payload)
}

pub(crate) async fn acknowledge_pending<R: Runtime>(
    app: &AppHandle<R>,
    batch_id: &str,
) -> Result<DiscardPluginResponse, &'static str> {
    let handle = app.state::<AndroidShareIntake<R>>().0.clone();
    handle
        .run_mobile_plugin_async(
            "acknowledgePendingShare",
            BatchIdArgs {
                batch_id: Some(batch_id),
            },
        )
        .await
        .map_err(|_| "SHARE_INTAKE_UNAVAILABLE")
}

pub(crate) async fn discard_pending<R: Runtime>(
    app: &AppHandle<R>,
    batch_id: Option<&str>,
) -> Result<DiscardPluginResponse, &'static str> {
    let handle = app.state::<AndroidShareIntake<R>>().0.clone();
    handle
        .run_mobile_plugin_async("discardPendingShare", BatchIdArgs { batch_id })
        .await
        .map_err(|_| "SHARE_INTAKE_UNAVAILABLE")
}
