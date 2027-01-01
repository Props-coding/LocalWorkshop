use crate::deployer::DeploymentEngine;
use crate::models::{numeric_id, SubscribedItem, TrackedGame};
use crate::scanner::resolve_steam_app_details;
use crate::storage::StateStore;
use crate::workshop_api::{
    extract_workshop_id, fetch_published_file_details, resolve_workshop_item,
};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader, Cursor};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

fn steamcmd_archive_url() -> &'static str {
    if cfg!(target_os = "windows") {
        "https://steamcdn-a.akamaihd.net/client/installer/steamcmd.zip"
    } else if cfg!(target_os = "macos") {
        "https://steamcdn-a.akamaihd.net/client/installer/steamcmd_osx.tar.gz"
    } else {
        "https://steamcdn-a.akamaihd.net/client/installer/steamcmd_linux.tar.gz"
    }
}

pub fn diagnose_steamcmd_error(out_lines: &[String], exit_code: i32) -> String {
    let joined = out_lines.join("\n").to_lowercase();
    if joined.contains("no subscription")
        || joined.contains("access denied")
        || joined.contains("failed (access denied)")
        || joined.contains("failed (no subscription)")
        || joined.contains("account does not own")
    {
        return "Steam restricts anonymous Workshop downloads for this game.".to_string();
    }
    if joined.contains("rate limit") || joined.contains("too many requests") {
        return "Steam rate-limited anonymous downloads — wait a minute and retry.".to_string();
    }
    if joined.contains("timeout")
        || joined.contains("no connection")
        || joined.contains("failed (timeout)")
    {
        return "SteamCMD timed out connecting to Valve servers — check connection and retry."
            .to_string();
    }
    if joined.contains("failed (failure)") || joined.contains("failed (generic)") {
        return "Steam rejected this download (this game likely blocks anonymous Workshop downloads)."
            .to_string();
    }
    format!(
        "SteamCMD download failed (exit code {}). Open Logs for details.",
        exit_code
    )
}

/// What SteamCMD said about one item: `Some(true)` downloaded, `Some(false)` failed, `None` nothing.
/// The last line about an item wins, because a retry comes after the failure it retries.
pub fn item_outcome(lines: &[String], workshop_id: &str) -> Option<bool> {
    static OK: OnceLock<Regex> = OnceLock::new();
    static FAILED: OnceLock<Regex> = OnceLock::new();
    let ok = OK.get_or_init(|| Regex::new(r"(?i)success\. downloaded item (\d+)").unwrap());
    let failed = FAILED.get_or_init(|| Regex::new(r"(?i)error!.*?\bitem (\d+)").unwrap());

    let mut outcome = None;
    for line in lines {
        if failed.captures_iter(line).any(|c| &c[1] == workshop_id) {
            outcome = Some(false);
        }
        if ok.captures_iter(line).any(|c| &c[1] == workshop_id) {
            outcome = Some(true);
        }
    }
    outcome
}

/// Explain one item's failure from its own lines, so one bad mod in a batch doesn't put its
/// reason on the others.
fn item_error(lines: &[String], workshop_id: &str, exit_code: i32) -> String {
    let own: Vec<String> = lines
        .iter()
        .filter(|l| l.contains(workshop_id) && l.to_lowercase().contains("error"))
        .cloned()
        .collect();
    diagnose_steamcmd_error(if own.is_empty() { lines } else { &own }, exit_code)
}

struct BatchResult {
    exit_code: i32,
    lines: Vec<String>,
    succeeded: HashSet<String>,
}

