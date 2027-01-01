use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Steam IDs are always plain digits. Anything else must never reach a file path or a
/// SteamCMD script, so every ID that arrives from outside goes through here first.
pub fn numeric_id(raw: &str) -> Option<String> {
    let id = raw.trim();
    let valid = !id.is_empty()
        && id.len() <= 20
        && id.chars().all(|c| c.is_ascii_digit())
        && id.chars().any(|c| c != '0');
    valid.then(|| id.to_string())
}

/// Windows' `canonicalize` returns `\\?\C:\...`. Explorer and `mklink` reject that form, and it
/// looks broken on screen, so paths are stored and shown without the prefix.
pub fn plain_path(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{}", rest)
    } else {
        raw.strip_prefix(r"\\?\").unwrap_or(raw).to_string()
    }
}

pub fn normalize_deployment_mode(raw: Option<&str>) -> String {
    let cleaned = raw
        .unwrap_or("direct_copy")
        .trim()
        .to_lowercase()
        .replace('-', "_")
        .replace(' ', "_");
    match cleaned.as_str() {
        "direct_copy" | "direct_drop" | "copy" => "direct_copy".to_string(),
        "flat_copy" | "flat" | "vpk" => "flat_copy".to_string(),
        "symlink" | "junction" | "link" => "symlink".to_string(),
        "gma_extract" | "gma" | "archive_extraction" => "gma_extract".to_string(),
        _ => "direct_copy".to_string(),
    }
}

pub fn mode_display_label(mode: &str) -> &'static str {
    match normalize_deployment_mode(Some(mode)).as_str() {
        "flat_copy" => "Flat File Copy",
        "symlink" => "Symlink",
        "gma_extract" => "GMA Extract",
        _ => "Direct Copy",
    }
}

pub fn format_bytes(size_bytes: u64) -> String {
    if size_bytes == 0 {
        return "Unknown".to_string();
    }
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut val = size_bytes as f64;
    for unit in UNITS {
        if val < 1024.0 || unit == "TB" {
            if unit == "B" {
                return format!("{} B", val as u64);
            }
            return format!("{:.1} {}", val, unit);
        }
        val /= 1024.0;
    }
    format!("{:.1} TB", val)
}

fn default_mode() -> String {
    "direct_copy".to_string()
}

fn default_true() -> bool {
    true
}

fn default_steamcmd_path() -> String {
    if cfg!(windows) {
        "./bin/steamcmd/steamcmd.exe".to_string()
    } else {
        "./bin/steamcmd/steamcmd.sh".to_string()
    }
}

fn default_cache_dir() -> String {
    "./cache".to_string()
}

fn default_author() -> String {
    "Steam Creator".to_string()
}

fn default_unknown() -> String {
    "Unknown".to_string()
}

fn default_status() -> String {
    "uptodate".to_string()
}

fn default_version() -> String {
    APP_VERSION.to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeploymentRule {
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default)]
    pub target_path: String,
    #[serde(default = "default_true")]
    pub auto_update_on_launch: bool,
}

impl Default for DeploymentRule {
    fn default() -> Self {
        Self {
            mode: default_mode(),
            target_path: String::new(),
            auto_update_on_launch: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub game_root_dirs: Vec<String>,
    #[serde(default)]
    pub steam_web_api_key: String,
    #[serde(default = "default_steamcmd_path")]
    pub steamcmd_path: String,
    #[serde(default)]
    pub gmad_path: String,
    #[serde(default = "default_cache_dir")]
    pub cache_dir: String,
    #[serde(default)]
    pub deployment_rules: HashMap<String, DeploymentRule>,
    /// Bumped when saved rules need a one-time upgrade (see `StateStore::upgrade_saved_rules`).
    #[serde(default)]
    pub rules_version: u32,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            game_root_dirs: Vec::new(),
            steam_web_api_key: String::new(),
            steamcmd_path: default_steamcmd_path(),
            gmad_path: String::new(),
            cache_dir: default_cache_dir(),
            deployment_rules: HashMap::new(),
            rules_version: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscribedItem {
    pub publishedfileid: String,
    pub title: String,
    #[serde(default = "default_author")]
    pub author: String,
    #[serde(default)]
    pub file_size: u64,
    #[serde(default = "default_unknown")]
    pub file_size_formatted: String,
    #[serde(default)]
    pub preview_url: String,
    #[serde(default)]
    pub time_updated: u64,
    #[serde(default)]
    pub remote_time_updated: u64,
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub error_message: String,
    #[serde(default)]
    pub local_cache_path: String,
    #[serde(default)]
    pub deployed_target_path: String,
    #[serde(default)]
    pub deployed_files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackedGame {
    pub app_id: String,
    pub title: String,
    #[serde(default)]
    pub header_image: String,
    pub install_path: String,
    pub detect_path: String,
    #[serde(default)]
    pub is_manual: bool,
    #[serde(default)]
    pub subscribed_items: Vec<SubscribedItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppMetadataCacheEntry {
    pub app_id: String,
    pub title: String,
    #[serde(default)]
    pub header_image: String,
    #[serde(default)]
    pub short_description: String,
    #[serde(default)]
    pub cached_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkshopManifest {
    #[serde(default = "default_version")]
    pub daemon_version: String,
    #[serde(default = "default_cache_dir")]
    pub cache_root: String,
    #[serde(default)]
    pub games: HashMap<String, TrackedGame>,
    #[serde(default)]
    pub app_metadata_cache: HashMap<String, AppMetadataCacheEntry>,
}

impl Default for WorkshopManifest {
    fn default() -> Self {
        Self {
            daemon_version: default_version(),
            cache_root: default_cache_dir(),
            games: HashMap::new(),
            app_metadata_cache: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub time: String,
    pub tag: String,
    pub text: String,
}

// --- API Request Schemas ---

#[derive(Debug, Deserialize)]
pub struct ManualGameRequest {
    pub app_id: String,
    pub install_path: String,
    pub title: Option<String>,
    pub mode: Option<String>,
    pub target_path: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ResolveWorkshopRequest {
    pub url_or_id: String,
}

#[derive(Debug, Deserialize)]
pub struct SubscribeRequest {
    pub workshop_id: String,
    pub app_id: Option<String>,
    #[serde(default = "default_true")]
    pub background: bool,
}

#[derive(Debug, Deserialize)]
pub struct ToggleModRequest {
    pub enabled: bool,
    pub app_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CheckUpdatesRequest {
    pub app_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateAllRequest {
    pub app_id: Option<String>,
    #[serde(default = "default_true")]
    pub background: bool,
}

#[derive(Debug, Deserialize)]
pub struct RuleUpdateRequest {
    pub mode: String,
    pub target_path: String,
    #[serde(default = "default_true")]
    pub auto_update_on_launch: bool,
}

#[derive(Debug, Deserialize)]
pub struct ConfigUpdateRequest {
    pub game_root_dirs: Option<Vec<String>>,
    pub steam_web_api_key: Option<String>,
    pub steamcmd_path: Option<String>,
    pub gmad_path: Option<String>,
    pub cache_dir: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct OpenFolderRequest {
    pub app_id: String,
    pub workshop_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct WebViewOpenRequest {
    pub app_id: String,
    pub url: Option<String>,
}
