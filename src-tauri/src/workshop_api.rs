use crate::models::format_bytes;
use crate::storage::StateStore;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

const PUBLISHED_FILE_DETAILS_URL: &str =
    "https://api.steampowered.com/ISteamRemoteStorage/GetPublishedFileDetails/v1/";
const COLLECTION_DETAILS_URL: &str =
    "https://api.steampowered.com/ISteamRemoteStorage/GetCollectionDetails/v1/";
const QUERY_FILES_URL: &str =
    "https://api.steampowered.com/IPublishedFileService/QueryFiles/v1/";
const PLAYER_SUMMARIES_URL: &str =
    "https://api.steampowered.com/ISteamUser/GetPlayerSummaries/v0002/";
const STORE_SEARCH_URL: &str = "https://store.steampowered.com/api/storesearch/";

fn url_id_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[?&]id=(\d{5,15})").unwrap())
}

fn standalone_id_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b(\d{5,15})\b").unwrap())
}

fn bbcode_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"\[/?[a-zA-Z0-9_=:#"'\s.*-]+\]"#).unwrap())
}

fn creator_cache() -> &'static RwLock<HashMap<String, String>> {
    static CACHE: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn tag_groups_cache() -> &'static RwLock<HashMap<String, Vec<Value>>> {
    static CACHE: OnceLock<RwLock<HashMap<String, Vec<Value>>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn readytouse_tags_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"\\"readytouse_tags\\":(\[.*?\]\}\])"#).unwrap())
}

pub async fn fetch_workshop_tag_groups(
    app_id: &str,
    client: &reqwest::Client,
) -> Vec<Value> {
    let clean_app_id: String = app_id.chars().filter(|c| c.is_ascii_digit()).collect();
    if clean_app_id.is_empty() {
        return Vec::new();
    }

    if let Ok(cache) = tag_groups_cache().read() {
        if let Some(cached) = cache.get(&clean_app_id) {
            return cached.clone();
        }
    }

    let url = format!("https://steamcommunity.com/workshop/browse/?appid={}", clean_app_id);
    let html = match client.get(&url).send().await {
        Ok(resp) if resp.status().is_success() => resp.text().await.unwrap_or_default(),
        _ => return Vec::new(),
    };

    let mut groups_out: Vec<Value> = Vec::new();
    if let Some(caps) = readytouse_tags_re().captures(&html) {
        if let Some(m) = caps.get(1) {
            let unescaped = m
                .as_str()
                .replace("\\\"", "\"")
                .replace("\\\\", "\\");
            if let Ok(parsed) = serde_json::from_str::<Vec<Value>>(&unescaped) {
                for g in parsed {
                    let gname = g
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if gname.is_empty() || gname.starts_with('#') {
                        continue;
                    }
                    let mut tags = Vec::new();
                    if let Some(arr) = g.get("tags").and_then(|v| v.as_array()) {
                        for t in arr {
                            let admin_only = t
                                .get("admin_only")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            if admin_only {
                                continue;
                            }
                            let name = t.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
                            let display = t
                                .get("display_name")
                                .and_then(|v| v.as_str())
                                .unwrap_or(name)
                                .trim();
                            if !name.is_empty() {
                                tags.push(json!({
                                    "name": name,
                                    "display_name": display,
                                }));
                            }
                        }
                    }
                    if !tags.is_empty() {
                        groups_out.push(json!({
                            "name": gname,
                            "tags": tags,
                        }));
                    }
                }
            }
        }
    }

    if let Ok(mut cache) = tag_groups_cache().write() {
        cache.insert(clean_app_id, groups_out.clone());
    }
    groups_out
}

fn starter_workshop_ids(app_id: &str) -> &'static [&'static str] {
    match app_id {
        "108600" => &[
            "2169435993",
            "2392709985",
            "2875848298",
            "2619072426",
            "2313387159",
            "2694448564",
        ],
        "294100" => &[
            "2009463077",
            "818773962",
            "735106432",
            "2023507013",
            "1279012058",
            "1508850027",
        ],
        "4000" => &[
            "160250458",
            "557962238",
            "104648051",
            "105982362",
            "2840031720",
            "2143558752",
        ],
        "255710" => &[
            "2040656402",
            "1637663252",
            "2025147082",
            "837734529",
            "1619685021",
            "405810376",
        ],
        "105600" => &["2440505684", "2824688072", "2785100219", "2563309347"],
        "550" => &["121071656", "2256747802", "2669831259"],
        "431960" => &["884307090", "1726658905", "1139561190"],
        _ => &[],
    }
}

