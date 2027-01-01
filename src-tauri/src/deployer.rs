use crate::models::{normalize_deployment_mode, SubscribedItem};
use crate::storage::StateStore;
use regex::Regex;
use serde_json::{json, Value};
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};
use walkdir::WalkDir;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

fn safe_name_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[^A-Za-z0-9._ -]+").unwrap())
}

pub fn sanitize_folder_name(title: &str, workshop_id: &str) -> String {
    let cleaned = safe_name_re().replace_all(title.trim(), "");
    let trimmed = cleaned.trim_matches(|c: char| " ._-".contains(c));
    let collapsed = trimmed.split_whitespace().collect::<Vec<_>>().join("_");
    let capped: String = collapsed.chars().take(48).collect();
    if capped.is_empty() || capped.to_lowercase().starts_with("workshop_item") {
        workshop_id.to_string()
    } else {
        format!("{}_{}", capped, workshop_id)
    }
}

pub fn remove_deployed_target(target: &Path) {
    let meta = match fs::symlink_metadata(target) {
        Ok(m) => m,
        Err(_) => return,
    };

    if meta.file_type().is_symlink() {
        if fs::remove_dir(target).is_err() {
            let _ = fs::remove_file(target);
        }
        return;
    }

    // On Windows, NTFS directory junctions may report is_dir() with reparse point; try remove_dir first
    if meta.is_dir() {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
            if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                let _ = fs::remove_dir(target);
                return;
            }
        }
        let _ = fs::remove_dir_all(target);
    } else {
        let _ = fs::remove_file(target);
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> anyhow::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in WalkDir::new(src) {
        let entry = entry?;
        let rel = entry.path().strip_prefix(src)?;
        if rel.as_os_str().is_empty() {
            continue;
        }
        let target = dst.join(rel);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn read_cstring<R: Read>(reader: &mut R) -> anyhow::Result<String> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        reader.read_exact(&mut byte)?;
        if byte[0] == 0 {
            break;
        }
        buf.push(byte[0]);
    }
    Ok(String::from_utf8_lossy(&buf).to_string())
}

pub fn extract_gma_pure_rust(gma_path: &Path, dest_dir: &Path) -> anyhow::Result<usize> {
    let mut raw_bytes = fs::read(gma_path)?;
    if !raw_bytes.starts_with(b"GMAD") {
        // Attempt LZMA decompression for Valve compressed Workshop GMA payloads
        let mut decompressed = Vec::new();
        let mut cursor = Cursor::new(&raw_bytes);
        lzma_rs::lzma_decompress(&mut cursor, &mut decompressed)
            .map_err(|e| anyhow::anyhow!("{} is not a valid GMAD/LZMA archive: {:?}", gma_path.display(), e))?;
        raw_bytes = decompressed;
    }

    if !raw_bytes.starts_with(b"GMAD") {
        anyhow::bail!("{} missing GMAD magic header.", gma_path.display());
    }

    let mut cursor = Cursor::new(&raw_bytes);
    let mut magic = [0u8; 4];
    cursor.read_exact(&mut magic)?;

    let mut ver_buf = [0u8; 1];
    cursor.read_exact(&mut ver_buf)?;
    let version = ver_buf[0];

    // steamid (u64) + timestamp (u64)
    let mut skip16 = [0u8; 16];
    cursor.read_exact(&mut skip16)?;

    if version > 1 {
        loop {
            let req = read_cstring(&mut cursor)?;
            if req.is_empty() {
                break;
            }
        }
    }

    let _name = read_cstring(&mut cursor)?;
    let _desc = read_cstring(&mut cursor)?;
    let _author = read_cstring(&mut cursor)?;

    let mut skip4 = [0u8; 4];
    cursor.read_exact(&mut skip4)?;

    let mut entries: Vec<(String, usize)> = Vec::new();
    loop {
        let mut num_buf = [0u8; 4];
        cursor.read_exact(&mut num_buf)?;
        let file_num = u32::from_le_bytes(num_buf);
        if file_num == 0 {
            break;
        }
        let rel_path = read_cstring(&mut cursor)?;
        let mut size_buf = [0u8; 8];
        cursor.read_exact(&mut size_buf)?;
        let file_size = i64::from_le_bytes(size_buf);
        let mut crc_buf = [0u8; 4];
        cursor.read_exact(&mut crc_buf)?;
        // The size comes from the mod itself. Trusting it would let a bad archive ask for more
        // memory than the PC has and take the whole app down.
        if file_size < 0 || file_size as u64 > raw_bytes.len() as u64 {
            anyhow::bail!("Damaged GMA archive: impossible file size for {}", rel_path);
        }
        entries.push((rel_path, file_size as usize));
    }

    fs::create_dir_all(dest_dir)?;
    let dest_canon = fs::canonicalize(dest_dir).unwrap_or_else(|_| dest_dir.to_path_buf());
    let mut extracted = 0usize;

    for (rel_path, file_size) in entries {
        let mut payload = vec![0u8; file_size];
        cursor.read_exact(&mut payload)?;

        let clean_parts: Vec<&str> = rel_path
            .split(|c| c == '/' || c == '\\')
            .filter(|p| !p.is_empty() && *p != "." && *p != "..")
            .collect();
        if clean_parts.is_empty() {
            continue;
        }

        let mut out_path = dest_canon.clone();
        for part in clean_parts {
            out_path.push(part);
        }
        if !out_path.starts_with(&dest_canon) {
            continue;
        }
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&out_path, &payload)?;
        extracted += 1;
    }

    Ok(extracted)
}

