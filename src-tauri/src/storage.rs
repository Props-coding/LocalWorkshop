use crate::models::{
    mode_display_label, normalize_deployment_mode, plain_path, AppConfig, DeploymentRule, LogEntry,
    TrackedGame, WorkshopManifest,
};
use chrono::Local;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use tokio::sync::broadcast;

#[derive(Clone)]
pub struct LogBus {
    logs: Arc<RwLock<VecDeque<LogEntry>>>,
    tx: broadcast::Sender<Value>,
}

impl LogBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(256);
        Self {
            logs: Arc::new(RwLock::new(VecDeque::with_capacity(500))),
            tx,
        }
    }

    pub fn push(&self, tag: &str, text: impl Into<String>) -> LogEntry {
        let entry = LogEntry {
            time: Local::now().format("%H:%M:%S").to_string(),
            tag: tag.to_uppercase(),
            text: text.into(),
        };
        if let Ok(mut guard) = self.logs.write() {
            if guard.len() >= 500 {
                guard.pop_front();
            }
            guard.push_back(entry.clone());
        }
        let _ = self.tx.send(json!({ "type": "log", "entry": entry }));
        entry
    }

    pub fn notify_state_changed(&self) {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let _ = self.tx.send(json!({ "type": "state_changed", "ts": ts }));
    }

    pub fn list_logs(&self) -> Vec<LogEntry> {
        self.logs
            .read()
            .map(|g| g.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.logs.write() {
            guard.clear();
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.tx.subscribe()
    }
}

pub fn default_game_roots() -> Vec<String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    let home = dirs::home_dir();

    #[cfg(target_os = "windows")]
    {
        candidates.push(PathBuf::from(r"C:\Games"));
        candidates.push(PathBuf::from(r"D:\Games"));
        candidates.push(PathBuf::from(r"E:\Games"));
        candidates.push(PathBuf::from(r"C:\Program Files (x86)\Steam\steamapps\common"));
        candidates.push(PathBuf::from(r"D:\SteamLibrary\steamapps\common"));
        candidates.push(PathBuf::from(r"C:\GOG Games"));
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(h) = &home {
            candidates.push(h.join("Games"));
            candidates.push(h.join("Library/Application Support/Steam/steamapps/common"));
            candidates.push(h.join("Applications"));
        }
        candidates.push(PathBuf::from("/Applications"));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(h) = &home {
            candidates.push(h.join("Games"));
            candidates.push(h.join(".local/share/Steam/steamapps/common"));
            candidates.push(h.join(".steam/steam/steamapps/common"));
        }
    }

    let existing: Vec<String> = candidates
        .iter()
        .filter(|p| p.is_dir())
        .map(|p| p.to_string_lossy().to_string())
        .collect();

    if !existing.is_empty() {
        existing
    } else if let Some(h) = home {
        vec![h.join("Games").to_string_lossy().to_string()]
    } else {
        vec!["./Games".to_string()]
    }
}

