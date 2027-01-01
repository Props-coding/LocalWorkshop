pub mod deployer;
pub mod models;
pub mod scanner;
pub mod server;
pub mod steamcmd;
pub mod storage;
pub mod webview_bridge;
pub mod workshop_api;

use crate::deployer::DeploymentEngine;
use crate::models::APP_VERSION;
use crate::scanner::prune_missing_games;
use crate::server::{build_router, subscribe_from_workshop_page, AppState};
use crate::steamcmd::SteamCMDManager;
use crate::storage::StateStore;
use crate::webview_bridge::WebViewController;
use std::net::TcpListener;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{WebviewUrl, WebviewWindowBuilder};

/// Take the usual port, or any free one. The port is held from here on, so the window can load
/// straight away and nothing else can grab it first.
fn bind_local_port(preferred: u16) -> std::io::Result<TcpListener> {
    let listener = TcpListener::bind(("127.0.0.1", preferred))
        .or_else(|_| TcpListener::bind(("127.0.0.1", 0)))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

pub fn build_app_state() -> AppState {
    let store = StateStore::new();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .user_agent(format!("LocalWorkshop/{}", APP_VERSION))
        .build()
        .expect("Failed to create HTTP client");
    let deployer = Arc::new(DeploymentEngine::new(store.clone()));
    let steamcmd = SteamCMDManager::new(store.clone(), client.clone());
    let webview = WebViewController::new(store.clone());

    prune_missing_games(&store, None);
    let cache_dir = store.resolve_path(&store.config.read().unwrap().cache_dir);
    store.logs.push(
        "DAEMON",
        format!(
            "LocalWorkshop v{} initialized. Cache: {}",
            APP_VERSION,
            cache_dir.display()
        ),
    );

    AppState {
        store,
        deployer,
        steamcmd,
        webview,
        client,
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let state = build_app_state();
    let listener = bind_local_port(48920).expect("No free local port for LocalWorkshop");
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(48920);
    let base_url = format!("http://127.0.0.1:{}", port);
    state.webview.set_api_base_url(base_url.clone());

    let state_for_server = state.clone();
    let state_for_setup = state.clone();
    let base_url_for_setup = base_url.clone();

    // Launch embedded Axum REST + SSE + Frontend server on background Tokio runtime
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Failed to build Tokio runtime");

        rt.block_on(async move {
            // Non-blocking SteamCMD bootstrap on startup
            if !state_for_server.steamcmd.is_ready() {
                let sc = state_for_server.steamcmd.clone();
                tokio::spawn(async move {
                    let _ = sc.ensure_steamcmd().await;
                });
            } else {
                state_for_server.store.logs.push(
                    "READY",
                    format!(
                        "SteamCMD anonymous session standby ({}).",
                        state_for_server.steamcmd.get_binary_path().display()
                    ),
                );
            }

            let router = build_router(state_for_server);
            let listener = tokio::net::TcpListener::from_std(listener)
                .expect("Failed to start the local server");
            let _ = axum::serve(listener, router).await;
        });
    });

    let state_for_clicks = state.clone();
    state.webview.set_subscribe_handler(Arc::new(move |workshop_id, app_id| {
        let st = state_for_clicks.clone();
        tauri::async_runtime::spawn(async move {
            let result = subscribe_from_workshop_page(&st, &workshop_id, app_id.as_deref()).await;
            st.webview.answer_workshop_page(&workshop_id, &result);
        });
    }));

    tauri::Builder::default()
        .setup(move |app| {
            let handle = app.handle().clone();
            state_for_setup
                .webview
                .attach_runtime(handle, base_url_for_setup.clone());

            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let url = url::Url::parse(&format!("{}/?t={}", base_url_for_setup, ts))?;

            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
                .title("LocalWorkshop — Local Mod & SteamCMD Manager")
                .inner_size(1340.0, 860.0)
                .min_inner_size(960.0, 640.0)
                .build()?;

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running LocalWorkshop Tauri application");
}

#[cfg(test)]
mod tests;
