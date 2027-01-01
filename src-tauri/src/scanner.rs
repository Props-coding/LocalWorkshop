use crate::models::{
    normalize_deployment_mode, plain_path, AppMetadataCacheEntry, DeploymentRule, TrackedGame,
};
use crate::storage::{preset_rule, StateStore};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use walkdir::WalkDir;

const SKIP_DIR_NAMES: &[&str] = &[
    "$recycle.bin",
    "system volume information",
    "windows",
    "programdata",
    ".git",
    "node_modules",
    "__pycache__",
    ".venv",
    "venv",
    "steamcmd",
    "monobleedingedge",
    "streamingassets",
    "managed",
    "bepinex",
    "shadercache",
    "paks",
    "_redist",
    "_commonredist",
];

const IGNORED_EXE_PREFIXES: &[&str] = &[
    "unins",
    "vc_redist",
    "vcredist",
    "dxsetup",
    "unitycrashhandler",
    "crashreport",
    "steamcmd",
    "quicksfv",
];

const ENGINE_SUBFOLDER_NAMES: &[&str] = &[
    "steam_settings",
    "settings",
    "bin",
    "bin64",
    "bin32",
    "binaries",
    "win64",
    "win32",
    "x64",
    "x86",
    "x86_64",
    "plugins",
    "thirdparty",
    "steamworks",
    "engine",
    "macos",
    "contents",
];

fn ini_appid_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?im)^\s*app_?id\s*=\s*(\d+)\s*(?:[#;].*)?$").unwrap())
}

fn digits_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b(\d{2,10})\b").unwrap())
}

fn is_engine_subfolder(name: &str) -> bool {
    let low = name.to_lowercase();
    ENGINE_SUBFOLDER_NAMES.contains(&low.as_str())
        || low.ends_with("_data")
        || low.starts_with("steamv")
}

fn is_game_executable_entry(path: &Path) -> bool {
    let fname = match path.file_name().and_then(|s| s.to_str()) {
        Some(n) => n.to_lowercase(),
        None => return false,
    };

    if IGNORED_EXE_PREFIXES.iter().any(|p| fname.starts_with(p)) {
        return false;
    }

    if path.is_dir() && fname.ends_with(".app") {
        // macOS .app bundle
        return true;
    }

    if !path.is_file() {
        return false;
    }

    if fname.ends_with(".exe") || fname.ends_with(".x86_64") || fname.ends_with(".x86") {
        return true;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(path) {
            let mode = meta.permissions().mode();
            if (mode & 0o111) != 0 && !fname.ends_with(".so") && !fname.ends_with(".dylib") {
                return true;
            }
        }
    }

    false
}

fn has_direct_game_exe(dir: &Path) -> bool {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            if is_game_executable_entry(&entry.path()) {
                return true;
            }
        }
    }
    false
}

fn has_game_executable(dir: &Path, max_sub_depth: usize) -> bool {
    for entry in WalkDir::new(dir)
        .max_depth(max_sub_depth)
        .into_iter()
        .filter_entry(|e| {
            let low = e.file_name().to_string_lossy().to_lowercase();
            !SKIP_DIR_NAMES.contains(&low.as_str())
        })
        .flatten()
    {
        if entry.depth() == 0 {
            continue;
        }
        if is_game_executable_entry(entry.path()) {
            return true;
        }
    }
    false
}

fn resolve_game_root(marker_file: &Path, scan_root: &Path) -> PathBuf {
    let scan_root_res = fs::canonicalize(scan_root).unwrap_or_else(|_| scan_root.to_path_buf());
    let cur = marker_file
        .parent()
        .and_then(|p| fs::canonicalize(p).ok())
        .unwrap_or_else(|| marker_file.parent().unwrap_or(scan_root).to_path_buf());

    // 1. Walk upward looking for the closest non-engine ancestor with a direct game executable
    let mut probe = cur.clone();
    while probe != scan_root_res && probe.starts_with(&scan_root_res) {
        let name = probe.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if !is_engine_subfolder(name) && has_direct_game_exe(&probe) {
            return probe;
        }
        match probe.parent() {
            Some(p) => probe = p.to_path_buf(),
            None => break,
        }
    }

    // 2. Fallback: step out of engine/binary subfolders
    let mut probe = cur;
    while probe != scan_root_res && probe.starts_with(&scan_root_res) {
        let name = probe.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if is_engine_subfolder(name) {
            match probe.parent() {
                Some(p) => {
                    probe = p.to_path_buf();
                    continue;
                }
                None => break,
            }
        }
        break;
    }

    probe
}

