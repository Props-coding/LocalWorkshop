use crate::deployer::extract_gma_pure_rust;
use crate::models::{numeric_id, plain_path, SubscribedItem, TrackedGame};
use crate::scanner::{prune_missing_games, register_manual_game};
use crate::server::request_is_ours;
use crate::steamcmd::{diagnose_steamcmd_error, item_outcome};
use crate::storage::StateStore;
use crate::webview_bridge::{build_userscript_js, is_steam_community, parse_bridge_url};
use crate::workshop_api::normalize_workshop_detail;
use axum::http::{HeaderMap, HeaderValue};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

fn temp_dir(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("localworkshop-{}-{}-{}", name, std::process::id(), n));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A client that can't reach anything, so no test depends on Steam.
fn offline() -> reqwest::Client {
    reqwest::Client::builder()
        .proxy(reqwest::Proxy::all("http://127.0.0.1:9").unwrap())
        .build()
        .unwrap()
}

fn item(id: &str, status: &str) -> SubscribedItem {
    serde_json::from_value(json!({ "publishedfileid": id, "title": "Harmony", "status": status })).unwrap()
}

fn game(app_id: &str, install: &Path, items: Vec<SubscribedItem>) -> TrackedGame {
    TrackedGame {
        app_id: app_id.into(),
        title: "Test game".into(),
        header_image: String::new(),
        install_path: install.to_string_lossy().into(),
        detect_path: install.join("steam_appid.txt").to_string_lossy().into(),
        is_manual: false,
        subscribed_items: items,
    }
}

fn add_game(store: &StateStore, game: TrackedGame) {
    store.manifest.write().unwrap().games.insert(game.app_id.clone(), game);
}

fn first_item(store: &StateStore, app_id: &str) -> SubscribedItem {
    store.manifest.read().unwrap().games[app_id].subscribed_items[0].clone()
}

fn lines(text: &[&str]) -> Vec<String> {
    text.iter().map(|s| s.to_string()).collect()
}

#[test]
fn error_diagnosis_is_human_readable() {
    let e1 = diagnose_steamcmd_error(&lines(&["ERROR! Download item 123 failed (Access Denied)"]), 1);
    assert!(e1.to_lowercase().contains("anonymous"), "got: {}", e1);
    let e2 = diagnose_steamcmd_error(&lines(&["Rate Limit Exceeded"]), 1);
    assert!(e2.to_lowercase().contains("rate-limited"), "got: {}", e2);
}

// --- Who may use the local API ---

fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
    pairs.iter().map(|(k, v)| (k.parse().unwrap(), HeaderValue::from_static(v))).collect()
}

#[test]
fn only_our_own_window_may_use_the_api() {
    let own = "http://127.0.0.1:48920";
    let host = ("host", "127.0.0.1:48920");
    assert!(request_is_ours(&headers(&[host]), own));
    assert!(request_is_ours(&headers(&[host, ("origin", own), ("sec-fetch-site", "same-origin")]), own));

    assert!(!request_is_ours(&headers(&[host, ("origin", "https://evil.example")]), own));
    assert!(!request_is_ours(&headers(&[host, ("origin", "https://steamcommunity.com")]), own));
    assert!(!request_is_ours(&headers(&[host, ("origin", "null")]), own));
    assert!(!request_is_ours(&headers(&[host, ("origin", "http://127.0.0.1:3000")]), own));
    assert!(!request_is_ours(&headers(&[host, ("sec-fetch-site", "cross-site")]), own));
    // A site that points its own domain at this PC still announces that domain.
    assert!(!request_is_ours(&headers(&[("host", "evil.example:48920")]), own));
    assert!(!request_is_ours(&headers(&[]), own));
}

#[test]
fn ids_are_digits_only() {
    assert_eq!(numeric_id(" 294100 ").as_deref(), Some("294100"));
    for bad in ["", "0", "294100\nquit", "../..", "29 41", "-1", "999999999999999999999999"] {
        assert_eq!(numeric_id(bad), None, "{:?}", bad);
    }
}

// --- Subscribe on Steam's pages ---

