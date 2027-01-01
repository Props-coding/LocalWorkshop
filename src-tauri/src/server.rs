use crate::deployer::DeploymentEngine;
use crate::models::{
    mode_display_label, normalize_deployment_mode, numeric_id, CheckUpdatesRequest, ConfigUpdateRequest,
    DeploymentRule, ManualGameRequest, OpenFolderRequest, ResolveWorkshopRequest,
    RuleUpdateRequest, SubscribeRequest, ToggleModRequest, UpdateAllRequest, WebViewOpenRequest,
    APP_VERSION,
};
use crate::scanner::{register_manual_game, scan_configured_libraries};
use crate::steamcmd::SteamCMDManager;
use crate::storage::StateStore;
use crate::webview_bridge::{open_folder_in_os, WebViewController};
use crate::workshop_api::{
    browse_workshop_catalog, fetch_workshop_tag_groups, resolve_workshop_item, search_steam_games,
};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use rust_embed::Embed;
use serde::Deserialize;
use serde_json::{json, Value};
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

#[derive(Embed)]
#[folder = "../frontend"]
struct FrontendAssets;

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<StateStore>,
    pub deployer: Arc<DeploymentEngine>,
    pub steamcmd: Arc<SteamCMDManager>,
    pub webview: Arc<WebViewController>,
    pub client: reqwest::Client,
}

/// The API can start programs, copy files and read the Steam key, so only LocalWorkshop's own
/// window may use it. Without this, any website open in a browser could call it in the background.
///
/// * `Host` must be this exact address, which stops a site from pointing its own domain at us.
/// * `Origin` and `Sec-Fetch-Site` are set by the browser, and a page cannot fake them.
pub fn request_is_ours(headers: &HeaderMap, own_url: &str) -> bool {
    let own_host = own_url.trim_start_matches("http://").trim_end_matches('/');
    let text = |name: &str| headers.get(name).map(|v| v.to_str().unwrap_or("?"));

    if text("host") != Some(own_host) {
        return false;
    }
    if text("origin").is_some_and(|o| o.trim_start_matches("http://") != own_host) {
        return false;
    }
    !matches!(text("sec-fetch-site"), Some("cross-site" | "same-site"))
}

const PAGE_POLICY: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; \
     style-src 'self' 'unsafe-inline'; img-src 'self' https: data:; object-src 'none'; \
     base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

async fn guard_and_headers(
    State(st): State<AppState>,
    req: axum::extract::Request,
    next: Next,
) -> Response {
    let path = req.uri().path().to_string();
    if path.starts_with("/api/") && !request_is_ours(req.headers(), &st.webview.get_api_base_url()) {
        return err_json(StatusCode::FORBIDDEN, "Only the LocalWorkshop window can use this.")
            .into_response();
    }

    let mut resp = next.run(req).await;
    if path == "/" || path.starts_with("/static/") {
        let headers = resp.headers_mut();
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
        );
        headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(PAGE_POLICY),
        );
    }
    resp
}

/// Steam app IDs end up in file paths and SteamCMD scripts, so only plain numbers get through.
fn valid_app_id(raw: &str) -> Result<String, (StatusCode, Json<Value>)> {
    numeric_id(raw)
        .ok_or_else(|| err_json(StatusCode::BAD_REQUEST, "A Steam AppID is a number, like 294100."))
}

fn err_json(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "detail": msg.into() })))
}

// --- Static Embedded Frontend ---

async fn serve_index() -> impl IntoResponse {
    match FrontendAssets::get("index.html") {
        Some(file) => (
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            file.data.into_owned(),
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "Frontend index.html not found").into_response(),
    }
}

async fn serve_static(AxumPath(path): AxumPath<String>) -> impl IntoResponse {
    let clean = path.trim_start_matches('/');
    match FrontendAssets::get(clean) {
        Some(file) => {
            let mime = mime_guess::from_path(clean).first_or_octet_stream();
            (
                [(header::CONTENT_TYPE, mime.as_ref().to_string())],
                file.data.into_owned(),
            )
                .into_response()
        }
        None => (StatusCode::NOT_FOUND, "Not found").into_response(),
    }
}

// --- Health, Config, State, Manifest ---