fn extract_appid_from_file(file_path: &Path) -> Option<String> {
    let meta = fs::metadata(file_path).ok()?;
    if meta.len() > 512 * 1024 {
        return None;
    }
    let content = fs::read_to_string(file_path).ok()?;
    let fname = file_path.file_name()?.to_string_lossy().to_lowercase();

    if fname == "steam_appid.txt" {
        let caps = digits_re().captures(content.trim())?;
        let val = caps.get(1)?.as_str();
        return if val != "0" { Some(val.to_string()) } else { None };
    }

    if fname.ends_with(".ini") {
        let caps = ini_appid_re().captures(&content)?;
        let val = caps.get(1)?.as_str();
        return if val != "0" { Some(val.to_string()) } else { None };
    }

    None
}

pub fn discover_local_game_markers(
    root_dirs: &[String],
    max_depth: usize,
) -> HashMap<String, (PathBuf, PathBuf)> {
    let mut discovered: HashMap<String, (PathBuf, PathBuf)> = HashMap::new();

    for raw_root in root_dirs {
        let trimmed = raw_root.trim();
        if trimmed.is_empty() {
            continue;
        }
        let root_path = if let Some(rest) = trimmed.strip_prefix("~/") {
            dirs::home_dir()
                .map(|h| h.join(rest))
                .unwrap_or_else(|| PathBuf::from(trimmed))
        } else {
            PathBuf::from(trimmed)
        };

        if !root_path.is_dir() {
            continue;
        }

        let mut skip_subtrees: Vec<PathBuf> = Vec::new();

        let mut it = WalkDir::new(&root_path).max_depth(max_depth).into_iter();
        while let Some(entry_res) = it.next() {
            let entry = match entry_res {
                Ok(e) => e,
                Err(_) => continue,
            };

            let path = entry.path();
            if entry.file_type().is_dir() {
                if entry.depth() > 0 {
                    let name_low = entry.file_name().to_string_lossy().to_lowercase();
                    if SKIP_DIR_NAMES.contains(&name_low.as_str()) || name_low.starts_with('.') {
                        it.skip_current_dir();
                        continue;
                    }
                    if skip_subtrees.iter().any(|s| path.starts_with(s)) {
                        it.skip_current_dir();
                        continue;
                    }
                }
                continue;
            }

            let fname = entry.file_name().to_string_lossy().to_lowercase();
            if fname == "steam_appid.txt" || fname.ends_with(".ini") {
                if let Some(app_id) = extract_appid_from_file(path) {
                    let game_dir = resolve_game_root(path, &root_path);
                    if has_game_executable(&game_dir, 3) {
                        discovered
                            .entry(app_id)
                            .or_insert_with(|| (game_dir.clone(), path.to_path_buf()));
                        if entry.depth() >= 1 {
                            if let Some(parent) = path.parent() {
                                if parent != root_path {
                                    skip_subtrees.push(parent.to_path_buf());
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Deduplicate nested game directories (keep shallowest marker per game root)
    let mut items: Vec<(String, (PathBuf, PathBuf))> = discovered.into_iter().collect();
    items.sort_by_key(|(_, (gdir, marker))| {
        let g = fs::canonicalize(gdir).unwrap_or_else(|_| gdir.clone());
        let m = fs::canonicalize(marker).unwrap_or_else(|_| marker.clone());
        (g.components().count(), m.components().count())
    });

    let mut deduped: HashMap<String, (PathBuf, PathBuf)> = HashMap::new();
    let mut accepted_dirs: Vec<PathBuf> = Vec::new();
    for (app_id, (game_dir, marker)) in items {
        let resolved = fs::canonicalize(&game_dir).unwrap_or_else(|_| game_dir.clone());
        if accepted_dirs
            .iter()
            .any(|existing| resolved == *existing || resolved.starts_with(existing))
        {
            continue;
        }
        deduped.insert(app_id, (game_dir, marker));
        accepted_dirs.push(resolved);
    }

    deduped
}

pub async fn resolve_steam_app_details(
    app_id: &str,
    store: &Arc<StateStore>,
    client: &reqwest::Client,
) -> AppMetadataCacheEntry {
    let app_id = app_id.trim();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    if let Ok(man) = store.manifest.read() {
        if let Some(cached) = man.app_metadata_cache.get(app_id) {
            if !cached.title.is_empty()
                && !cached.title.starts_with("Steam App ")
                && now.saturating_sub(cached.cached_at) < 30 * 86400
            {
                return cached.clone();
            }
        }
    }

    let mut title = format!("Steam App {}", app_id);
    let mut header_image = format!(
        "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{}/header.jpg",
        app_id
    );
    let mut short_desc = String::new();

    match client
        .get("https://store.steampowered.com/api/appdetails")
        .query(&[("appids", app_id), ("l", "english")])
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            if let Ok(val) = resp.json::<serde_json::Value>().await {
                if let Some(node) = val.get(app_id) {
                    if node.get("success").and_then(|v| v.as_bool()).unwrap_or(false) {
                        if let Some(data) = node.get("data") {
                            if let Some(n) = data.get("name").and_then(|v| v.as_str()) {
                                if !n.is_empty() {
                                    title = n.to_string();
                                }
                            }
                            if let Some(img) = data.get("header_image").and_then(|v| v.as_str()) {
                                if !img.is_empty() {
                                    header_image = img.to_string();
                                }
                            }
                            if let Some(sd) = data.get("short_description").and_then(|v| v.as_str())
                            {
                                short_desc = sd.to_string();
                            }
                        }
                    }
                }
            }
        }
        Err(exc) => {
            store.logs.push(
                "SCAN",
                format!("Could not fetch store metadata for AppID {}: {}", app_id, exc),
            );
        }
        _ => {}
    }

    let entry = AppMetadataCacheEntry {
        app_id: app_id.to_string(),
        title,
        header_image,
        short_description: short_desc,
        cached_at: now,
    };

    if let Ok(mut man) = store.manifest.write() {
        man.app_metadata_cache
            .insert(app_id.to_string(), entry.clone());
    }
    store.save_manifest();
    entry
}

pub fn prune_missing_games(store: &Arc<StateStore>, discovered_ids: Option<&HashSet<String>>) {
    let mut pruned: Vec<(String, String)> = Vec::new();
    if let Ok(mut man) = store.manifest.write() {
        let keys: Vec<String> = man.games.keys().cloned().collect();
        for app_id in keys {
            let remove = if let Some(game) = man.games.get(&app_id) {
                // A game with subscribed mods is never dropped: an unplugged drive would otherwise
                // wipe the whole mod list for that game.
                if game.is_manual || !game.subscribed_items.is_empty() {
                    false
                } else {
                    let missing_disk = !Path::new(&game.install_path).is_dir()
                        || !Path::new(&game.detect_path).is_file();
                    let missing_scan = discovered_ids
                        .map(|set| !set.contains(&app_id))
                        .unwrap_or(false);
                    missing_disk || missing_scan
                }
            } else {
                false
            };

            if remove {
                if let Some(removed) = man.games.remove(&app_id) {
                    pruned.push((app_id, removed.title));
                }
            }
        }
    }

    if !pruned.is_empty() {
        for (aid, title) in &pruned {
            store.logs.push(
                "SCAN",
                format!(
                    "Pruned uninstalled game \"{}\" (AppID: {}) — folder no longer present.",
                    title, aid
                ),
            );
        }
        store.save_manifest();
    }
}

pub async fn scan_configured_libraries(store: &Arc<StateStore>, client: &reqwest::Client) {
    let roots = store
        .config
        .read()
        .map(|c| c.game_root_dirs.clone())
        .unwrap_or_default();

    store.logs.push(
        "SCAN",
        format!(
            "Scanning {} root path(s) for steam_appid.txt & .ini AppID markers...",
            roots.len()
        ),
    );

    let roots_clone = roots.clone();
    let discovered = tokio::task::spawn_blocking(move || discover_local_game_markers(&roots_clone, 7))
        .await
        .unwrap_or_default();

    let id_set: HashSet<String> = discovered.keys().cloned().collect();
    prune_missing_games(store, Some(&id_set));

    for (app_id, (game_dir, marker_path)) in &discovered {
        let meta = resolve_steam_app_details(app_id, store, client).await;
        let mut title = meta.title.clone();
        if title == format!("Steam App {}", app_id) {
            if let Some(folder_name) = game_dir.file_name().and_then(|s| s.to_str()) {
                title = folder_name.to_string();
            }
        }

        let mut is_new = false;
        let mut new_game_opt: Option<TrackedGame> = None;

        if let Ok(mut man) = store.manifest.write() {
            if let Some(existing) = man.games.get_mut(app_id) {
                existing.install_path = plain_path(&game_dir.to_string_lossy());
                existing.detect_path = marker_path.to_string_lossy().to_string();
                if !existing.is_manual {
                    existing.title = title;
                }
                if !meta.header_image.is_empty() {
                    existing.header_image = meta.header_image;
                }
            } else {
                let game = TrackedGame {
                    app_id: app_id.clone(),
                    title,
                    header_image: meta.header_image,
                    install_path: plain_path(&game_dir.to_string_lossy()),
                    detect_path: marker_path.to_string_lossy().to_string(),
                    is_manual: false,
                    subscribed_items: Vec::new(),
                };
                new_game_opt = Some(game.clone());
                man.games.insert(app_id.clone(), game);
                is_new = true;
            }
        }

        if is_new {
            store.get_rule_for_game(app_id, new_game_opt.as_ref());
        }
    }

    let total = store.manifest.read().map(|m| m.games.len()).unwrap_or(0);
    store.save_manifest();
    store.logs.push(
        "SCAN",
        format!(
            "Scan complete. Detected {} marker(s); tracking {} total game(s).",
            discovered.len(),
            total
        ),
    );
    store.logs.notify_state_changed();
}

pub async fn register_manual_game(
    store: &Arc<StateStore>,
    client: &reqwest::Client,
    app_id: &str,
    install_path: &str,
    title: Option<&str>,
    mode: Option<&str>,
    target_path: Option<&str>,
) -> anyhow::Result<TrackedGame> {
    let clean_app_id: String = app_id.chars().filter(|c| c.is_ascii_digit()).collect();
    if clean_app_id.is_empty() {
        anyhow::bail!("AppID must be numeric (e.g. 108600).");
    }

    let install_dir = store.resolve_path(install_path);
    if install_path.trim().is_empty() || !install_dir.is_dir() {
        anyhow::bail!("That folder doesn't exist. Pick the folder the game is installed in.");
    }
    let meta = resolve_steam_app_details(&clean_app_id, store, client).await;

    let mut resolved_title = title
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| meta.title.clone());

    if resolved_title == format!("Steam App {}", clean_app_id) {
        if let Some(folder_name) = install_dir.file_name().and_then(|s| s.to_str()) {
            resolved_title = folder_name.to_string();
        }
    }

    let existing_subs = store
        .manifest
        .read()
        .ok()
        .and_then(|m| m.games.get(&clean_app_id).map(|g| g.subscribed_items.clone()))
        .unwrap_or_default();

    let marker = install_dir.join("steam_appid.txt");
    let detect_str = if marker.exists() {
        marker.to_string_lossy().to_string()
    } else {
        format!("{} (Manual)", install_dir.to_string_lossy())
    };

    let game = TrackedGame {
        app_id: clean_app_id.clone(),
        title: resolved_title.clone(),
        header_image: meta.header_image,
        install_path: install_dir.to_string_lossy().to_string(),
        detect_path: detect_str,
        is_manual: true,
        subscribed_items: existing_subs,
    };

    if let Ok(mut man) = store.manifest.write() {
        man.games.insert(clean_app_id.clone(), game.clone());
    }

    // No mode picked means "use what this game needs". A picked mode still gets the game's own
    // mods folder unless a target was given too.
    let (preset_mode, preset_target, _) = preset_rule(&clean_app_id, &install_dir);
    let chosen_mode = mode
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| normalize_deployment_mode(Some(m)))
        .unwrap_or(preset_mode);
    let resolved_target = target_path
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| preset_target.to_string_lossy().to_string());

    if let Ok(mut cfg) = store.config.write() {
        cfg.deployment_rules.insert(
            clean_app_id.clone(),
            DeploymentRule {
                mode: chosen_mode,
                target_path: resolved_target,
                auto_update_on_launch: true,
            },
        );
    }

    store.save_config();
    store.save_manifest();
    store.logs.push(
        "DAEMON",
        format!(
            "Registered game \"{}\" (AppID: {}) -> {}",
            resolved_title,
            clean_app_id,
            install_dir.to_string_lossy()
        ),
    );
    store.logs.notify_state_changed();
    Ok(game)
}