pub fn extract_workshop_id(url_or_id: &str) -> anyhow::Result<String> {
    let raw = url_or_id.trim();
    if raw.is_empty() {
        anyhow::bail!("Empty Workshop URL or ID.");
    }
    if raw.chars().all(|c| c.is_ascii_digit()) {
        return Ok(raw.to_string());
    }
    if let Some(caps) = url_id_re().captures(raw) {
        if let Some(m) = caps.get(1) {
            return Ok(m.as_str().to_string());
        }
    }
    if let Some(caps) = standalone_id_re().captures(raw) {
        if let Some(m) = caps.get(1) {
            return Ok(m.as_str().to_string());
        }
    }
    anyhow::bail!("Could not extract a numeric Steam Workshop ID from: {}", url_or_id)
}

pub fn clean_workshop_description(raw_desc: Option<&str>, max_len: usize) -> String {
    let raw = match raw_desc {
        Some(s) if !s.trim().is_empty() => s,
        _ => return "No description provided.".to_string(),
    };
    let stripped = bbcode_re().replace_all(raw, "");
    let collapsed = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return "No description provided.".to_string();
    }
    if collapsed.chars().count() > max_len {
        let truncated: String = collapsed.chars().take(max_len.saturating_sub(1)).collect();
        format!("{}…", truncated.trim_end())
    } else {
        collapsed
    }
}

