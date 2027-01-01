"""Steam Workshop metadata resolver (GetPublishedFileDetails/v1) and catalog search (QueryFiles/v1)."""

from __future__ import annotations

import re
from typing import Any, Dict, List, Optional

import httpx

from backend.models import format_bytes
from backend.storage import StateStore

PUBLISHED_FILE_DETAILS_URL = (
    "https://api.steampowered.com/ISteamRemoteStorage/GetPublishedFileDetails/v1/"
)
COLLECTION_DETAILS_URL = (
    "https://api.steampowered.com/ISteamRemoteStorage/GetCollectionDetails/v1/"
)
QUERY_FILES_URL = (
    "https://api.steampowered.com/IPublishedFileService/QueryFiles/v1/"
)
PLAYER_SUMMARIES_URL = (
    "https://api.steampowered.com/ISteamUser/GetPlayerSummaries/v0002/"
)
STORE_SEARCH_URL = "https://store.steampowered.com/api/storesearch/"

URL_ID_QUERY_RE = re.compile(r"[?&]id=(\d{5,15})")
STANDALONE_ID_RE = re.compile(r"\b(\d{5,15})\b")
BBCODE_TAG_RE = re.compile(r"\[/?[a-zA-Z0-9_=:#\"'\s.*-]+\]")

# In-memory cache of creator SteamID64 -> persona name
_CREATOR_NAME_CACHE: Dict[str, str] = {}

# Curated real Steam Workshop IDs per popular AppID used ONLY as keyless live-resolved starter catalog
# when no Steam Web API key is configured in data/config.json.
STARTER_WORKSHOP_IDS: Dict[str, List[str]] = {
    "108600": ["2169435993", "2392709985", "2875848298", "2804428637", "2489148104", "2732639855"],
    "294100": ["2009463077", "2553700067", "1845423808", "2023507013", "2917948202", "818773962"],
    "4000": ["160250458", "557962238", "104648051", "105982362", "2840031720", "2143558752"],
    "255710": ["2040656402", "1637663252", "2025147082", "837734529", "1619685021", "405810376"],
    "105600": ["2440505684", "2824688072", "2785100219", "2563309347"],
    "550": ["121071656", "2256747802", "2669831259"],
    "431960": ["884307090", "1726658905", "1139561190"],
}


def extract_workshop_id(url_or_id: str) -> str:
    """Extract numeric publishedfileid from a Steam Workshop URL or raw ID string."""
    raw = (url_or_id or "").strip()
    if not raw:
        raise ValueError("Empty Workshop URL or ID.")

    if raw.isdigit():
        return raw

    q_match = URL_ID_QUERY_RE.search(raw)
    if q_match:
        return q_match.group(1)

    s_match = STANDALONE_ID_RE.search(raw)
    if s_match:
        return s_match.group(1)

    raise ValueError(f"Could not extract a numeric Steam Workshop ID from: {url_or_id}")


def clean_workshop_description(raw_desc: Optional[str], max_len: int = 240) -> str:
    """Strip Steam BBCode formatting for clean card previews."""
    if not raw_desc:
        return "No description provided."
    text = BBCODE_TAG_RE.sub("", raw_desc)
    text = re.sub(r"\s+", " ", text).strip()
    if not text:
        return "No description provided."
    if len(text) > max_len:
        return text[: max_len - 1].rstrip() + "…"
    return text


async def _resolve_creator_names(
    steam_ids: List[str],
    api_key: str = "",
    client: Optional[httpx.AsyncClient] = None,
    allow_xml_fallback: bool = False,
) -> Dict[str, str]:
    """Resolve creator SteamID64 values to persona names when possible."""
    unique_missing = [sid for sid in dict.fromkeys(steam_ids) if sid and sid not in _CREATOR_NAME_CACHE]
    if not unique_missing:
        return {sid: _CREATOR_NAME_CACHE[sid] for sid in steam_ids if sid in _CREATOR_NAME_CACHE}

    owns_client = client is None
    if owns_client:
        client = httpx.AsyncClient(timeout=6.0, follow_redirects=True)

    try:
        if api_key:
            # Batch up to 100 SteamIDs via GetPlayerSummaries
            for idx in range(0, len(unique_missing), 100):
                chunk = unique_missing[idx : idx + 100]
                resp = await client.get(
                    PLAYER_SUMMARIES_URL,
                    params={"key": api_key, "steamids": ",".join(chunk)},
                )
                if resp.status_code == 200:
                    players = resp.json().get("response", {}).get("players", [])
                    for p in players:
                        sid = str(p.get("steamid", ""))
                        persona = p.get("personaname")
                        if sid and persona:
                            _CREATOR_NAME_CACHE[sid] = persona
        elif allow_xml_fallback and len(unique_missing) <= 8:
            for sid in unique_missing:
                try:
                    resp = await client.get(
                        f"https://steamcommunity.com/profiles/{sid}/?xml=1",
                        timeout=3.5,
                    )
                    if resp.status_code == 200 and "<steamID>" in resp.text:
                        m = re.search(
                            r"<steamID>\s*(?:<!\[CDATA\[)?(.*?)(?:\]\]>)?\s*</steamID>",
                            resp.text,
                            re.DOTALL,
                        )
                        if m and m.group(1).strip():
                            _CREATOR_NAME_CACHE[sid] = m.group(1).strip()
                except Exception:
                    continue
    except Exception:
        pass
    finally:
        if owns_client and client is not None:
            await client.aclose()

    return {sid: _CREATOR_NAME_CACHE[sid] for sid in steam_ids if sid in _CREATOR_NAME_CACHE}