fn dir_has_entries(path: &Path) -> bool {
    path.is_dir() && fs::read_dir(path).map(|mut it| it.next().is_some()).unwrap_or(false)
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub struct SteamCMDManager {
    pub store: Arc<StateStore>,
    pub client: reqwest::Client,
    bootstrap_lock: Mutex<()>,
    download_lock: Mutex<()>,
    bootstrapping: AtomicBool,
}

impl SteamCMDManager {
    pub fn new(store: Arc<StateStore>, client: reqwest::Client) -> Arc<Self> {
        Arc::new(Self {
            store,
            client,
            bootstrap_lock: Mutex::new(()),
            download_lock: Mutex::new(()),
            bootstrapping: AtomicBool::new(false),
        })
    }

    pub fn get_binary_path(&self) -> PathBuf {
        let raw = self
            .store
            .config
            .read()
            .map(|c| c.steamcmd_path.clone())
            .unwrap_or_else(|_| {
                if cfg!(windows) {
                    "./bin/steamcmd/steamcmd.exe".to_string()
                } else {
                    "./bin/steamcmd/steamcmd.sh".to_string()
                }
            });
        self.store.resolve_path(&raw)
    }

    pub fn is_ready(&self) -> bool {
        self.get_binary_path().is_file()
    }

    pub fn is_bootstrapping(&self) -> bool {
        self.bootstrapping.load(Ordering::SeqCst)
    }

    pub fn get_workshop_cache_item_path(&self, app_id: &str, workshop_id: &str) -> PathBuf {
        let cache_raw = self
            .store
            .config
            .read()
            .map(|c| c.cache_dir.clone())
            .unwrap_or_else(|_| "./cache".to_string());
        self.store
            .resolve_path(&cache_raw)
            .join("steamapps")
            .join("workshop")
            .join("content")
            .join(app_id)
            .join(workshop_id)
    }

    pub async fn ensure_steamcmd(&self) -> anyhow::Result<PathBuf> {
        let bin_path = self.get_binary_path();
        if bin_path.is_file() {
            return Ok(bin_path);
        }

        let _guard = self.bootstrap_lock.lock().await;
        let bin_path = self.get_binary_path();
        if bin_path.is_file() {
            return Ok(bin_path);
        }

        self.bootstrapping.store(true, Ordering::SeqCst);
        let target_dir = bin_path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| self.store.base_dir.join("bin").join("steamcmd"));
        let _ = fs::create_dir_all(&target_dir);

        let url = steamcmd_archive_url();
        self.store.logs.push(
            "STEAMCMD",
            format!(
                "SteamCMD missing at {}. Downloading official archive ({})...",
                bin_path.display(),
                url
            ),
        );
        self.store.logs.notify_state_changed();

        let res: anyhow::Result<PathBuf> = async {
            let bytes = self
                .client
                .get(url)
                .send()
                .await?
                .error_for_status()?
                .bytes()
                .await?
                .to_vec();

            let target_dir_clone = target_dir.clone();
            tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
                if cfg!(windows) {
                    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
                    archive.extract(&target_dir_clone)?;
                } else {
                    let gz = flate2::read::GzDecoder::new(Cursor::new(bytes));
                    let mut tar = tar::Archive::new(gz);
                    tar.unpack(&target_dir_clone)?;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let sh = target_dir_clone.join("steamcmd.sh");
                        if sh.is_file() {
                            let mut perms = fs::metadata(&sh)?.permissions();
                            perms.set_mode(0o755);
                            let _ = fs::set_permissions(&sh, perms);
                        }
                    }
                }
                Ok(())
            })
            .await??;

            let mut final_path = bin_path.clone();
            if !final_path.is_file() {
                let fallback = if cfg!(windows) {
                    target_dir.join("steamcmd.exe")
                } else {
                    target_dir.join("steamcmd.sh")
                };
                if fallback.is_file() {
                    final_path = fallback;
                }
            }

            self.store
                .logs
                .push("READY", format!("SteamCMD bootstrapped at {}", final_path.display()));
            Ok(final_path)
        }
        .await;

        self.bootstrapping.store(false, Ordering::SeqCst);
        self.store.logs.notify_state_changed();

        if let Err(ref e) = res {
            self.store
                .logs
                .push("STEAMCMD", format!("Failed to bootstrap SteamCMD: {}", e));
        }
        res
    }

    async fn run_steamcmd_once(
        &self,
        items: &[(String, String)],
    ) -> anyhow::Result<(i32, Vec<String>)> {
        let steamcmd_exe = self.ensure_steamcmd().await?;
        let cache_raw = self
            .store
            .config
            .read()
            .map(|c| c.cache_dir.clone())
            .unwrap_or_else(|_| "./cache".to_string());
        let cache_dir = self.store.resolve_path(&cache_raw);
        let _ = fs::create_dir_all(&cache_dir);

        let script_dir = self
            .store
            .config_path
            .parent()
            .unwrap_or(&self.store.base_dir)
            .to_path_buf();
        let _ = fs::create_dir_all(&script_dir);

        let script_path = script_dir.join(format!(
            "runscript_{}_{}.txt",
            now_unix(),
            std::process::id()
        ));

        let mut lines = vec![
            "@ShutdownOnFailedCommand 0".to_string(),
            "@NoPromptForPassword 1".to_string(),
            format!("force_install_dir \"{}\"", cache_dir.to_string_lossy()),
            "login anonymous".to_string(),
        ];
        for (aid, wid) in items {
            lines.push(format!("workshop_download_item {} {}", aid, wid));
        }
        lines.push("quit".to_string());
        fs::write(&script_path, lines.join("\n") + "\n")?;

        let _dl_guard = self.download_lock.lock().await;
        let logs = self.store.logs.clone();
        let script_clone = script_path.clone();

        let result = tokio::task::spawn_blocking(move || -> anyhow::Result<(i32, Vec<String>)> {
            let mut cmd = Command::new(&steamcmd_exe);
            cmd.args(["+runscript", &script_clone.to_string_lossy()])
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            if let Some(parent) = steamcmd_exe.parent() {
                cmd.current_dir(parent);
            }
            #[cfg(windows)]
            cmd.creation_flags(CREATE_NO_WINDOW);

            let mut child = cmd.spawn()?;
            let mut captured = Vec::new();
            if let Some(stdout) = child.stdout.take() {
                // Paths in SteamCMD's output can use the system code page, so decode leniently:
                // dropping such a line could drop the "Success" for a mod.
                let mut reader = BufReader::new(stdout);
                let mut raw = Vec::new();
                while reader.read_until(b'\n', &mut raw)? > 0 {
                    let clean = String::from_utf8_lossy(&raw).trim().to_string();
                    if clean.len() > 2 {
                        logs.push("STEAMCMD", clean.clone());
                        captured.push(clean);
                    }
                    raw.clear();
                }
            }
            let status = child.wait()?;
            let code = status.code().unwrap_or(-1);
            Ok((code, captured))
        })
        .await?;

        let _ = fs::remove_file(&script_path);
        result
    }

    async fn run_steamcmd_batch(&self, items: &[(String, String)]) -> anyhow::Result<BatchResult> {
        let mut summary: String = items
            .iter()
            .take(4)
            .map(|(a, w)| format!("{}:{}", a, w))
            .collect::<Vec<_>>()
            .join(", ");
        if items.len() > 4 {
            summary.push_str(&format!(" (+{} more)", items.len() - 4));
        }
        self.store
            .logs
            .push("STEAMCMD", format!("Executing runscript for [{}]...", summary));

        // An update already has files on disk, so "the folder isn't empty" proves nothing there.
        // Only trust it for items that had no files before this run.
        let had_files: HashSet<String> = items
            .iter()
            .filter(|(aid, wid)| dir_has_entries(&self.get_workshop_cache_item_path(aid, wid)))
            .map(|(_, wid)| wid.clone())
            .collect();
        let downloaded = |aid: &str, wid: &str, lines: &[String]| {
            let has_files = dir_has_entries(&self.get_workshop_cache_item_path(aid, wid));
            match item_outcome(lines, wid) {
                Some(ok) => ok && has_files,
                None => has_files && !had_files.contains(wid),
            }
        };

        let (mut exit_code, mut lines) = self.run_steamcmd_once(items).await?;
        let missing: Vec<(String, String)> = items
            .iter()
            .filter(|(aid, wid)| !downloaded(aid, wid, &lines))
            .cloned()
            .collect();

        if !missing.is_empty() {
            self.store.logs.push(
                "STEAMCMD",
                format!(
                    "{} item(s) didn't finish (code {}); trying once more...",
                    missing.len(),
                    exit_code
                ),
            );
            let (code, retry_lines) = self.run_steamcmd_once(&missing).await?;
            exit_code = code;
            lines.extend(retry_lines);
        }

        let succeeded = items
            .iter()
            .filter(|(aid, wid)| downloaded(aid, wid, &lines))
            .map(|(_, wid)| wid.clone())
            .collect();
        Ok(BatchResult { exit_code, lines, succeeded })
    }

    fn edit_item(&self, app_id: &str, workshop_id: &str, edit: impl FnOnce(&mut SubscribedItem)) -> Option<SubscribedItem> {
        let mut man = self.store.manifest.write().ok()?;
        let item = man
            .games
            .get_mut(app_id)?
            .subscribed_items
            .iter_mut()
            .find(|m| m.publishedfileid == workshop_id)?;
        edit(item);
        Some(item.clone())
    }

    fn mark_failed(&self, app_id: &str, workshop_id: &str, reason: &str) {
        let item = self.edit_item(app_id, workshop_id, |m| {
            m.status = "error".to_string();
            m.error_message = reason.to_string();
        });
        let title = item.map(|m| m.title).unwrap_or_default();
        self.store.logs.push(
            "STEAMCMD",
            format!("Failed: \"{}\" ({}). {}", title, workshop_id, reason),
        );
    }

    /// Copy or link a downloaded item into the game and remember where it went.
    async fn deploy_and_record(
        &self,
        app_id: &str,
        item: SubscribedItem,
        deployer: &Arc<DeploymentEngine>,
    ) -> anyhow::Result<()> {
        let dep = deployer.clone();
        let app = app_id.to_string();
        let wid = item.publishedfileid.clone();
        let target = tokio::task::spawn_blocking(move || dep.deploy_item(&app, &item)).await??;
        self.edit_item(app_id, &wid, |m| {
            m.deployed_target_path = target.to_string_lossy().to_string();
        });
        Ok(())
    }

    /// Download a batch and bring every item to its final state. Returns the IDs that are
    /// downloaded and in place; each of the others carries its own reason.
    async fn download_and_settle(
        &self,
        pairs: &[(String, String)],
        deployer: &Arc<DeploymentEngine>,
    ) -> Vec<String> {
        let batch = match self.run_steamcmd_batch(pairs).await {
            Ok(batch) => batch,
            Err(e) => {
                // SteamCMD never ran (offline, blocked by antivirus). Without this the mods would
                // sit on "Downloading..." forever.
                let reason = format!("SteamCMD could not run: {}", e);
                for (aid, wid) in pairs {
                    self.mark_failed(aid, wid, &reason);
                }
                self.store.save_manifest();
                self.store.logs.notify_state_changed();
                return Vec::new();
            }
        };

        let mut done = Vec::new();
        for (aid, wid) in pairs {
            if !batch.succeeded.contains(wid) {
                self.mark_failed(aid, wid, &item_error(&batch.lines, wid, batch.exit_code));
                continue;
            }
            let cache_dir = self.get_workshop_cache_item_path(aid, wid);
            let item = self.edit_item(aid, wid, |m| {
                m.local_cache_path = cache_dir.to_string_lossy().to_string();
                m.time_updated = if m.remote_time_updated > 0 {
                    m.remote_time_updated
                } else {
                    now_unix()
                };
                m.status = "uptodate".to_string();
                m.error_message.clear();
            });
            // None: unsubscribed while it was downloading.
            let Some(item) = item else { continue };
            if item.enabled {
                if let Err(e) = self.deploy_and_record(aid, item, deployer).await {
                    self.mark_failed(aid, wid, &format!("Downloaded, but could not be added to the game: {}", e));
                    continue;
                }
            }
            done.push(wid.clone());
        }

        self.store.save_manifest();
        self.store.logs.notify_state_changed();
        done
    }

    pub async fn ensure_game_tracked(&self, app_id: &str) -> TrackedGame {
        let app_id = app_id.trim().to_string();
        if let Ok(man) = self.store.manifest.read() {
            if let Some(g) = man.games.get(&app_id) {
                return g.clone();
            }
        }

        let meta = resolve_steam_app_details(&app_id, &self.store, &self.client).await;
        let cache_raw = self
            .store
            .config
            .read()
            .map(|c| c.cache_dir.clone())
            .unwrap_or_else(|_| "./cache".to_string());
        let default_install = self.store.resolve_path(&cache_raw).join("games").join(&app_id);

        let game = TrackedGame {
            app_id: app_id.clone(),
            title: meta.title,
            header_image: meta.header_image,
            install_path: default_install.to_string_lossy().to_string(),
            detect_path: format!("{} (Auto-Tracked)", default_install.to_string_lossy()),
            is_manual: true,
            subscribed_items: Vec::new(),
        };

        if let Ok(mut man) = self.store.manifest.write() {
            man.games.insert(app_id.clone(), game.clone());
        }
        self.store.get_rule_for_game(&app_id, Some(&game));
        self.store.save_manifest();
        game
    }

    pub async fn subscribe_and_download(
        &self,
        workshop_id_or_url: &str,
        app_id_opt: Option<&str>,
        deployer: &Arc<DeploymentEngine>,
    ) -> anyhow::Result<SubscribedItem> {
        let wid = extract_workshop_id(workshop_id_or_url)?;
        let details = resolve_workshop_item(&wid, Some(&self.store), &self.client).await?;

        // Steam's own answer wins: a page can only guess which game an item belongs to.
        let resolved_app = details
            .get("consumer_app_id")
            .and_then(|v| v.as_str())
            .and_then(numeric_id)
            .or_else(|| app_id_opt.and_then(numeric_id))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Could not determine target AppID for Workshop item {}. Select a game first.",
                    wid
                )
            })?;

        self.ensure_game_tracked(&resolved_app).await;
        let remote_ts = details
            .get("time_updated")
            .and_then(|v| v.as_u64())
            .unwrap_or_else(now_unix);
        let cache_dir = self.get_workshop_cache_item_path(&resolved_app, &wid);

        let title = details
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("Workshop Item")
            .to_string();
        let author = details
            .get("author")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let file_size = details.get("file_size").and_then(|v| v.as_u64()).unwrap_or(0);
        let size_fmt = details
            .get("file_size_formatted")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown")
            .to_string();
        let preview_url = details
            .get("preview_url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        if let Ok(mut man) = self.store.manifest.write() {
            if let Some(game) = man.games.get_mut(&resolved_app) {
                if let Some(sub) = game
                    .subscribed_items
                    .iter_mut()
                    .find(|m| m.publishedfileid == wid)
                {
                    sub.title = title.clone();
                    sub.author = author.clone();
                    sub.file_size = file_size;
                    sub.file_size_formatted = size_fmt.clone();
                    sub.preview_url = preview_url.clone();
                    sub.remote_time_updated = remote_ts;
                    sub.status = "downloading".to_string();
                    sub.error_message.clear();
                } else {
                    game.subscribed_items.insert(
                        0,
                        SubscribedItem {
                            publishedfileid: wid.clone(),
                            title: title.clone(),
                            author,
                            file_size,
                            file_size_formatted: size_fmt,
                            preview_url,
                            time_updated: 0,
                            remote_time_updated: remote_ts,
                            status: "downloading".to_string(),
                            enabled: true,
                            error_message: String::new(),
                            local_cache_path: cache_dir.to_string_lossy().to_string(),
                            deployed_target_path: String::new(),
                            deployed_files: Vec::new(),
                        },
                    );
                }
            }
        }
        self.store.save_manifest();
        self.store.logs.notify_state_changed();

        self.download_and_settle(&[(resolved_app.clone(), wid.clone())], deployer)
            .await;
        let item = self
            .edit_item(&resolved_app, &wid, |_| {})
            .ok_or_else(|| anyhow::anyhow!("{} was unsubscribed while it was downloading.", title))?;
        if item.status == "error" {
            anyhow::bail!(item.error_message);
        }
        self.store.logs.push(
            "STEAMCMD",
            format!(
                "Completed \"{}\" ({}) -> {}",
                item.title,
                wid,
                if item.deployed_target_path.is_empty() {
                    &item.local_cache_path
                } else {
                    &item.deployed_target_path
                }
            ),
        );
        Ok(item)
    }

    pub async fn subscribe_collection(
        &self,
        collection_details: &Value,
        app_id_opt: Option<&str>,
        deployer: &Arc<DeploymentEngine>,
    ) -> anyhow::Result<usize> {
        let children: Vec<String> = collection_details
            .get("children_ids")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        if children.is_empty() {
            return Ok(0);
        }

        let child_details =
            fetch_published_file_details(&children, Some(&self.store), &self.client).await?;
        if child_details.is_empty() {
            return Ok(0);
        }

        let fallback_app = collection_details
            .get("consumer_app_id")
            .and_then(|v| v.as_str())
            .and_then(numeric_id)
            .or_else(|| app_id_opt.and_then(numeric_id))
            .unwrap_or_default();

        let mut batch_pairs: Vec<(String, String)> = Vec::new();
        for d in &child_details {
            let wid = d
                .get("publishedfileid")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let resolved_app = d
                .get("consumer_app_id")
                .and_then(|v| v.as_str())
                .and_then(numeric_id)
                .unwrap_or_else(|| fallback_app.clone());
            if wid.is_empty() || resolved_app.is_empty() {
                continue;
            }

            self.ensure_game_tracked(&resolved_app).await;
            let remote_ts = d.get("time_updated").and_then(|v| v.as_u64()).unwrap_or_else(now_unix);
            let cache_dir = self.get_workshop_cache_item_path(&resolved_app, &wid);

            if let Ok(mut man) = self.store.manifest.write() {
                if let Some(game) = man.games.get_mut(&resolved_app) {
                    if let Some(sub) = game
                        .subscribed_items
                        .iter_mut()
                        .find(|m| m.publishedfileid == wid)
                    {
                        sub.remote_time_updated = remote_ts;
                        sub.status = "downloading".to_string();
                        sub.error_message.clear();
                    } else {
                        game.subscribed_items.insert(
                            0,
                            SubscribedItem {
                                publishedfileid: wid.clone(),
                                title: d
                                    .get("title")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("Workshop Item")
                                    .to_string(),
                                author: d
                                    .get("author")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                file_size: d.get("file_size").and_then(|v| v.as_u64()).unwrap_or(0),
                                file_size_formatted: d
                                    .get("file_size_formatted")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("Unknown")
                                    .to_string(),
                                preview_url: d
                                    .get("preview_url")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                time_updated: 0,
                                remote_time_updated: remote_ts,
                                status: "downloading".to_string(),
                                enabled: true,
                                error_message: String::new(),
                                local_cache_path: cache_dir.to_string_lossy().to_string(),
                                deployed_target_path: String::new(),
                                deployed_files: Vec::new(),
                            },
                        );
                    }
                }
            }
            batch_pairs.push((resolved_app, wid));
        }

        if batch_pairs.is_empty() {
            return Ok(0);
        }

        self.store.save_manifest();
        self.store.logs.notify_state_changed();

        let done = self.download_and_settle(&batch_pairs, deployer).await;
        self.store.logs.push(
            "STEAMCMD",
            format!(
                "Collection \"{}\" finished: {} of {} mod(s) ready.",
                collection_details
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or(""),
                done.len(),
                batch_pairs.len()
            ),
        );
        self.store.logs.notify_state_changed();
        Ok(batch_pairs.len())
    }

    pub async fn check_updates(&self, app_id: Option<&str>) -> anyhow::Result<Value> {
        let all_ids: Vec<String> = {
            let man = self.store.manifest.read().unwrap();
            let mut ids = Vec::new();
            for (gid, g) in &man.games {
                if let Some(filter_id) = app_id {
                    if gid != filter_id {
                        continue;
                    }
                }
                for item in &g.subscribed_items {
                    if !ids.contains(&item.publishedfileid) {
                        ids.push(item.publishedfileid.clone());
                    }
                }
            }
            ids
        };

        if all_ids.is_empty() {
            return Ok(json!({ "checked": 0, "outdated": 0, "outdated_ids": [] }));
        }

        let remote_details =
            fetch_published_file_details(&all_ids, Some(&self.store), &self.client).await?;
        let mut remote_map = std::collections::HashMap::new();
        for d in remote_details {
            if let Some(wid) = d.get("publishedfileid").and_then(|v| v.as_str()) {
                remote_map.insert(wid.to_string(), d);
            }
        }

        let mut outdated_ids: Vec<String> = Vec::new();
        if let Ok(mut man) = self.store.manifest.write() {
            for (gid, g) in man.games.iter_mut() {
                if let Some(filter_id) = app_id {
                    if gid != filter_id {
                        continue;
                    }
                }
                for item in &mut g.subscribed_items {
                    if let Some(remote) = remote_map.get(&item.publishedfileid) {
                        let remote_ts = remote.get("time_updated").and_then(|v| v.as_u64()).unwrap_or(0);
                        if let Some(t) = remote.get("title").and_then(|v| v.as_str()) {
                            if !t.is_empty() {
                                item.title = t.to_string();
                            }
                        }
                        if let Some(sz) = remote.get("file_size").and_then(|v| v.as_u64()) {
                            if sz > 0 {
                                item.file_size = sz;
                            }
                        }
                        if let Some(sf) = remote.get("file_size_formatted").and_then(|v| v.as_str()) {
                            if !sf.is_empty() {
                                item.file_size_formatted = sf.to_string();
                            }
                        }
                        item.remote_time_updated = remote_ts;
                        if item.status != "downloading" {
                            if remote_ts > item.time_updated {
                                item.status = "outdated".to_string();
                                if !outdated_ids.contains(&item.publishedfileid) {
                                    outdated_ids.push(item.publishedfileid.clone());
                                }
                            } else if item.status != "error" {
                                item.status = "uptodate".to_string();
                            }
                        }
                    }
                }
            }
        }

        self.store.save_manifest();
        if outdated_ids.is_empty() {
            self.store.logs.push(
                "API",
                format!("Checked {} Workshop item(s): all up to date.", all_ids.len()),
            );
        }
        self.store.logs.notify_state_changed();

        Ok(json!({
            "checked": all_ids.len(),
            "outdated": outdated_ids.len(),
            "outdated_ids": outdated_ids,
        }))
    }

    pub async fn update_all_outdated(
        &self,
        app_id: Option<&str>,
        deployer: &Arc<DeploymentEngine>,
    ) -> anyhow::Result<Value> {
        let _ = self.check_updates(app_id).await;

        let mut batch_pairs: Vec<(String, String)> = Vec::new();
        if let Ok(mut man) = self.store.manifest.write() {
            for (gid, g) in man.games.iter_mut() {
                if let Some(filter_id) = app_id {
                    if gid != filter_id {
                        continue;
                    }
                }
                for item in &mut g.subscribed_items {
                    if item.status == "downloading" {
                        continue;
                    }
                    let cache_missing = item.local_cache_path.is_empty()
                        || !Path::new(&item.local_cache_path).exists();
                    if item.status == "outdated"
                        || item.status == "error"
                        || item.remote_time_updated > item.time_updated
                        || cache_missing
                    {
                        item.status = "downloading".to_string();
                        item.error_message.clear();
                        batch_pairs.push((gid.clone(), item.publishedfileid.clone()));
                    }
                }
            }
        }

        if batch_pairs.is_empty() {
            self.store
                .logs
                .push("STEAMCMD", "No outdated Workshop items require downloading.");
            return Ok(json!({ "updated": 0, "items": [] }));
        }

        self.store.save_manifest();
        self.store.logs.notify_state_changed();

        let updated_ids = self.download_and_settle(&batch_pairs, deployer).await;
        self.store.logs.push(
            "STEAMCMD",
            format!(
                "Batch update finished: {}/{} item(s) updated & redeployed.",
                updated_ids.len(),
                batch_pairs.len()
            ),
        );
        self.store.logs.notify_state_changed();
        Ok(json!({ "updated": updated_ids.len(), "items": updated_ids }))
    }

    /// Turn a mod on or off without touching its download. `Ok(None)` means it isn't subscribed.
    pub async fn toggle_item_enabled(
        &self,
        workshop_id: &str,
        enabled: bool,
        app_id: Option<&str>,
        deployer: &Arc<DeploymentEngine>,
    ) -> anyhow::Result<Option<SubscribedItem>> {
        let wid = extract_workshop_id(workshop_id)?;
        let owner = self.store.manifest.read().ok().and_then(|man| {
            man.games
                .iter()
                .filter(|(gid, _)| app_id.is_none_or(|a| a == gid.as_str()))
                .find(|(_, g)| g.subscribed_items.iter().any(|m| m.publishedfileid == wid))
                .map(|(gid, _)| gid.clone())
        });
        let Some(gid) = owner else { return Ok(None) };
        let Some(mut item) = self.edit_item(&gid, &wid, |m| m.enabled = enabled) else {
            return Ok(None);
        };

        let mut problem = None;
        if !enabled {
            let dep = deployer.clone();
            item = tokio::task::spawn_blocking(move || {
                dep.undeploy_item(&mut item);
                item
            })
            .await?;
            self.edit_item(&gid, &wid, |m| {
                m.deployed_target_path = item.deployed_target_path.clone();
                m.deployed_files = item.deployed_files.clone();
            });
            self.store.logs.push(
                "DAEMON",
                format!("Disabled \"{}\" ({}) — download kept.", item.title, wid),
            );
        } else if item.status != "downloading" {
            let cache_dir = self.get_workshop_cache_item_path(&gid, &wid);
            if item.local_cache_path.is_empty() || !dir_has_entries(Path::new(&item.local_cache_path)) {
                item.local_cache_path = cache_dir.to_string_lossy().to_string();
            }
            if !dir_has_entries(Path::new(&item.local_cache_path)) {
                problem = Some("Its downloaded files are missing. Press Retry to download it again.".to_string());
            } else {
                let path = item.local_cache_path.clone();
                self.edit_item(&gid, &wid, |m| m.local_cache_path = path);
                if let Err(e) = self.deploy_and_record(&gid, item.clone(), deployer).await {
                    problem = Some(format!("Could not be added to the game: {}", e));
                }
            }
            match &problem {
                Some(reason) => self.mark_failed(&gid, &wid, reason),
                None => {
                    self.store
                        .logs
                        .push("DAEMON", format!("Enabled \"{}\" ({}).", item.title, wid));
                }
            }
        }

        self.store.save_manifest();
        self.store.logs.notify_state_changed();
        if let Some(reason) = problem {
            anyhow::bail!("{}: {}", item.title, reason);
        }
        Ok(self.edit_item(&gid, &wid, |_| {}))
    }

    pub fn unsubscribe_item(
        &self,
        workshop_id: &str,
        app_id: Option<&str>,
        deployer: &Arc<DeploymentEngine>,
        delete_cache: bool,
    ) -> bool {
        let wid = match extract_workshop_id(workshop_id) {
            Ok(w) => w,
            Err(_) => return false,
        };

        let mut removed_any = false;
        if let Ok(mut man) = self.store.manifest.write() {
            for (gid, game) in man.games.iter_mut() {
                if let Some(filter_id) = app_id {
                    if gid != filter_id {
                        continue;
                    }
                }
                let mut kept = Vec::new();
                for mut item in std::mem::take(&mut game.subscribed_items) {
                    if item.publishedfileid == wid {
                        removed_any = true;
                        deployer.undeploy_item(&mut item);
                        // Only ever delete a folder named after this item, whatever the file says.
                        let cached = Path::new(&item.local_cache_path);
                        if delete_cache && cached.file_name().is_some_and(|n| n == wid.as_str()) {
                            let _ = fs::remove_dir_all(cached);
                        }
                        self.store.logs.push(
                            "DAEMON",
                            format!(
                                "Unsubscribed \"{}\" ({}) from {}",
                                item.title, wid, game.title
                            ),
                        );
                    } else {
                        kept.push(item);
                    }
                }
                game.subscribed_items = kept;
            }
        }

        if removed_any {
            self.store.save_manifest();
            self.store.logs.notify_state_changed();
        }
        removed_any
    }
}