async fn resolve_creator_names(
    steam_ids: &[String],
    api_key: &str,
    client: &reqwest::Client,
) -> HashMap<String, String> {
    let mut missing = Vec::new();
    {
        let cache = creator_cache().read().unwrap();
        for sid in steam_ids {
            if !sid.is_empty() && !cache.contains_key(sid) && !missing.contains(sid) {
                missing.push(sid.clone());
            }
        }
    }

    if !missing.is_empty() && !api_key.is_empty() {
        for chunk in missing.chunks(100) {
            let joined = chunk.join(",");
            if let Ok(resp) = client
                .get(PLAYER_SUMMARIES_URL)
                .query(&[("key", api_key), ("steamids", &joined)])
                .send()
                .await
            {
                if let Ok(val) = resp.json::<Value>().await {
                    if let Some(players) = val
                        .pointer("/response/players")
                        .and_then(|v| v.as_array())
                    {
                        if let Ok(mut cache) = creator_cache().write() {
                            for p in players {
                                if let (Some(sid), Some(persona)) = (
                                    p.get("steamid").and_then(|v| v.as_str()),
                                    p.get("personaname").and_then(|v| v.as_str()),
                                ) {
                                    cache.insert(sid.to_string(), persona.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let cache = creator_cache().read().unwrap();
    let mut out = HashMap::new();
    for sid in steam_ids {
        if let Some(name) = cache.get(sid) {
            out.insert(sid.clone(), name.clone());
        }
    }
    out
}

fn val_to_u64(v: Option<&Value>) -> u64 {
    match v {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(Value::String(s)) => s.parse::<u64>().unwrap_or(0),
        _ => 0,
    }
}

fn val_to_string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

pub(crate) fn normalize_workshop_detail(raw: &Value, creator_map: &HashMap<String, String>) -> Value {
    let wid = val_to_string(raw.get("publishedfileid"));
    let creator_id = val_to_string(raw.get("creator"));
    // Steam only tells us names when an API key is set. Empty means "don't show an author".
    let author = raw
        .get("creator_name")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| creator_map.get(&creator_id).cloned())
        .unwrap_or_default();

    let file_size = val_to_u64(raw.get("file_size"));
    let time_updated = val_to_u64(raw.get("time_updated"));
    let time_created = val_to_u64(raw.get("time_created"));
    let consumer_app_id = {
        let a = val_to_string(raw.get("consumer_app_id"));
        if !a.is_empty() {
            a
        } else {
            val_to_string(raw.get("ConsumerAppID"))
        }
    };

    let mut tags: Vec<String> = Vec::new();
    if let Some(arr) = raw.get("tags").and_then(|v| v.as_array()) {
        for t in arr {
            if let Some(s) = t.as_str() {
                tags.push(s.to_string());
            } else if let Some(s) = t
                .get("display_name")
                .or_else(|| t.get("tag"))
                .and_then(|v| v.as_str())
            {
                tags.push(s.to_string());
            }
        }
    }

    let rating_str = raw
        .pointer("/vote_data/score")
        .and_then(|v| v.as_f64())
        .map(|s| format!("{:.1}", (s * 5.0).clamp(1.0, 5.0)));

    let popularity = val_to_u64(raw.get("subscriptions").or_else(|| raw.get("lifetime_subscriptions")));
    let desc_raw = raw
        .get("short_description")
        .or_else(|| raw.get("description"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let cleaned_desc = clean_workshop_description(Some(desc_raw), 240);

    let hue = wid
        .get(wid.len().saturating_sub(4)..)
        .and_then(|s| s.parse::<u64>().ok())
        .map(|n| (n * 37) % 360)
        .unwrap_or(195);

    let title = raw
        .get("title")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("Workshop Item #{}", wid));

    let tag_first = tags.first().cloned().unwrap_or_else(|| "Mod".to_string());
    let size_fmt = format_bytes(file_size);

    json!({
        "publishedfileid": wid,
        "workshop_id": wid,
        "workshopId": wid,
        "title": title,
        "author": author,
        "creator": creator_id,
        "file_size": file_size,
        "file_size_formatted": size_fmt,
        "size": size_fmt,
        "preview_url": raw.get("preview_url").and_then(|v| v.as_str()).unwrap_or(""),
        "consumer_app_id": consumer_app_id,
        "time_updated": time_updated,
        "updated": time_updated,
        "time_created": time_created,
        "description": cleaned_desc,
        "desc": cleaned_desc,
        "raw_description": desc_raw,
        "tags": tags,
        "tag": tag_first,
        "rating": rating_str,
        "popularity": popularity,
        "hue": hue,
    })
}

pub async fn fetch_published_file_details(
    workshop_ids: &[String],
    store: Option<&Arc<StateStore>>,
    client: &reqwest::Client,
) -> anyhow::Result<Vec<Value>> {
    let mut cleaned: Vec<String> = Vec::new();
    for raw in workshop_ids {
        if let Ok(wid) = extract_workshop_id(raw) {
            if !cleaned.contains(&wid) {
                cleaned.push(wid);
            }
        }
    }
    if cleaned.is_empty() {
        return Ok(Vec::new());
    }

    let mut form: Vec<(String, String)> = vec![("itemcount".to_string(), cleaned.len().to_string())];
    for (idx, wid) in cleaned.iter().enumerate() {
        form.push((format!("publishedfileids[{}]", idx), wid.clone()));
    }

    if let Some(st) = store {
        st.logs.push(
            "API",
            format!(
                "POST ISteamRemoteStorage/GetPublishedFileDetails/v1/ ({} item(s))",
                cleaned.len()
            ),
        );
    }

    let api_key = store
        .and_then(|st| st.config.read().ok().map(|c| c.steam_web_api_key.clone()))
        .unwrap_or_default();

    let resp = client
        .post(PUBLISHED_FILE_DETAILS_URL)
        .form(&form)
        .send()
        .await?
        .error_for_status()?;
    let payload: Value = resp.json().await?;

    let valid_raw: Vec<&Value> = payload
        .pointer("/response/publishedfiledetails")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|d| {
                    val_to_u64(d.get("result")) == 1
                        && d.get("title")
                            .and_then(|t| t.as_str())
                            .map(|s| !s.is_empty())
                            .unwrap_or(false)
                })
                .collect()
        })
        .unwrap_or_default();

    let creator_ids: Vec<String> = valid_raw
        .iter()
        .map(|d| val_to_string(d.get("creator")))
        .filter(|s| !s.is_empty())
        .collect();
    let creator_map = resolve_creator_names(&creator_ids, &api_key, client).await;

    Ok(valid_raw
        .into_iter()
        .map(|d| normalize_workshop_detail(d, &creator_map))
        .collect())
}

pub async fn fetch_collection_children(
    collection_id: &str,
    store: Option<&Arc<StateStore>>,
    client: &reqwest::Client,
) -> anyhow::Result<Vec<String>> {
    let wid = extract_workshop_id(collection_id)?;
    let form = [
        ("collectioncount", "1"),
        ("publishedfileids[0]", wid.as_str()),
    ];
    let resp = client
        .post(COLLECTION_DETAILS_URL)
        .form(&form)
        .send()
        .await?
        .error_for_status()?;
    let payload: Value = resp.json().await?;

    let first = match payload
        .pointer("/response/collectiondetails/0")
    {
        Some(v) => v,
        None => return Ok(Vec::new()),
    };

    if val_to_u64(first.get("result")) != 1 {
        return Ok(Vec::new());
    }

    let mut children = Vec::new();
    if let Some(arr) = first.get("children").and_then(|v| v.as_array()) {
        for c in arr {
            let cid = val_to_string(c.get("publishedfileid"));
            if !cid.is_empty() && cid.chars().all(|ch| ch.is_ascii_digit()) && !children.contains(&cid) {
                children.push(cid);
            }
        }
    }

    if !children.is_empty() {
        if let Some(st) = store {
            st.logs.push(
                "API",
                format!(
                    "Resolved Workshop collection {} -> {} item(s)",
                    wid,
                    children.len()
                ),
            );
        }
    }
    Ok(children)
}

pub async fn search_steam_games(query: &str, client: &reqwest::Client) -> anyhow::Result<Vec<Value>> {
    let q = query.trim();
    if q.len() < 2 {
        return Ok(Vec::new());
    }
    let resp = client
        .get(STORE_SEARCH_URL)
        .query(&[("term", q), ("l", "english"), ("cc", "US")])
        .send()
        .await?
        .error_for_status()?;
    let payload: Value = resp.json().await?;

    let mut results = Vec::new();
    if let Some(items) = payload.get("items").and_then(|v| v.as_array()) {
        for item in items.iter().take(8) {
            let app_id = val_to_string(item.get("id"));
            let title = item.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
            if app_id.is_empty() || title.is_empty() {
                continue;
            }
            let header = item
                .get("tiny_image")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    format!(
                        "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{}/header.jpg",
                        app_id
                    )
                });
            results.push(json!({
                "appId": app_id,
                "title": title,
                "headerImage": header,
            }));
        }
    }
    Ok(results)
}

pub async fn resolve_workshop_item(
    url_or_id: &str,
    store: Option<&Arc<StateStore>>,
    client: &reqwest::Client,
) -> anyhow::Result<Value> {
    let wid = extract_workshop_id(url_or_id)?;
    let mut results = fetch_published_file_details(&[wid.clone()], store, client).await?;
    let mut item = results
        .pop()
        .ok_or_else(|| anyhow::anyhow!("Steam Workshop item {} was not found or is private/unavailable.", wid))?;

    let children = fetch_collection_children(&wid, store, client)
        .await
        .unwrap_or_default();
    if let Some(obj) = item.as_object_mut() {
        obj.insert("is_collection".to_string(), json!(!children.is_empty()));
        obj.insert("children_ids".to_string(), json!(children));
    }
    Ok(item)
}

fn map_query_type(query_type: &str) -> u32 {
    let low = query_type.trim().to_lowercase();
    if let Ok(n) = low.parse::<u32>() {
        return n;
    }
    match low.as_str() {
        "trend" | "trending" => 3,
        "recent" | "newest" => 1,
        "rated" | "top-rated" | "top_rated" => 0,
        _ => 9,
    }
}

fn rank_tags_by_frequency(items: &[Value]) -> (Vec<String>, Vec<Value>) {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for it in items {
        if let Some(arr) = it.get("tags").and_then(|v| v.as_array()) {
            let mut seen_on_item = std::collections::HashSet::new();
            for t in arr {
                if let Some(s) = t.as_str() {
                    let clean = s.trim();
                    if !clean.is_empty() && seen_on_item.insert(clean.to_string()) {
                        *counts.entry(clean.to_string()).or_insert(0) += 1;
                    }
                }
            }
        }
    }
    let mut pairs: Vec<(String, usize)> = counts.into_iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    pairs.truncate(40);

    let mut tags = vec!["All".to_string()];
    let mut tag_counts = Vec::new();
    for (name, count) in pairs {
        tags.push(name.clone());
        tag_counts.push(json!({ "tag": name, "count": count }));
    }
    (tags, tag_counts)
}

pub async fn browse_workshop_catalog(
    store: &Arc<StateStore>,
    client: &reqwest::Client,
    app_id: &str,
    search_text: &str,
    query_type: &str,
    required_tags: &[String],
    excluded_tags: &[String],
    page: u32,
) -> anyhow::Result<Value> {
    let clean_app_id: String = app_id.chars().filter(|c| c.is_ascii_digit()).collect();
    if clean_app_id.is_empty() {
        anyhow::bail!("Valid numeric app_id is required.");
    }

    let api_key = store
        .config
        .read()
        .map(|c| c.steam_web_api_key.trim().to_string())
        .unwrap_or_default();

    let per_page: u32 = 24;
    let current_page = page.max(1);

    if !api_key.is_empty() {
        let q_int = map_query_type(query_type);
        let mut params: Vec<(String, String)> = vec![
            ("key".into(), api_key.clone()),
            ("appid".into(), clean_app_id.clone()),
            ("page".into(), current_page.to_string()),
            ("numperpage".into(), per_page.to_string()),
            ("query_type".into(), q_int.to_string()),
            ("return_previews".into(), "true".into()),
            ("return_short_description".into(), "true".into()),
            ("return_tags".into(), "true".into()),
            ("return_vote_data".into(), "true".into()),
            ("return_metadata".into(), "true".into()),
            ("strip_description_bbcode".into(), "true".into()),
        ];
        if !search_text.trim().is_empty() {
            params.push(("search_text".into(), search_text.trim().to_string()));
        }
        let clean_req: Vec<&str> = required_tags
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
            .collect();
        for (idx, t) in clean_req.iter().enumerate() {
            params.push((format!("requiredtags[{}]", idx), (*t).to_string()));
        }
        if clean_req.len() > 1 {
            params.push(("match_all_tags".into(), "true".into()));
        }
        let clean_exc: Vec<&str> = excluded_tags
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        for (idx, t) in clean_exc.iter().enumerate() {
            params.push((format!("excludedtags[{}]", idx), (*t).to_string()));
        }

        store.logs.push(
            "API",
            format!(
                "GET IPublishedFileService/QueryFiles/v1/ (appid={}, p={}, +{}, -{}, q='{}')",
                clean_app_id,
                current_page,
                clean_req.len(),
                clean_exc.len(),
                search_text
            ),
        );

        let resp = client.get(QUERY_FILES_URL).query(&params).send().await?;
        if resp.status().as_u16() == 401 || resp.status().as_u16() == 403 {
            anyhow::bail!("Steam Web API key was rejected by Valve (HTTP 403). Check your key in Settings.");
        }
        let payload: Value = resp.error_for_status()?.json().await?;
        let raw_items = payload
            .pointer("/response/publishedfiledetails")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let total = val_to_u64(payload.pointer("/response/total")).max(raw_items.len() as u64);
        let total_pages = ((total as f64) / (per_page as f64)).ceil().max(1.0) as u64;

        let creator_ids: Vec<String> = raw_items
            .iter()
            .map(|d| val_to_string(d.get("creator")))
            .filter(|s| !s.is_empty())
            .collect();
        let creator_map = resolve_creator_names(&creator_ids, &api_key, client).await;

        let items: Vec<Value> = raw_items
            .iter()
            .filter(|d| d.get("title").and_then(|t| t.as_str()).map(|s| !s.is_empty()).unwrap_or(false))
            .map(|d| normalize_workshop_detail(d, &creator_map))
            .collect();

        let (tags, tag_counts) = rank_tags_by_frequency(&items);

        return Ok(json!({
            "app_id": clean_app_id,
            "api_key_configured": true,
            "source": "steam_query_files_v1",
            "total": total,
            "page": current_page,
            "per_page": per_page,
            "total_pages": total_pages,
            "tags": tags,
            "tag_counts": tag_counts,
            "items": items,
        }));
    }

    // Keyless starter + subscribed + direct-ID search
    let mut seed_ids: Vec<String> = starter_workshop_ids(&clean_app_id)
        .iter()
        .map(|s| s.to_string())
        .collect();

    if let Ok(man) = store.manifest.read() {
        if let Some(game) = man.games.get(&clean_app_id) {
            for sub in &game.subscribed_items {
                if !seed_ids.contains(&sub.publishedfileid) {
                    seed_ids.push(sub.publishedfileid.clone());
                }
            }
        }
    }

    if !search_text.trim().is_empty() {
        if let Ok(direct_id) = extract_workshop_id(search_text.trim()) {
            if !seed_ids.contains(&direct_id) {
                seed_ids.insert(0, direct_id);
            }
        }
    }

    let mut items: Vec<Value> = if !seed_ids.is_empty() {
        fetch_published_file_details(&seed_ids, Some(store), client)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|it| {
                let ca = it.get("consumer_app_id").and_then(|v| v.as_str()).unwrap_or("");
                ca.is_empty() || ca == clean_app_id
            })
            .collect()
    } else {
        Vec::new()
    };

    let q_low = search_text.trim().to_lowercase();
    if !q_low.is_empty() {
        items.retain(|it| {
            let t = it.get("title").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
            let a = it.get("author").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
            let d = it.get("description").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
            let id = it.get("workshopId").and_then(|v| v.as_str()).unwrap_or("");
            t.contains(&q_low) || a.contains(&q_low) || d.contains(&q_low) || id.contains(&q_low)
        });
    }

    if !required_tags.is_empty() {
        for req_t in required_tags {
            let rt = req_t.trim();
            if rt.is_empty() || rt.eq_ignore_ascii_case("all") {
                continue;
            }
            items.retain(|it| {
                it.get("tag").and_then(|v| v.as_str()) == Some(rt)
                    || it
                        .get("tags")
                        .and_then(|v| v.as_array())
                        .map(|arr| arr.iter().any(|x| x.as_str() == Some(rt)))
                        .unwrap_or(false)
            });
        }
    }

    if !excluded_tags.is_empty() {
        for exc_t in excluded_tags {
            let et = exc_t.trim();
            if et.is_empty() {
                continue;
            }
            items.retain(|it| {
                it.get("tag").and_then(|v| v.as_str()) != Some(et)
                    && !it
                        .get("tags")
                        .and_then(|v| v.as_array())
                        .map(|arr| arr.iter().any(|x| x.as_str() == Some(et)))
                        .unwrap_or(false)
            });
        }
    }

    match query_type {
        "recent" => items.sort_by_key(|x| std::cmp::Reverse(val_to_u64(x.get("time_updated")))),
        "rated" | "top-rated" => items.sort_by(|a, b| {
            let ra = a.get("rating").and_then(|v| v.as_str()).and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
            let rb = b.get("rating").and_then(|v| v.as_str()).and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
            rb.partial_cmp(&ra).unwrap_or(std::cmp::Ordering::Equal)
        }),
        _ => items.sort_by_key(|x| std::cmp::Reverse(val_to_u64(x.get("popularity")))),
    }

    let (tags, tag_counts) = rank_tags_by_frequency(&items);

    Ok(json!({
        "app_id": clean_app_id,
        "api_key_configured": false,
        "source": "published_file_details_keyless",
        "total": items.len(),
        "page": 1,
        "per_page": per_page,
        "total_pages": 1,
        "tags": tags,
        "tag_counts": tag_counts,
        "items": items,
    }))
}