#[test]
fn subscribe_clicks_are_read_from_the_bridge_address() {
    let read = |u: &str| parse_bridge_url(&url::Url::parse(u).unwrap());
    assert_eq!(
        read("https://localworkshop.invalid/subscribe?id=2009463077&app=294100"),
        Some(("2009463077".into(), Some("294100".into())))
    );
    assert_eq!(read("https://localworkshop.invalid/subscribe?id=2009463077"), Some(("2009463077".into(), None)));
    assert_eq!(read("https://localworkshop.invalid/subscribe?id=abc"), None);
    assert_eq!(read("https://steamcommunity.com/sharedfiles/filedetails/?id=2009463077"), None);
}

#[test]
fn the_page_script_never_calls_the_local_server() {
    // Steam's security policy blocks that, which is how Subscribe silently broke before.
    let js = build_userscript_js("294100", &["2009463077".into()]);
    assert!(!js.contains("fetch("));
    assert!(!js.contains("127.0.0.1"));
    assert!(js.contains("localworkshop.invalid"));
}

#[test]
fn workshop_window_only_opens_steam_community() {
    let ok = |u: &str| is_steam_community(&url::Url::parse(u).unwrap());
    assert!(ok("https://steamcommunity.com/app/294100/workshop/"));
    assert!(!ok("https://evilsteamcommunity.com/"));
    assert!(!ok("https://steamcommunity.com.evil.example/"));
    assert!(!ok("http://steamcommunity.com/app/294100/workshop/"));
    assert!(!ok("file:///etc/passwd"));
}

// --- Telling the truth about downloads ---

#[test]
fn each_item_gets_its_own_result() {
    let out = lines(&[
        "Downloading item 111 ...",
        "ERROR! Download item 111 failed (Failure).",
        "Success. Downloaded item 222 to \"/cache/294100/222\" (8235000 bytes) ",
        "ERROR! Timeout downloading item 333",
    ]);
    assert_eq!(item_outcome(&out, "111"), Some(false));
    assert_eq!(item_outcome(&out, "222"), Some(true));
    assert_eq!(item_outcome(&out, "333"), Some(false));
    assert_eq!(item_outcome(&out, "294100"), None);
    let retried = lines(&["ERROR! Download item 1 failed (Failure).", "Success. Downloaded item 1 to \"x\" (1 bytes)"]);
    assert_eq!(item_outcome(&retried, "1"), Some(true));
}

#[test]
fn no_rating_from_steam_means_no_rating_shown() {
    let with = normalize_workshop_detail(&json!({ "publishedfileid": "1", "vote_data": { "score": 0.9 } }), &HashMap::new());
    let without = normalize_workshop_detail(&json!({ "publishedfileid": "1" }), &HashMap::new());
    assert_eq!(with["rating"], "4.5");
    assert!(without["rating"].is_null());
}

#[cfg(unix)]
mod with_fake_steamcmd {
    use super::*;
    use crate::deployer::DeploymentEngine;
    use crate::steamcmd::SteamCMDManager;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    /// A stand-in for SteamCMD that prints what the real one prints and "downloads" one file.
    fn setup(script_body: &str, status: &str) -> (Arc<StateStore>, Arc<SteamCMDManager>, Arc<DeploymentEngine>, PathBuf) {
        let base = temp_dir("steamcmd");
        let exe = base.join("steamcmd.sh");
        fs::write(&exe, format!("#!/bin/sh\nC=\"{}/cache/steamapps/workshop/content/294100/2009463077\"\n{}\n", base.display(), script_body)).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir_all(base.join("data")).unwrap();
        fs::write(base.join("data/config.json"), json!({ "steamcmd_path": exe, "rules_version": 2 }).to_string()).unwrap();

        let store = StateStore::open(base.clone());
        let install = base.join("RimWorld");
        fs::create_dir_all(&install).unwrap();
        let mut it = item("2009463077", status);
        it.time_updated = 100;
        it.remote_time_updated = 200;
        add_game(&store, game("294100", &install, vec![it]));
        let steamcmd = SteamCMDManager::new(store.clone(), offline());
        let deployer = Arc::new(DeploymentEngine::new(store.clone()));
        (store, steamcmd, deployer, install)
    }