pub struct DeploymentEngine {
    pub store: Arc<StateStore>,
}

impl DeploymentEngine {
    pub fn new(store: Arc<StateStore>) -> Self {
        Self { store }
    }

    fn find_gmad_binary(&self, app_id: &str) -> Option<PathBuf> {
        let configured_raw = self
            .store
            .config
            .read()
            .map(|c| c.gmad_path.clone())
            .unwrap_or_default();
        if !configured_raw.trim().is_empty() {
            let p = self.store.resolve_path(&configured_raw);
            if p.is_file() {
                return Some(p);
            }
        }

        let install_opt = self
            .store
            .manifest
            .read()
            .ok()
            .and_then(|m| m.games.get(app_id).map(|g| PathBuf::from(&g.install_path)));

        if let Some(install) = install_opt {
            let candidates = if cfg!(windows) {
                vec!["bin/gmad.exe", "bin/win64/gmad.exe"]
            } else {
                vec!["bin/gmad_linux", "bin/gmad"]
            };
            for rel in candidates {
                let c = install.join(rel);
                if c.is_file() {
                    return Some(c);
                }
            }
        }
        None
    }

    pub fn undeploy_item(&self, item: &mut SubscribedItem) {
        if !item.deployed_files.is_empty() {
            for f in &item.deployed_files {
                remove_deployed_target(Path::new(f));
            }
            item.deployed_files.clear();
        }
        if !item.deployed_target_path.is_empty() {
            let p = Path::new(&item.deployed_target_path);
            // For flat_copy, deployed_target_path may point to the shared addons folder; only delete if not shared
            if p.is_file() || item.deployed_target_path.contains(&item.publishedfileid) {
                remove_deployed_target(p);
            }
            item.deployed_target_path.clear();
        }
    }