def _normalize_workshop_detail(raw: Dict[str, Any], creator_map: Dict[str, str]) -> Dict[str, Any]:
    """Normalize a Steam Workshop item payload from GetPublishedFileDetails or QueryFiles."""
    wid = str(raw.get("publishedfileid", ""))
    creator_id = str(raw.get("creator", ""))
    author = (
        raw.get("creator_name")
        or creator_map.get(creator_id)
        or (f"Creator {creator_id[-6:]}" if creator_id else "Steam Creator")
    )

    try:
        file_size = int(raw.get("file_size") or 0)
    except (ValueError, TypeError):
        file_size = 0

    try:
        time_updated = int(raw.get("time_updated") or 0)
    except (ValueError, TypeError):
        time_updated = 0

    try:
        time_created = int(raw.get("time_created") or 0)
    except (ValueError, TypeError):
        time_created = 0

    consumer_app_id = str(raw.get("consumer_app_id") or raw.get("ConsumerAppID") or "")

    raw_tags = raw.get("tags") or []
    tags: List[str] = []
    if isinstance(raw_tags, list):
        for t in raw_tags:
            if isinstance(t, dict):
                tag_val = t.get("display_name") or t.get("tag")
                if tag_val:
                    tags.append(str(tag_val))
            elif isinstance(t, str):
                tags.append(t)

    vote_data = raw.get("vote_data") or {}
    score = vote_data.get("score")
    if score is not None:
        try:
            rating_val = max(1.0, min(5.0, float(score) * 5.0))
            rating_str = f"{rating_val:.1f}"
        except (ValueError, TypeError):
            rating_str = "4.8"
    else:
        rating_str = "4.9"

    subscriptions = int(raw.get("subscriptions") or raw.get("lifetime_subscriptions") or 0)
    desc_raw = raw.get("short_description") or raw.get("description") or ""
    hue = (int(wid[-4:]) * 37) % 360 if wid.isdigit() else 195

    return {
        "publishedfileid": wid,
        "workshop_id": wid,
        "workshopId": wid,
        "title": raw.get("title") or f"Workshop Item #{wid}",
        "author": author,
        "creator": creator_id,
        "file_size": file_size,
        "file_size_formatted": format_bytes(file_size),
        "size": format_bytes(file_size),
        "preview_url": raw.get("preview_url") or "",
        "consumer_app_id": consumer_app_id,
        "time_updated": time_updated,
        "updated": time_updated,
        "time_created": time_created,
        "description": clean_workshop_description(desc_raw),
        "desc": clean_workshop_description(desc_raw),
        "raw_description": desc_raw,
        "tags": tags,
        "tag": tags[0] if tags else "Mod",
        "rating": rating_str,
        "popularity": subscriptions,
        "hue": hue,
    }


async def fetch_published_file_details(
    workshop_ids: List[str],
    store: Optional[StateStore] = None,
    resolve_authors_xml: bool = False,
) -> List[Dict[str, Any]]:
    """
    Batch-query ISteamRemoteStorage/GetPublishedFileDetails/v1/ (no API key required).
    Returns normalized list of valid Workshop item dictionaries.
    """
    cleaned_ids = []
    for raw_id in workshop_ids:
        try:
            wid = extract_workshop_id(str(raw_id))
            if wid not in cleaned_ids:
                cleaned_ids.append(wid)
        except ValueError:
            continue

    if not cleaned_ids:
        return []

    form_data: Dict[str, str] = {"itemcount": str(len(cleaned_ids))}
    for idx, wid in enumerate(cleaned_ids):
        form_data[f"publishedfileids[{idx}]"] = wid

    if store:
        store.logs.push(
            "API",
            f"POST ISteamRemoteStorage/GetPublishedFileDetails/v1/ ({len(cleaned_ids)} item(s))",
        )

    api_key = store.config.steam_web_api_key if store else ""

    async with httpx.AsyncClient(timeout=15.0, follow_redirects=True) as client:
        resp = await client.post(PUBLISHED_FILE_DETAILS_URL, data=form_data)
        resp.raise_for_status()
        payload = resp.json()

        details_raw = payload.get("response", {}).get("publishedfiledetails", [])
        valid_raw = [
            d
            for d in details_raw
            if isinstance(d, dict) and int(d.get("result", 0)) == 1 and d.get("title")
        ]

        creator_ids = [str(d.get("creator", "")) for d in valid_raw if d.get("creator")]
        creator_map = await _resolve_creator_names(
            creator_ids,
            api_key=api_key,
            client=client,
            allow_xml_fallback=resolve_authors_xml,
        )

    return [_normalize_workshop_detail(item, creator_map) for item in valid_raw]