    fn cached_copy(base: &Path) -> PathBuf {
        let dir = base.join("cache/steamapps/workshop/content/294100/2009463077");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("old.txt"), "v1").unwrap();
        dir
    }

    #[tokio::test]
    async fn a_failed_update_is_not_reported_as_up_to_date() {
        let (store, steamcmd, deployer, _) =
            setup("echo 'ERROR! Download item 2009463077 failed (Access Denied).'", "outdated");
        cached_copy(&store.base_dir);
        let res = steamcmd.update_all_outdated(None, &deployer).await.unwrap();
        let after = first_item(&store, "294100");
        assert_eq!(res["updated"], 0);
        assert_eq!(after.status, "error");
        assert!(after.error_message.contains("anonymous"), "{}", after.error_message);
        assert_eq!(after.time_updated, 100, "the old version is still the installed one");
    }

    #[tokio::test]
    async fn a_good_update_lands_in_the_game() {
        let (store, steamcmd, deployer, install) = setup(
            "mkdir -p \"$C\"; echo v2 > \"$C/new.txt\"; echo \"Success. Downloaded item 2009463077 to \\\"$C\\\" (3 bytes)\"",
            "outdated",
        );
        let res = steamcmd.update_all_outdated(None, &deployer).await.unwrap();
        let after = first_item(&store, "294100");
        assert_eq!(res["updated"], 1);
        assert_eq!((after.status.as_str(), after.time_updated), ("uptodate", 200));
        assert!(install.join("Mods/Harmony_2009463077/new.txt").is_file());

        let off = steamcmd.toggle_item_enabled("2009463077", false, None, &deployer).await.unwrap().unwrap();
        assert!(!off.enabled);
        assert!(!install.join("Mods/Harmony_2009463077").exists());
        assert!(Path::new(&off.local_cache_path).join("new.txt").is_file(), "disabling keeps the download");

        steamcmd.toggle_item_enabled("2009463077", true, None, &deployer).await.unwrap();
        assert!(install.join("Mods/Harmony_2009463077/new.txt").is_file());
    }

    #[tokio::test]
    async fn a_mod_that_cannot_be_copied_says_so() {
        let (store, steamcmd, deployer, install) = setup(
            "mkdir -p \"$C\"; echo v2 > \"$C/new.txt\"; echo \"Success. Downloaded item 2009463077 to \\\"$C\\\" (3 bytes)\"",
            "outdated",
        );
        fs::write(install.join("Mods"), "a file is in the way").unwrap();
        steamcmd.update_all_outdated(None, &deployer).await.unwrap();
        let after = first_item(&store, "294100");
        assert_eq!(after.status, "error");
        assert!(after.error_message.starts_with("Downloaded, but"), "{}", after.error_message);
    }

    #[tokio::test]
    async fn steamcmd_not_starting_does_not_leave_mods_downloading() {
        let (store, steamcmd, deployer, _) = setup("", "outdated");
        fs::set_permissions(store.base_dir.join("steamcmd.sh"), fs::Permissions::from_mode(0o644)).unwrap();
        steamcmd.update_all_outdated(None, &deployer).await.unwrap();
        assert_eq!(first_item(&store, "294100").status, "error");
    }

    #[tokio::test]
    async fn turning_on_a_mod_without_files_is_an_error() {
        let (store, steamcmd, deployer, _) = setup("", "uptodate");
        let err = steamcmd.toggle_item_enabled("2009463077", true, None, &deployer).await.unwrap_err();
        assert!(err.to_string().contains("missing"), "{}", err);
        assert_eq!(first_item(&store, "294100").status, "error");
    }
}

// --- Not losing the mod list ---

#[test]
fn an_unplugged_drive_keeps_its_mods() {
    let base = temp_dir("prune");
    let store = StateStore::open(base.clone());
    let gone = base.join("unplugged");
    add_game(&store, game("294100", &gone, vec![item("2009463077", "uptodate")]));
    add_game(&store, game("413150", &gone, vec![]));
    prune_missing_games(&store, Some(&HashSet::new()));
    let man = store.manifest.read().unwrap();
    assert!(man.games.contains_key("294100"));
    assert!(!man.games.contains_key("413150"), "a missing game with no mods is still cleaned up");
}

#[test]
fn a_damaged_mod_list_is_kept_aside() {
    let base = temp_dir("damaged");
    fs::create_dir_all(base.join("data")).unwrap();
    fs::write(base.join("data/workshop_manifest.json"), "{ \"games\": { \"2941").unwrap();
    StateStore::open(base.clone());
    let kept = fs::read_to_string(base.join("data/workshop_manifest.json.bad")).unwrap();
    assert!(kept.contains("2941"));
}