    pub fn deploy_item(&self, app_id: &str, item: &SubscribedItem) -> anyhow::Result<PathBuf> {
        let rule = self.store.get_rule_for_game(app_id, None);
        let mode = normalize_deployment_mode(Some(&rule.mode));
        let target_root = self.store.resolve_path(&rule.target_path);
        fs::create_dir_all(&target_root)?;

        let src_dir = PathBuf::from(&item.local_cache_path);
        if !src_dir.exists() {
            anyhow::bail!(
                "Workshop cache folder missing for {}: {}",
                item.publishedfileid,
                src_dir.display()
            );
        }

        if !item.deployed_files.is_empty() {
            for f in &item.deployed_files {
                remove_deployed_target(Path::new(f));
            }
        }
        if !item.deployed_target_path.is_empty() {
            let old = Path::new(&item.deployed_target_path);
            if old.is_file() || item.deployed_target_path.contains(&item.publishedfileid) {
                remove_deployed_target(old);
            }
        }

        let folder_name = sanitize_folder_name(&item.title, &item.publishedfileid);
        let dest_dir = target_root.join(&folder_name);

        if mode == "flat_copy" {
            let mut copied_files: Vec<PathBuf> = Vec::new();
            for entry in WalkDir::new(&src_dir).into_iter().flatten() {
                if !entry.file_type().is_file() {
                    continue;
                }
                let fname = entry.file_name().to_string_lossy();
                let ext = entry
                    .path()
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_lowercase();
                // Prefix with workshop_id to prevent collisions across mods while preserving extension (e.g. .vpk)
                let out_name = if fname.contains(&item.publishedfileid) {
                    fname.to_string()
                } else if !ext.is_empty() {
                    let stem = entry
                        .path()
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("mod");
                    format!("{}_{}.{}", item.publishedfileid, stem, ext)
                } else {
                    format!("{}_{}", item.publishedfileid, fname)
                };
                let dst_file = target_root.join(out_name);
                copied_files.push(dst_file.clone());
                if let Err(e) = fs::copy(entry.path(), &dst_file) {
                    // Half a mod in the game's shared folder can't be tracked, so take it back out.
                    copied_files.iter().for_each(|f| remove_deployed_target(f));
                    return Err(e.into());
                }
            }

            // Persist deployed_files list in manifest for clean undeploy
            if let Ok(mut man) = self.store.manifest.write() {
                if let Some(g) = man.games.get_mut(app_id) {
                    if let Some(m) = g
                        .subscribed_items
                        .iter_mut()
                        .find(|m| m.publishedfileid == item.publishedfileid)
                    {
                        m.deployed_files = copied_files
                            .iter()
                            .map(|p| p.to_string_lossy().to_string())
                            .collect();
                    }
                }
            }

            self.store.logs.push(
                "DAEMON",
                format!(
                    "[flat_copy] Deployed {} file(s) for {} -> {}",
                    copied_files.len(),
                    item.publishedfileid,
                    target_root.display()
                ),
            );
            return Ok(copied_files.into_iter().next().unwrap_or(target_root));
        }

        remove_deployed_target(&dest_dir);

        match mode.as_str() {
            "direct_copy" => {
                if src_dir.is_dir() {
                    copy_dir_recursive(&src_dir, &dest_dir)?;
                } else {
                    fs::create_dir_all(&dest_dir)?;
                    if let Some(name) = src_dir.file_name() {
                        fs::copy(&src_dir, dest_dir.join(name))?;
                    }
                }
                self.store.logs.push(
                    "DAEMON",
                    format!(
                        "[direct_copy] Mirrored {} -> {}",
                        item.publishedfileid,
                        dest_dir.display()
                    ),
                );
                Ok(dest_dir)
            }
            "symlink" => {
                let mut linked = false;

                #[cfg(windows)]
                {
                    if std::os::windows::fs::symlink_dir(&src_dir, &dest_dir).is_ok() {
                        linked = true;
                    } else if src_dir.is_dir() {
                        let status = Command::new("cmd")
                            .args([
                                "/c",
                                "mklink",
                                "/J",
                                &dest_dir.to_string_lossy(),
                                &src_dir.to_string_lossy(),
                            ])
                            .creation_flags(CREATE_NO_WINDOW)
                            .output();
                        if let Ok(out) = status {
                            if out.status.success() && dest_dir.exists() {
                                linked = true;
                            }
                        }
                    }
                }

                #[cfg(unix)]
                {
                    if std::os::unix::fs::symlink(&src_dir, &dest_dir).is_ok() {
                        linked = true;
                    }
                }

                if linked {
                    self.store.logs.push(
                        "DAEMON",
                        format!(
                            "[symlink] Linked {} <=> {}",
                            dest_dir.display(),
                            src_dir.display()
                        ),
                    );
                } else {
                    copy_dir_recursive(&src_dir, &dest_dir)?;
                    self.store.logs.push(
                        "DAEMON",
                        format!(
                            "[symlink->copy fallback] Filesystem rejected link; copied -> {}",
                            dest_dir.display()
                        ),
                    );
                }
                Ok(dest_dir)
            }
            "gma_extract" => {
                let mut gma_files = Vec::new();
                let mut zip_files = Vec::new();
                for entry in WalkDir::new(&src_dir).into_iter().flatten() {
                    if entry.file_type().is_file() {
                        let ext = entry
                            .path()
                            .extension()
                            .and_then(|s| s.to_str())
                            .unwrap_or("")
                            .to_lowercase();
                        if ext == "gma" || ext == "bin" {
                            gma_files.push(entry.path().to_path_buf());
                        } else if ext == "zip" {
                            zip_files.push(entry.path().to_path_buf());
                        }
                    }
                }

                let gmad_bin = self.find_gmad_binary(app_id);

                if !gma_files.is_empty() {
                    fs::create_dir_all(&dest_dir)?;
                    for gma in gma_files {
                        let mut used_gmad = false;
                        if let Some(ref gmad) = gmad_bin {
                            if gma.extension().and_then(|s| s.to_str()).map(|s| s.eq_ignore_ascii_case("gma")).unwrap_or(false) {
                                let mut cmd = Command::new(gmad);
                                cmd.args([
                                    "extract",
                                    "-file",
                                    &gma.to_string_lossy(),
                                    "-out",
                                    &dest_dir.to_string_lossy(),
                                ]);
                                #[cfg(windows)]
                                cmd.creation_flags(CREATE_NO_WINDOW);

                                if let Ok(out) = cmd.output() {
                                    if out.status.success()
                                        && fs::read_dir(&dest_dir).map(|mut d| d.next().is_some()).unwrap_or(false)
                                    {
                                        used_gmad = true;
                                        self.store.logs.push(
                                            "DAEMON",
                                            format!(
                                                "[gma_extract] Extracted {} via gmad -> {}",
                                                gma.display(),
                                                dest_dir.display()
                                            ),
                                        );
                                    }
                                }
                            }
                        }

                        if !used_gmad {
                            let count = extract_gma_pure_rust(&gma, &dest_dir)?;
                            self.store.logs.push(
                                "DAEMON",
                                format!(
                                    "[gma_extract] Extracted {} file(s) from {} (pure-Rust parser) -> {}",
                                    count,
                                    gma.file_name().unwrap_or_default().to_string_lossy(),
                                    dest_dir.display()
                                ),
                            );
                        }
                    }
                    return Ok(dest_dir);
                }

                if !zip_files.is_empty() {
                    fs::create_dir_all(&dest_dir)?;
                    for zpath in &zip_files {
                        let file = fs::File::open(zpath)?;
                        let mut archive = zip::ZipArchive::new(file)?;
                        archive.extract(&dest_dir)?;
                    }
                    self.store.logs.push(
                        "DAEMON",
                        format!(
                            "[gma_extract] Unpacked {} zip archive(s) -> {}",
                            zip_files.len(),
                            dest_dir.display()
                        ),
                    );
                    return Ok(dest_dir);
                }

                copy_dir_recursive(&src_dir, &dest_dir)?;
                self.store.logs.push(
                    "DAEMON",
                    format!(
                        "[gma_extract] No .gma archive needed; copied unpacked addon -> {}",
                        dest_dir.display()
                    ),
                );
                Ok(dest_dir)
            }
            _ => anyhow::bail!("Unsupported deployment mode: {}", mode),
        }
    }