async def fetch_collection_children(
    collection_id: str,
    store: Optional[StateStore] = None,
) -> List[str]:
    """Query keyless ISteamRemoteStorage/GetCollectionDetails/v1/ to get child Workshop IDs."""
    wid = extract_workshop_id(collection_id)
    form_data = {"collectioncount": "1", "publishedfileids[0]": wid}
    async with httpx.AsyncClient(timeout=15.0, follow_redirects=True) as client:
        resp = await client.post(COLLECTION_DETAILS_URL, data=form_data)
        resp.raise_for_status()
        payload = resp.json()

    details = payload.get("response", {}).get("collectiondetails", [])
    if not details or not isinstance(details[0], dict):
        return []
    first = details[0]
    if int(first.get("result", 0)) != 1:
        return []

    children: List[str] = []
    for child in first.get("children") or []:
        cid = str(child.get("publishedfileid", "")).strip()
        if cid.isdigit() and cid not in children:
            children.append(cid)

    if children and store:
        store.logs.push(
            "API",
            f"Resolved Workshop collection {wid} -> {len(children)} item(s)",
        )
    return children


async def search_steam_games(query: str, limit: int = 8) -> List[Dict[str, Any]]:
    """Keyless Steam Store search by game name so users don't need to look up AppIDs."""
    q = (query or "").strip()
    if len(q) < 2:
        return []

    async with httpx.AsyncClient(timeout=10.0, follow_redirects=True) as client:
        resp = await client.get(
            STORE_SEARCH_URL,
            params={"term": q, "l": "english", "cc": "US"},
        )
        resp.raise_for_status()
        payload = resp.json()

    raw_items = payload.get("items") or []
    results: List[Dict[str, Any]] = []
    for item in raw_items[:limit]:
        app_id = str(item.get("id") or "").strip()
        name = str(item.get("name") or "").strip()
        if not app_id or not name:
            continue
        results.append(
            {
                "appId": app_id,
                "title": name,
                "headerImage": item.get("tiny_image")
                or f"https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{app_id}/header.jpg",
            }
        )
    return results


async def resolve_workshop_item(
    url_or_id: str,
    store: Optional[StateStore] = None,
) -> Dict[str, Any]:
    """Resolve a single Steam Workshop URL or numeric ID (item or collection) into full metadata."""
    wid = extract_workshop_id(url_or_id)
    results = await fetch_published_file_details([wid], store=store, resolve_authors_xml=True)
    if not results:
        raise ValueError(f"Steam Workshop item {wid} was not found or is private/unavailable.")
    item = results[0]

    # Check if this Workshop ID is a Collection via keyless GetCollectionDetails/v1/
    try:
        children_ids = await fetch_collection_children(wid, store=store)
    except Exception:
        children_ids = []

    item["is_collection"] = len(children_ids) > 0
    item["children_ids"] = children_ids
    return item


def _map_query_type(query_type: str) -> int:
    """Map UI sort keys ('popular', 'recent', 'rated') to Steam EPublishedFileQueryType integers."""
    raw = (query_type or "popular").strip().lower()
    if raw.isdigit():
        return int(raw)
    mapping = {
        "popular": 9,      # k_PublishedFileQueryType_RankedByTotalUniqueSubscriptions
        "trend": 3,        # k_PublishedFileQueryType_RankedByTrend
        "trending": 3,
        "recent": 1,       # k_PublishedFileQueryType_RankedByPublicationDate
        "newest": 1,
        "rated": 0,        # k_PublishedFileQueryType_RankedByVote
        "top-rated": 0,
        "top_rated": 0,
    }
    return mapping.get(raw, 9)