#[test]
fn interrupted_downloads_can_be_retried() {
    let base = temp_dir("interrupted");
    let store = StateStore::open(base.clone());
    add_game(&store, game("294100", &base, vec![item("2009463077", "downloading")]));
    store.save_manifest();
    let after = first_item(&StateStore::open(base), "294100");
    assert_eq!(after.status, "error");
    assert!(after.error_message.contains("Retry"));
}

// --- Putting mods where each game looks ---

#[tokio::test]
async fn adding_a_game_by_hand_uses_its_preset() {
    let base = temp_dir("manual");
    let store = StateStore::open(base.clone());
    let add = |id: &'static str, mode: Option<&'static str>| {
        let (store, dir) = (store.clone(), base.to_string_lossy().to_string());
        async move {
            register_manual_game(&store, &offline(), id, &dir, None, mode, None).await.unwrap();
            store.get_rule_for_game(id, None)
        }
    };
    let l4d2 = add("550", None).await;
    assert_eq!(l4d2.mode, "flat_copy");
    assert!(Path::new(&l4d2.target_path).ends_with("left4dead2/addons"));
    let gmod = add("4000", Some("")).await;
    assert_eq!(gmod.mode, "gma_extract");
    let chosen = add("294100", Some("symlink")).await;
    assert_eq!(chosen.mode, "symlink");

    let missing = register_manual_game(&store, &offline(), "550", "/no/such/folder", None, None, None).await;
    assert!(missing.unwrap_err().to_string().contains("doesn't exist"));
}

#[test]
fn version_1_rules_move_to_the_right_folder_once() {
    let base = temp_dir("upgrade");
    let install = base.join("Left 4 Dead 2");
    let store = StateStore::open(base.clone());
    add_game(&store, game("550", &install, vec![]));
    add_game(&store, game("294100", &base.join("RimWorld"), vec![]));
    store.save_manifest();
    let old = json!({
        "deployment_rules": {
            "550": { "mode": "direct_copy", "target_path": install.join("Mods") },
            "294100": { "mode": "symlink", "target_path": base.join("RimWorld/Mods") }
        }
    });
    fs::write(base.join("data/config.json"), old.to_string()).unwrap();

    let store = StateStore::open(base.clone());
    let rule = store.get_rule_for_game("550", None);
    assert_eq!(rule.mode, "flat_copy");
    assert!(Path::new(&rule.target_path).ends_with("left4dead2/addons"));
    assert_eq!(store.get_rule_for_game("294100", None).mode, "symlink", "a chosen rule is left alone");

    // Someone who then sets it back on purpose keeps their choice.
    store.config.write().unwrap().deployment_rules.get_mut("550").unwrap().mode = "direct_copy".into();
    store.config.write().unwrap().deployment_rules.get_mut("550").unwrap().target_path =
        install.join("Mods").to_string_lossy().into();
    store.save_config();
    assert_eq!(StateStore::open(base).get_rule_for_game("550", None).mode, "direct_copy");
}

#[test]
fn windows_paths_lose_their_raw_prefix() {
    assert_eq!(plain_path(r"\\?\C:\Games\RimWorld"), r"C:\Games\RimWorld");
    assert_eq!(plain_path(r"\\?\UNC\nas\games"), r"\\nas\games");
    assert_eq!(plain_path("/home/me/Games"), "/home/me/Games");
}

#[test]
fn a_damaged_gma_is_refused_without_eating_memory() {
    let dir = temp_dir("gma");
    let mut gma = b"GMAD\x01".to_vec();
    gma.extend([0u8; 16]);
    gma.extend(b"name\0desc\0author\0");
    gma.extend([0u8; 4]);
    gma.extend(1u32.to_le_bytes());
    gma.extend(b"lua/a.lua\0");
    gma.extend((1i64 << 50).to_le_bytes());
    gma.extend([0u8; 4]);
    gma.extend(0u32.to_le_bytes());
    let file = dir.join("bad.gma");
    fs::write(&file, gma).unwrap();
    let err = extract_gma_pure_rust(&file, &dir.join("out")).unwrap_err();
    assert!(err.to_string().contains("Damaged"), "{}", err);
}