    pub fn deploy_game(&self, app_id: &str) -> anyhow::Result<Value> {
        let items_snapshot: Vec<SubscribedItem> = {
            let man = self.store.manifest.read().unwrap();
            let game = man
                .games
                .get(app_id)
                .ok_or_else(|| anyhow::anyhow!("Game AppID {} is not tracked.", app_id))?;
            game.subscribed_items.clone()
        };

        let mut deployed_ids = Vec::new();
        let mut skipped_ids = Vec::new();
        let mut failed: Vec<(String, String)> = Vec::new();
        let mut updated_targets: Vec<(String, String)> = Vec::new();

        for item in &items_snapshot {
            if !item.enabled {
                skipped_ids.push(item.publishedfileid.clone());
                continue;
            }
            if !item.local_cache_path.is_empty() && Path::new(&item.local_cache_path).exists() {
                match self.deploy_item(app_id, item) {
                    Ok(out_path) => {
                        updated_targets.push((
                            item.publishedfileid.clone(),
                            out_path.to_string_lossy().to_string(),
                        ));
                        deployed_ids.push(item.publishedfileid.clone());
                    }
                    Err(e) => {
                        self.store.logs.push(
                            "DAEMON",
                            format!("Could not deploy \"{}\": {}", item.title, e),
                        );
                        failed.push((item.publishedfileid.clone(), e.to_string()));
                    }
                }
            } else {
                skipped_ids.push(item.publishedfileid.clone());
            }
        }

        if let Ok(mut man) = self.store.manifest.write() {
            if let Some(game) = man.games.get_mut(app_id) {
                for (wid, target_str) in updated_targets {
                    if let Some(m) = game
                        .subscribed_items
                        .iter_mut()
                        .find(|m| m.publishedfileid == wid)
                    {
                        m.deployed_target_path = target_str;
                        if m.status == "error" && m.remote_time_updated <= m.time_updated {
                            m.status = "uptodate".to_string();
                            m.error_message.clear();
                        }
                    }
                }
                for (wid, reason) in &failed {
                    if let Some(m) = game
                        .subscribed_items
                        .iter_mut()
                        .find(|m| m.publishedfileid == *wid)
                    {
                        m.status = "error".to_string();
                        m.error_message = format!("Could not be added to the game: {}", reason);
                    }
                }
            }
        }

        let mode = self.store.get_rule_for_game(app_id, None).mode;
        self.store.save_manifest();
        self.store.logs.notify_state_changed();

        Ok(json!({
            "app_id": app_id,
            "mode": mode,
            "deployed_count": deployed_ids.len(),
            "deployed_ids": deployed_ids,
            "skipped_ids": skipped_ids,
            "failed_count": failed.len(),
        }))
    }
}