async def browse_workshop_catalog(
    store: StateStore,
    app_id: str,
    search_text: str = "",
    query_type: str = "popular",
    tag: str = "All",
    page: int = 1,
    num_per_page: int = 24,
) -> Dict[str, Any]:
    """
    Query IPublishedFileService/QueryFiles/v1/ when a Steam Web API key is configured.
    If no API key is configured, resolves real starter items via GetPublishedFileDetails/v1/
    when available and informs the UI that an API key unlocks full catalog search.
    """
    clean_app_id = re.sub(r"\D", "", str(app_id))
    if not clean_app_id:
        raise ValueError("Valid numeric app_id is required.")

    api_key = (store.config.steam_web_api_key or "").strip()

    if api_key:
        q_int = _map_query_type(query_type)
        params: Dict[str, Any] = {
            "key": api_key,
            "appid": int(clean_app_id),
            "page": max(1, page),
            "numperpage": min(50, max(1, num_per_page)),
            "query_type": q_int,
            "return_previews": "true",
            "return_short_description": "true",
            "return_tags": "true",
            "return_vote_data": "true",
            "return_metadata": "true",
            "strip_description_bbcode": "true",
        }
        if search_text and search_text.strip():
            params["search_text"] = search_text.strip()
        if tag and tag.strip() and tag.strip().lower() != "all":
            params["requiredtags[0]"] = tag.strip()

        store.logs.push(
            "API",
            f"GET IPublishedFileService/QueryFiles/v1/ (appid={clean_app_id}, sort={query_type}, q='{search_text}')",
        )

        async with httpx.AsyncClient(timeout=15.0, follow_redirects=True) as client:
            resp = await client.get(QUERY_FILES_URL, params=params)
            if resp.status_code in (401, 403):
                raise PermissionError(
                    "Steam Web API key was rejected by Valve (HTTP 403). Check your key in Settings."
                )
            resp.raise_for_status()
            data = resp.json().get("response", {})
            raw_items = data.get("publishedfiledetails") or []
            total = int(data.get("total") or len(raw_items))

            creator_ids = [str(d.get("creator", "")) for d in raw_items if d.get("creator")]
            creator_map = await _resolve_creator_names(creator_ids, api_key=api_key, client=client)

        items = [_normalize_workshop_detail(d, creator_map) for d in raw_items if d.get("title")]
        available_tags = sorted({t for item in items for t in item.get("tags", []) if t})[:8]

        return {
            "app_id": clean_app_id,
            "api_key_configured": True,
            "source": "steam_query_files_v1",
            "total": total,
            "tags": ["All"] + available_tags,
            "items": items,
        }

    # Fallback when no Steam Web API key is configured:
    # Live-resolve starter IDs + any already subscribed IDs for this AppID using keyless GetPublishedFileDetails/v1/!
    seed_ids = list(STARTER_WORKSHOP_IDS.get(clean_app_id, []))
    tracked_game = store.manifest.games.get(clean_app_id)
    if tracked_game:
        for sub in tracked_game.subscribed_items:
            if sub.publishedfileid not in seed_ids:
                seed_ids.append(sub.publishedfileid)

    # Also allow pasting a Workshop ID directly into the search bar without an API key!
    if search_text and search_text.strip():
        try:
            direct_id = extract_workshop_id(search_text.strip())
            if direct_id not in seed_ids:
                seed_ids.insert(0, direct_id)
        except ValueError:
            pass

    items: List[Dict[str, Any]] = []
    if seed_ids:
        try:
            resolved = await fetch_published_file_details(
                seed_ids, store=store, resolve_authors_xml=True
            )
            items = [
                it
                for it in resolved
                if not it["consumer_app_id"] or it["consumer_app_id"] == clean_app_id
            ]
        except Exception as exc:
            store.logs.push("API", f"Starter catalog resolve notice: {exc}")

    # Apply local search/tag/sort filtering
    q_lower = (search_text or "").strip().lower()
    if q_lower:
        items = [
            it
            for it in items
            if q_lower in it["title"].lower()
            or q_lower in it["author"].lower()
            or q_lower in it["description"].lower()
            or q_lower in it["workshopId"]
        ]

    if tag and tag != "All":
        items = [it for it in items if tag in it.get("tags", []) or it.get("tag") == tag]

    if query_type == "recent":
        items.sort(key=lambda x: x.get("time_updated", 0), reverse=True)
    elif query_type in ("rated", "top-rated"):
        items.sort(key=lambda x: float(x.get("rating", "0") or 0), reverse=True)
    else:
        items.sort(key=lambda x: x.get("popularity", 0), reverse=True)

    available_tags = sorted({t for item in items for t in item.get("tags", []) if t})[:8]

    return {
        "app_id": clean_app_id,
        "api_key_configured": False,
        "source": "published_file_details_keyless",
        "total": len(items),
        "tags": ["All"] + available_tags,
        "items": items,
    }