fn determine_base_dir() -> PathBuf {
    // Use portable directory if `data/config.json` already exists next to cwd or executable
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join("data").join("config.json").exists() {
            return cwd;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            if exe_dir.join("data").join("config.json").exists() {
                return exe_dir.to_path_buf();
            }
        }
    }
    // Otherwise use standard OS app data directory (ideal for packaged .exe / .dmg / .AppImage)
    if let Some(data_dir) = dirs::data_local_dir() {
        return data_dir.join("LocalWorkshop");
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Where a game expects its mods and how they must be placed there. The last value is true when
/// the game needs something other than plain folders in `<install>/Mods`.
pub fn preset_rule(app_id: &str, install_dir: &Path) -> (String, PathBuf, bool) {
    let install_dir = install_dir.to_path_buf();
    let (mode, target, special) = match app_id {
        "550" => ("flat_copy", install_dir.join("left4dead2").join("addons"), true),
        "4000" => ("gma_extract", install_dir.join("garrysmod").join("addons"), true),
        "108600" => {
            let home = dirs::home_dir().unwrap_or_else(|| install_dir.clone());
            ("direct_copy", home.join("Zomboid").join("mods"), true)
        }
        "294100" => ("direct_copy", install_dir.join("Mods"), false),
        "431960" => (
            "direct_copy",
            install_dir.join("projects").join("myprojects"),
            true,
        ),
        "255710" => {
            let base = dirs::data_local_dir().unwrap_or_else(|| install_dir.clone());
            (
                "direct_copy",
                base.join("Colossal Order")
                    .join("Cities_Skylines")
                    .join("Addons")
                    .join("Mods"),
                true,
            )
        }
        "1062090" => {
            let docs = dirs::document_dir().unwrap_or_else(|| install_dir.clone());
            ("direct_copy", docs.join("Timberborn").join("Mods"), true)
        }
        _ if install_dir.join("steam_settings").is_dir() => (
            "symlink",
            install_dir.join("steam_settings").join("mods"),
            true,
        ),
        _ => ("direct_copy", install_dir.join("Mods"), false),
    };
    (normalize_deployment_mode(Some(mode)), target, special)
}

/// Read a JSON file, or explain why not. An unreadable file is copied aside before defaults
/// replace it, so a damaged mod list can still be recovered.
fn load_json<T: serde::de::DeserializeOwned>(path: &Path, logs: &LogBus) -> Option<T> {
    if !path.exists() {
        return None;
    }
    let parsed = fs::read_to_string(path)
        .map_err(|e| e.to_string())
        .and_then(|raw| serde_json::from_str::<T>(&raw).map_err(|e| e.to_string()));
    match parsed {
        Ok(value) => Some(value),
        Err(reason) => {
            let backup = path.with_extension("json.bad");
            let _ = fs::copy(path, &backup);
            logs.push(
                "DAEMON",
                format!(
                    "Could not read {} ({}). Started fresh; the old file is kept as {}.",
                    path.display(),
                    reason,
                    backup.display()
                ),
            );
            None
        }
    }
}

const RULES_VERSION: u32 = 2;

pub struct StateStore {
    pub base_dir: PathBuf,
    pub config_path: PathBuf,
    pub manifest_path: PathBuf,
    pub logs: LogBus,
    pub config: RwLock<AppConfig>,
    pub manifest: RwLock<WorkshopManifest>,
}

impl StateStore {
    pub fn new() -> Arc<Self> {
        Self::open(determine_base_dir())
    }

    pub fn open(base_dir: PathBuf) -> Arc<Self> {
        let data_dir = base_dir.join("data");
        let config_path = data_dir.join("config.json");
        let manifest_path = data_dir.join("workshop_manifest.json");
        let logs = LogBus::new();

        let _ = fs::create_dir_all(&data_dir);

        let config = load_json::<AppConfig>(&config_path, &logs).unwrap_or_else(|| AppConfig {
            game_root_dirs: default_game_roots(),
            rules_version: RULES_VERSION,
            ..AppConfig::default()
        });
        let manifest =
            load_json::<WorkshopManifest>(&manifest_path, &logs).unwrap_or_else(|| WorkshopManifest {
                cache_root: config.cache_dir.clone(),
                ..WorkshopManifest::default()
            });

        let store = Arc::new(Self {
            base_dir,
            config_path,
            manifest_path,
            logs,
            config: RwLock::new(config),
            manifest: RwLock::new(manifest),
        });

        store.tidy_loaded_state();
        store.upgrade_saved_rules();

        let cache_path = store.resolve_path(&store.config.read().unwrap().cache_dir);
        let _ = fs::create_dir_all(&cache_path);
        store.save_config();
        store.save_manifest();
        store
    }

    /// Downloads don't survive a restart, so anything still marked "downloading" was cut off.
    fn tidy_loaded_state(&self) {
        let mut interrupted = 0;
        if let Ok(mut man) = self.manifest.write() {
            for game in man.games.values_mut() {
                game.install_path = plain_path(&game.install_path);
                for item in &mut game.subscribed_items {
                    item.deployed_target_path = plain_path(&item.deployed_target_path);
                    if item.status == "downloading" {
                        item.status = "error".to_string();
                        item.error_message =
                            "LocalWorkshop closed before this finished. Press Retry.".to_string();
                        interrupted += 1;
                    }
                }
            }
        }
        if let Ok(mut cfg) = self.config.write() {
            for rule in cfg.deployment_rules.values_mut() {
                rule.target_path = plain_path(&rule.target_path);
            }
        }
        if interrupted > 0 {
            self.logs.push(
                "DAEMON",
                format!("{} download(s) were interrupted last time and can be retried.", interrupted),
            );
        }
    }

    /// Version 1 saved "copy into <install>/Mods" for every game, including games that never look
    /// there (Left 4 Dead 2, Project Zomboid, Wallpaper Engine). Move those to the right preset once.
    fn upgrade_saved_rules(&self) {
        let installs: Vec<(String, String, PathBuf)> = match self.manifest.read() {
            Ok(man) => man
                .games
                .values()
                .map(|g| (g.app_id.clone(), g.title.clone(), PathBuf::from(&g.install_path)))
                .collect(),
            Err(_) => return,
        };
        let Ok(mut cfg) = self.config.write() else { return };
        if cfg.rules_version >= RULES_VERSION {
            return;
        }
        for (app_id, title, install_dir) in installs {
            let (mode, target, special) = preset_rule(&app_id, &install_dir);
            let Some(rule) = cfg.deployment_rules.get_mut(&app_id) else { continue };
            let saved = Path::new(&rule.target_path);
            let is_v1_default = rule.mode == "direct_copy"
                && saved.starts_with(&install_dir)
                && saved.file_name().is_some_and(|n| n == "Mods");
            if special && is_v1_default && saved != target {
                rule.mode = mode;
                rule.target_path = target.to_string_lossy().to_string();
                self.logs.push(
                    "DAEMON",
                    format!("{} now deploys mods to {}", title, rule.target_path),
                );
            }
        }
        cfg.rules_version = RULES_VERSION;
    }

    pub fn resolve_path(&self, raw: &str) -> PathBuf {
        let trimmed = raw.trim();
        let expanded = if let Some(rest) = trimmed.strip_prefix("~/") {
            if let Some(h) = dirs::home_dir() {
                h.join(rest)
            } else {
                PathBuf::from(trimmed)
            }
        } else {
            PathBuf::from(trimmed)
        };

        if expanded.is_absolute() {
            expanded
        } else {
            self.base_dir.join(expanded.strip_prefix(".").unwrap_or(&expanded))
        }
    }

    fn atomic_write(&self, target: &Path, value: &impl serde::Serialize) {
        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json_str) = serde_json::to_string_pretty(value) {
            let tmp = target.with_extension("json.tmp");
            if let Err(e) = fs::write(&tmp, json_str).and_then(|_| fs::rename(&tmp, target)) {
                self.logs
                    .push("DAEMON", format!("Could not save {}: {}", target.display(), e));
            }
        }
    }

    pub fn save_config(&self) {
        if let Ok(cfg) = self.config.read() {
            self.atomic_write(&self.config_path, &*cfg);
        }
    }

    pub fn save_manifest(&self) {
        let cache_dir = self.config.read().map(|c| c.cache_dir.clone()).unwrap_or_else(|_| "./cache".to_string());
        if let Ok(mut man) = self.manifest.write() {
            man.cache_root = cache_dir;
            self.atomic_write(&self.manifest_path, &*man);
        }
    }

    pub fn get_rule_for_game(&self, app_id: &str, game_opt: Option<&TrackedGame>) -> DeploymentRule {
        if let Ok(cfg) = self.config.read() {
            if let Some(rule) = cfg.deployment_rules.get(app_id) {
                return rule.clone();
            }
        }

        let install_dir = if let Some(g) = game_opt {
            PathBuf::from(&g.install_path)
        } else if let Ok(man) = self.manifest.read() {
            man.games
                .get(app_id)
                .map(|g| PathBuf::from(&g.install_path))
                .unwrap_or_else(|| self.base_dir.join("cache").join(app_id))
        } else {
            self.base_dir.join("cache").join(app_id)
        };

        let (mode, target, _) = preset_rule(app_id, &install_dir);

        let rule = DeploymentRule {
            mode,
            target_path: target.to_string_lossy().to_string(),
            auto_update_on_launch: true,
        };

        if let Ok(mut cfg) = self.config.write() {
            cfg.deployment_rules.insert(app_id.to_string(), rule.clone());
        }
        self.save_config();
        rule
    }

    pub fn build_frontend_games_payload(&self) -> Vec<Value> {
        let games: Vec<TrackedGame> = self
            .manifest
            .read()
            .map(|m| {
                let mut list: Vec<TrackedGame> = m.games.values().cloned().collect();
                list.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
                list
            })
            .unwrap_or_default();

        games
            .into_iter()
            .map(|game| {
                let rule = self.get_rule_for_game(&game.app_id, Some(&game));
                let mods: Vec<Value> = game
                    .subscribed_items
                    .iter()
                    .map(|m| {
                        json!({
                            "workshopId": m.publishedfileid,
                            "title": m.title,
                            "author": m.author,
                            "fileSize": m.file_size,
                            "size": m.file_size_formatted,
                            "previewUrl": m.preview_url,
                            "localTs": m.time_updated,
                            "steamTs": if m.remote_time_updated > 0 { m.remote_time_updated } else { m.time_updated },
                            "status": m.status,
                            "enabled": m.enabled,
                            "errorMessage": m.error_message,
                            "localCachePath": m.local_cache_path,
                            "deployedTargetPath": m.deployed_target_path,
                        })
                    })
                    .collect();

                let target_exists = self.resolve_path(&rule.target_path).is_dir();
                let install_exists = Path::new(&game.install_path).is_dir();
                json!({
                    "appId": game.app_id,
                    "title": game.title,
                    "headerImage": game.header_image,
                    "installPath": game.install_path,
                    "installPathExists": install_exists,
                    "detectPath": game.detect_path,
                    "isManual": game.is_manual,
                    "mode": rule.mode,
                    "modeLabel": mode_display_label(&rule.mode),
                    "targetPath": rule.target_path,
                    "targetPathExists": target_exists,
                    "autoUpdateOnLaunch": rule.auto_update_on_launch,
                    "mods": mods,
                })
            })
            .collect()
    }
}