async fn api_health(State(st): State<AppState>) -> Json<Value> {
    let (tracked_games, total_mods) = st
        .store
        .manifest
        .read()
        .map(|m| {
            let mods: usize = m.games.values().map(|g| g.subscribed_items.len()).sum();
            (m.games.len(), mods)
        })
        .unwrap_or((0, 0));
    let api_key_configured = st
        .store
        .config
        .read()
        .map(|c| !c.steam_web_api_key.trim().is_empty())
        .unwrap_or(false);

    Json(json!({
        "status": "ok",
        "service": "LocalWorkshop",
        "version": APP_VERSION,
        "steamcmd_ready": st.steamcmd.is_ready(),
        "steamcmd_bootstrapping": st.steamcmd.is_bootstrapping(),
        "steamcmd_path": st.steamcmd.get_binary_path().to_string_lossy(),
        "api_key_configured": api_key_configured,
        "tracked_games": tracked_games,
        "subscribed_mods": total_mods,
        "api_base_url": st.webview.get_api_base_url(),
    }))
}

async fn api_get_state(State(st): State<AppState>) -> Json<Value> {
    let cfg = st.store.config.read().unwrap().clone();
    let api_key_configured = !cfg.steam_web_api_key.trim().is_empty();
    Json(json!({
        "version": APP_VERSION,
        "steamcmdReady": st.steamcmd.is_ready(),
        "steamcmdBootstrapping": st.steamcmd.is_bootstrapping(),
        "apiKeyConfigured": api_key_configured,
        "apiBaseUrl": st.webview.get_api_base_url(),
        "webviewSupported": st.webview.is_webview_supported(),
        "config": cfg,
        "games": st.store.build_frontend_games_payload(),
        "logs": st.store.logs.list_logs(),
    }))
}

async fn api_get_manifest(State(st): State<AppState>) -> Json<Value> {
    let man = st.store.manifest.read().unwrap().clone();
    Json(serde_json::to_value(man).unwrap_or_else(|_| json!({})))
}

async fn api_get_config(State(st): State<AppState>) -> Json<Value> {
    let cfg = st.store.config.read().unwrap().clone();
    Json(serde_json::to_value(cfg).unwrap_or_else(|_| json!({})))
}

async fn api_update_config(
    State(st): State<AppState>,
    Json(req): Json<ConfigUpdateRequest>,
) -> Json<Value> {
    {
        let mut cfg = st.store.config.write().unwrap();
        if let Some(roots) = req.game_root_dirs {
            cfg.game_root_dirs = roots
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        }
        if let Some(key) = req.steam_web_api_key {
            cfg.steam_web_api_key = key.trim().to_string();
        }
        if let Some(sc) = req.steamcmd_path {
            if !sc.trim().is_empty() {
                cfg.steamcmd_path = sc.trim().to_string();
            }
        }
        if let Some(gmad) = req.gmad_path {
            cfg.gmad_path = gmad.trim().to_string();
        }
        if let Some(cache) = req.cache_dir {
            if !cache.trim().is_empty() {
                cfg.cache_dir = cache.trim().to_string();
            }
        }
    }
    let cache_dir = st.store.resolve_path(&st.store.config.read().unwrap().cache_dir);
    let _ = std::fs::create_dir_all(cache_dir);
    st.store.save_config();
    st.store.save_manifest();
    st.store.logs.push("DAEMON", "Updated config.json settings.");
    st.store.logs.notify_state_changed();
    let cfg = st.store.config.read().unwrap().clone();
    Json(json!({ "ok": true, "config": cfg }))
}

async fn api_bootstrap_steamcmd(State(st): State<AppState>) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    match st.steamcmd.ensure_steamcmd().await {
        Ok(path) => Ok(Json(json!({ "ok": true, "steamcmd_path": path.to_string_lossy() }))),
        Err(e) => Err(err_json(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
    }
}

// --- Scanner & Game Management ---

async fn api_scan_games(State(st): State<AppState>) -> Json<Value> {
    scan_configured_libraries(&st.store, &st.client).await;
    Json(json!({
        "ok": true,
        "games": st.store.build_frontend_games_payload(),
    }))
}

#[derive(Deserialize)]
struct SearchGamesQuery {
    #[serde(default)]
    q: String,
}

async fn api_search_games(
    State(st): State<AppState>,
    Query(query): Query<SearchGamesQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    match search_steam_games(&query.q, &st.client).await {
        Ok(items) => Ok(Json(json!({ "ok": true, "items": items }))),
        Err(e) => Err(err_json(StatusCode::BAD_GATEWAY, format!("Steam store search failed: {}", e))),
    }
}

async fn api_pick_folder(State(st): State<AppState>) -> Json<Value> {
    let wv = st.webview.clone();
    let chosen = tokio::task::spawn_blocking(move || wv.pick_folder())
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    Json(json!({ "ok": true, "path": chosen }))
}

async fn api_register_manual_game(
    State(st): State<AppState>,
    Json(req): Json<ManualGameRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    match register_manual_game(
        &st.store,
        &st.client,
        &req.app_id,
        &req.install_path,
        req.title.as_deref(),
        req.mode.as_deref(),
        req.target_path.as_deref(),
    )
    .await
    {
        Ok(game) => Ok(Json(json!({
            "ok": true,
            "app_id": game.app_id,
            "games": st.store.build_frontend_games_payload(),
        }))),
        Err(e) => Err(err_json(StatusCode::BAD_REQUEST, e.to_string())),
    }
}

async fn api_remove_game(
    State(st): State<AppState>,
    AxumPath(app_id): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let removed = st.store.manifest.write().unwrap().games.remove(&app_id);
    match removed {
        Some(g) => {
            st.store.save_manifest();
            st.store.logs.push(
                "DAEMON",
                format!("Removed game \"{}\" (AppID {}) from manifest.", g.title, app_id),
            );
            st.store.logs.notify_state_changed();
            Ok(Json(json!({
                "ok": true,
                "games": st.store.build_frontend_games_payload(),
            })))
        }
        None => Err(err_json(StatusCode::NOT_FOUND, format!("AppID {} not found.", app_id))),
    }
}

// --- Workshop Metadata & Browse ---

async fn api_resolve_workshop(
    State(st): State<AppState>,
    Json(req): Json<ResolveWorkshopRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    match resolve_workshop_item(&req.url_or_id, Some(&st.store), &st.client).await {
        Ok(details) => Ok(Json(details)),
        Err(e) => Err(err_json(StatusCode::NOT_FOUND, e.to_string())),
    }
}

#[derive(Deserialize)]
struct TagsQuery {
    appid: String,
}

async fn api_workshop_tags(
    State(st): State<AppState>,
    Query(q): Query<TagsQuery>,
) -> Json<Value> {
    let groups = fetch_workshop_tag_groups(&q.appid, &st.client).await;
    Json(json!({
        "ok": true,
        "app_id": q.appid,
        "groups": groups,
    }))
}

#[derive(Deserialize)]
struct BrowseQuery {
    appid: String,
    #[serde(default)]
    search_text: String,
    #[serde(default = "default_popular")]
    query_type: String,
    #[serde(default)]
    tag: String,
    #[serde(default)]
    required_tags: String,
    #[serde(default)]
    excluded_tags: String,
    #[serde(default = "default_page")]
    page: u32,
}
fn default_popular() -> String { "popular".to_string() }
fn default_page() -> u32 { 1 }

async fn api_browse_workshop(
    State(st): State<AppState>,
    Query(q): Query<BrowseQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut req_tags: Vec<String> = q
        .required_tags
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
        .collect();
    if req_tags.is_empty() && !q.tag.trim().is_empty() && !q.tag.trim().eq_ignore_ascii_case("all") {
        req_tags.push(q.tag.trim().to_string());
    }
    let exc_tags: Vec<String> = q
        .excluded_tags
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    match browse_workshop_catalog(
        &st.store,
        &st.client,
        &q.appid,
        &q.search_text,
        &q.query_type,
        &req_tags,
        &exc_tags,
        q.page,
    )
    .await
    {
        Ok(val) => Ok(Json(val)),
        Err(e) => Err(err_json(StatusCode::BAD_GATEWAY, e.to_string())),
    }
}

// --- SteamCMD Subscribe, Toggle, Update, Unsubscribe ---

struct ResolvedSubscription {
    details: Value,
    workshop_id: String,
    app_id: String,
    title: String,
    children: usize,
}

async fn resolve_subscription(
    st: &AppState,
    workshop_id: &str,
    app_id: Option<&str>,
) -> Result<ResolvedSubscription, (StatusCode, Json<Value>)> {
    let details = resolve_workshop_item(workshop_id, Some(&st.store), &st.client)
        .await
        .map_err(|e| err_json(StatusCode::NOT_FOUND, e.to_string()))?;
    let text = |key: &str| details.get(key).and_then(|v| v.as_str()).unwrap_or("").to_string();

    // Steam's own answer wins: a page can only guess which game an item belongs to.
    let app_id = numeric_id(&text("consumer_app_id"))
        .or_else(|| app_id.and_then(numeric_id))
        .ok_or_else(|| {
            err_json(
                StatusCode::BAD_REQUEST,
                "Steam didn't say which game this item is for. Select the game first.",
            )
        })?;
    let children = details
        .get("children_ids")
        .and_then(|v| v.as_array())
        .map(|a| a.len())
        .unwrap_or(0);

    Ok(ResolvedSubscription {
        workshop_id: text("publishedfileid"),
        title: text("title"),
        app_id,
        children,
        details,
    })
}

fn start_subscription(st: &AppState, sub: &ResolvedSubscription) {
    let steamcmd = st.steamcmd.clone();
    let deployer = st.deployer.clone();
    let (details, wid, app) = (sub.details.clone(), sub.workshop_id.clone(), sub.app_id.clone());
    let is_collection = sub.children > 0;
    let logs = st.store.logs.clone();
    tokio::spawn(async move {
        let outcome = if is_collection {
            steamcmd
                .subscribe_collection(&details, Some(&app), &deployer)
                .await
                .map(|_| ())
        } else {
            steamcmd
                .subscribe_and_download(&wid, Some(&app), &deployer)
                .await
                .map(|_| ())
        };
        if let Err(e) = outcome {
            logs.push("STEAMCMD", format!("Item {}: {}", wid, e));
            logs.notify_state_changed();
        }
    });
}

/// Subscribe from the Steam Workshop window. Returns the text its banner shows.
pub async fn subscribe_from_workshop_page(
    st: &AppState,
    workshop_id: &str,
    app_id: Option<&str>,
) -> Result<String, String> {
    let sub = resolve_subscription(st, workshop_id, app_id)
        .await
        .map_err(|(_, body)| body.0["detail"].as_str().unwrap_or("Steam didn't answer.").to_string())?;
    start_subscription(st, &sub);
    Ok(if sub.children > 0 {
        format!("{} ({} mods)", sub.title, sub.children)
    } else {
        sub.title
    })
}

async fn api_subscribe_workshop(
    State(st): State<AppState>,
    Json(req): Json<SubscribeRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let sub = resolve_subscription(&st, &req.workshop_id, req.app_id.as_deref()).await?;
    let is_collection = sub.children > 0;

    if req.background {
        start_subscription(&st, &sub);
        return Ok(Json(json!({
            "ok": true,
            "queued": true,
            "is_collection": is_collection,
            "item_count": sub.children.max(1),
            "workshop_id": sub.workshop_id,
            "app_id": sub.app_id,
            "title": sub.title,
        })));
    }

    let failed = |e: anyhow::Error| err_json(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    if is_collection {
        let count = st
            .steamcmd
            .subscribe_collection(&sub.details, Some(&sub.app_id), &st.deployer)
            .await
            .map_err(failed)?;
        return Ok(Json(json!({
            "ok": true,
            "queued": false,
            "is_collection": true,
            "item_count": count,
            "games": st.store.build_frontend_games_payload(),
        })));
    }
    let item = st
        .steamcmd
        .subscribe_and_download(&sub.workshop_id, Some(&sub.app_id), &st.deployer)
        .await
        .map_err(failed)?;
    Ok(Json(json!({
        "ok": true,
        "queued": false,
        "is_collection": false,
        "item": item,
        "games": st.store.build_frontend_games_payload(),
    })))
}

async fn api_toggle_workshop_item(
    State(st): State<AppState>,
    AxumPath(workshop_id): AxumPath<String>,
    Json(req): Json<ToggleModRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    match st
        .steamcmd
        .toggle_item_enabled(&workshop_id, req.enabled, req.app_id.as_deref(), &st.deployer)
        .await
    {
        Ok(Some(item)) => Ok(Json(json!({
            "ok": true,
            "workshop_id": item.publishedfileid,
            "enabled": item.enabled,
            "games": st.store.build_frontend_games_payload(),
        }))),
        Ok(None) => Err(err_json(
            StatusCode::NOT_FOUND,
            format!("Workshop item {} is not subscribed.", workshop_id),
        )),
        Err(e) => Err(err_json(StatusCode::CONFLICT, e.to_string())),
    }
}

async fn api_check_updates(
    State(st): State<AppState>,
    Json(req): Json<CheckUpdatesRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut summary = st
        .steamcmd
        .check_updates(req.app_id.as_deref())
        .await
        .map_err(|e| err_json(StatusCode::BAD_GATEWAY, e.to_string()))?;
    if let Some(obj) = summary.as_object_mut() {
        obj.insert("ok".to_string(), json!(true));
        obj.insert("games".to_string(), json!(st.store.build_frontend_games_payload()));
    }
    Ok(Json(summary))
}

async fn api_update_all(
    State(st): State<AppState>,
    Json(req): Json<UpdateAllRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if req.background {
        let sc = st.steamcmd.clone();
        let dep = st.deployer.clone();
        let app_c = req.app_id.clone();
        tokio::spawn(async move {
            let _ = sc.update_all_outdated(app_c.as_deref(), &dep).await;
        });
        return Ok(Json(json!({ "ok": true, "queued": true })));
    }
    let mut summary = st
        .steamcmd
        .update_all_outdated(req.app_id.as_deref(), &st.deployer)
        .await
        .map_err(|e| err_json(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if let Some(obj) = summary.as_object_mut() {
        obj.insert("ok".to_string(), json!(true));
        obj.insert("queued".to_string(), json!(false));
        obj.insert("games".to_string(), json!(st.store.build_frontend_games_payload()));
    }
    Ok(Json(summary))
}

#[derive(Deserialize)]
struct UnsubQuery {
    app_id: Option<String>,
}

async fn api_unsubscribe_workshop(
    State(st): State<AppState>,
    AxumPath(workshop_id): AxumPath<String>,
    Query(q): Query<UnsubQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let removed = st
        .steamcmd
        .unsubscribe_item(&workshop_id, q.app_id.as_deref(), &st.deployer, true);
    if !removed {
        return Err(err_json(
            StatusCode::NOT_FOUND,
            format!("Workshop item {} is not subscribed.", workshop_id),
        ));
    }
    Ok(Json(json!({
        "ok": true,
        "workshop_id": workshop_id,
        "games": st.store.build_frontend_games_payload(),
    })))
}

// --- Deployment Rules & Folders ---

async fn api_update_rule(
    State(st): State<AppState>,
    AxumPath(app_id): AxumPath<String>,
    Json(req): Json<RuleUpdateRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let app_id = valid_app_id(&app_id)?;
    let target = req.target_path.trim().to_string();
    if target.is_empty() {
        return Err(err_json(
            StatusCode::BAD_REQUEST,
            "Target deployment path cannot be empty.",
        ));
    }
    let canonical = normalize_deployment_mode(Some(&req.mode));
    let rule = DeploymentRule {
        mode: canonical.clone(),
        target_path: target.clone(),
        auto_update_on_launch: req.auto_update_on_launch,
    };
    st.store
        .config
        .write()
        .unwrap()
        .deployment_rules
        .insert(app_id.clone(), rule.clone());
    st.store.save_config();

    let title = st
        .store
        .manifest
        .read()
        .ok()
        .and_then(|m| m.games.get(&app_id).map(|g| g.title.clone()))
        .unwrap_or_else(|| format!("AppID {}", app_id));

    st.store.logs.push(
        "DAEMON",
        format!("Saved deployment rule for {}: [{}] -> {}", title, canonical, target),
    );
    st.store.logs.notify_state_changed();

    Ok(Json(json!({
        "ok": true,
        "app_id": app_id,
        "rule": rule,
        "modeLabel": mode_display_label(&canonical),
        "games": st.store.build_frontend_games_payload(),
    })))
}

async fn api_deploy_game(
    State(st): State<AppState>,
    AxumPath(app_id): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let dep = st.deployer.clone();
    let aid_c = app_id.clone();
    let mut res = tokio::task::spawn_blocking(move || dep.deploy_game(&aid_c))
        .await
        .map_err(|e| err_json(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| err_json(StatusCode::NOT_FOUND, e.to_string()))?;

    if let Some(obj) = res.as_object_mut() {
        obj.insert("ok".to_string(), json!(true));
        obj.insert("games".to_string(), json!(st.store.build_frontend_games_payload()));
    }
    Ok(Json(res))
}

async fn api_open_folder(
    State(st): State<AppState>,
    Json(req): Json<OpenFolderRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    valid_app_id(&req.app_id)?;
    let mut target_opt: Option<PathBuf> = None;

    if let Some(ref wid) = req.workshop_id {
        if let Ok(man) = st.store.manifest.read() {
            if let Some(g) = man.games.get(&req.app_id) {
                if let Some(m) = g.subscribed_items.iter().find(|m| m.publishedfileid == *wid) {
                    if !m.deployed_target_path.is_empty() && PathBuf::from(&m.deployed_target_path).exists() {
                        target_opt = Some(PathBuf::from(&m.deployed_target_path));
                    } else if !m.local_cache_path.is_empty() && PathBuf::from(&m.local_cache_path).exists() {
                        target_opt = Some(PathBuf::from(&m.local_cache_path));
                    }
                }
            }
        }
    }

    let target = target_opt.unwrap_or_else(|| {
        let rule = st.store.get_rule_for_game(&req.app_id, None);
        let p = st.store.resolve_path(&rule.target_path);
        let _ = std::fs::create_dir_all(&p);
        p
    });

    let opened = open_folder_in_os(&target);
    st.store
        .logs
        .push("DAEMON", format!("Resolved folder path: {}", target.display()));
    Ok(Json(json!({ "ok": true, "opened": opened, "path": target.to_string_lossy() })))
}

// --- Steam Workshop window ---

async fn api_open_webview(
    State(st): State<AppState>,
    Json(req): Json<WebViewOpenRequest>,
) -> Json<Value> {
    Json(st.webview.open_workshop_window(&req.app_id, req.url.as_deref()))
}

// --- Logs & SSE Stream ---

async fn api_get_logs(State(st): State<AppState>) -> Json<Value> {
    Json(json!({ "logs": st.store.logs.list_logs() }))
}

async fn api_clear_logs(State(st): State<AppState>) -> Json<Value> {
    st.store.logs.clear();
    Json(json!({ "ok": true }))
}

async fn api_stream_logs(
    State(st): State<AppState>,
) -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>> {
    let rx = st.store.logs.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(|msg| match msg {
        Ok(val) => Some(Ok(Event::default().data(val.to_string()))),
        Err(_) => None,
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(serve_index))
        .route("/static/{*path}", get(serve_static))
        .route("/api/health", get(api_health))
        .route("/api/state", get(api_get_state))
        .route("/api/manifest", get(api_get_manifest))
        .route("/api/config", get(api_get_config).put(api_update_config))
        .route("/api/steamcmd/bootstrap", post(api_bootstrap_steamcmd))
        .route("/api/scan", get(api_scan_games))
        .route("/api/games/search", get(api_search_games))
        .route("/api/games/manual", post(api_register_manual_game))
        .route("/api/games/{app_id}", delete(api_remove_game))
        .route("/api/system/pick-folder", post(api_pick_folder))
        .route("/api/workshop/resolve", post(api_resolve_workshop))
        .route("/api/workshop/tags", get(api_workshop_tags))
        .route("/api/workshop/browse", get(api_browse_workshop))
        .route("/api/workshop/subscribe", post(api_subscribe_workshop))
        .route("/api/workshop/{workshop_id}/toggle", post(api_toggle_workshop_item))
        .route("/api/workshop/check-updates", post(api_check_updates))
        .route("/api/workshop/update-all", post(api_update_all))
        .route("/api/workshop/{workshop_id}", delete(api_unsubscribe_workshop))
        .route("/api/rules/{app_id}", put(api_update_rule))
        .route("/api/deploy/{app_id}", post(api_deploy_game))
        .route("/api/open-folder", post(api_open_folder))
        .route("/api/webview/open", post(api_open_webview))
        .route("/api/logs", get(api_get_logs).delete(api_clear_logs))
        .route("/api/logs/stream", get(api_stream_logs))
        .layer(middleware::from_fn_with_state(state.clone(), guard_and_headers))
        .with_state(state)
}
