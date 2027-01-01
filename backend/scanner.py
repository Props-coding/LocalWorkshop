"""Local Game Library Scanner & Steam Store AppDetails resolver."""

from __future__ import annotations

import os
import re
import time
from pathlib import Path
from typing import Dict, List, Optional, Tuple

import httpx

from backend.models import (
    AppMetadataCacheEntry,
    DeploymentRule,
    TrackedGame,
    normalize_deployment_mode,
)
from backend.storage import StateStore

SKIP_DIR_NAMES = {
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
}

IGNORED_EXE_PREFIXES = (
    "unins",
    "vc_redist",
    "vcredist",
    "dxsetup",
    "unitycrashhandler",
    "crashreport",
    "steamcmd",
    "quicksfv",
)

ENGINE_SUBFOLDER_NAMES = {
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
}

INI_APPID_PATTERN = re.compile(r"^\s*app_?id\s*=\s*(\d+)\s*(?:[#;].*)?$", re.IGNORECASE | re.MULTILINE)
DIGITS_PATTERN = re.compile(r"\b(\d{2,10})\b")


def _has_direct_game_exe(directory: Path) -> bool:
    """Check if `directory` itself directly contains a game .exe."""
    try:
        for entry in os.scandir(directory):
            if entry.is_file():
                lower = entry.name.lower()
                if lower.endswith(".exe") and not lower.startswith(IGNORED_EXE_PREFIXES):
                    return True
    except OSError:
        return False
    return False


def _has_game_executable(directory: Path, max_sub_depth: int = 3) -> bool:
    """Check if `directory` (or binary subfolder up to `max_sub_depth`) contains a game .exe."""
    base_parts = len(directory.parts)
    try:
        for root, dirs, files in os.walk(directory):
            rel_depth = len(Path(root).parts) - base_parts
            if rel_depth >= max_sub_depth:
                dirs[:] = []
            dirs[:] = [d for d in dirs if d.lower() not in SKIP_DIR_NAMES]
            for fname in files:
                lower = fname.lower()
                if lower.endswith(".exe") and not lower.startswith(IGNORED_EXE_PREFIXES):
                    return True
    except OSError:
        return False
    return False


def _resolve_game_root(marker_file: Path, scan_root: Path) -> Path:
    """
    Given a detected steam_appid.txt or .ini file (even deep inside Unity `*_Data/Plugins/x86_64`
    or Unreal `Engine/Binaries/ThirdParty/Steamworks/...`), walk up to find the enclosing game root.
    """
    scan_root_resolved = scan_root.resolve()
    cur = marker_file.parent.resolve()

    # 1. Walk upward looking for the closest non-engine ancestor directory that directly houses the game .exe
    probe = cur
    while probe != scan_root_resolved and scan_root_resolved in probe.parents:
        name_low = probe.name.lower()
        if (
            name_low not in ENGINE_SUBFOLDER_NAMES
            and not name_low.endswith("_data")
            and not name_low.startswith("steamv")
            and _has_direct_game_exe(probe)
        ):
            return probe
        probe = probe.parent

    # 2. Fallback for Unreal / bin-subfolder layouts where the .exe lives in Binaries/Win64
    probe = cur
    while probe != scan_root_resolved and scan_root_resolved in probe.parents:
        name_low = probe.name.lower()
        if (
            name_low in ENGINE_SUBFOLDER_NAMES
            or name_low.endswith("_data")
            or name_low.startswith("steamv")
        ):
            probe = probe.parent
            continue
        break

    return probe


def _extract_appid_from_file(file_path: Path) -> Optional[str]:
    """Read an AppID from `steam_appid.txt` or an `.ini` configuration file."""
    name_lower = file_path.name.lower()
    try:
        if file_path.stat().st_size > 512 * 1024:
            return None
        content = file_path.read_text(encoding="utf-8", errors="ignore")
    except OSError:
        return None

    if name_lower == "steam_appid.txt":
        match = DIGITS_PATTERN.search(content.strip())
        if match and match.group(1) != "0":
            return match.group(1)
        return None

    if name_lower.endswith(".ini"):
        match = INI_APPID_PATTERN.search(content)
        if match and match.group(1) != "0":
            return match.group(1)
    return None


def discover_local_game_markers(root_dirs: List[str], max_depth: int = 7) -> Dict[str, Tuple[Path, Path]]:
    """
    Recursively scan `root_dirs` up to `max_depth` for local game installations.
    Returns mapping of `app_id -> (game_install_dir, marker_file_path)`.
    """
    discovered: Dict[str, Tuple[Path, Path]] = {}

    for raw_root in root_dirs:
        if not raw_root or not raw_root.strip():
            continue
        root_path = Path(raw_root.strip())
        if not root_path.is_dir():
            continue

        base_depth = len(root_path.parts)
        try:
            for current_root, dirs, files in os.walk(root_path):
                cur_path = Path(current_root)
                depth = len(cur_path.parts) - base_depth
                if depth >= max_depth:
                    dirs[:] = []

                dirs[:] = [
                    d
                    for d in dirs
                    if d.lower() not in SKIP_DIR_NAMES and not d.startswith(".")
                ]

                found_in_current = False
                for fname in files:
                    lower = fname.lower()
                    if lower == "steam_appid.txt" or lower.endswith(".ini"):
                        marker = cur_path / fname
                        app_id = _extract_appid_from_file(marker)
                        if not app_id:
                            continue
                        game_dir = _resolve_game_root(marker, root_path)
                        if _has_game_executable(game_dir, max_sub_depth=3):
                            if app_id not in discovered:
                                discovered[app_id] = (game_dir, marker)
                            found_in_current = True

                # Once a directory itself yields a valid game marker, do not recurse into
                # nested subfolders (e.g. Left 4 Dead 2\bin\steam_appid.txt SDK tool IDs).
                if found_in_current and depth >= 1:
                    dirs[:] = []
        except OSError:
            continue

    # Deduplicate by resolved game_dir (keep the shallowest marker per game directory,
    # and drop any marker nested inside an already-discovered game directory).
    sorted_items = sorted(
        discovered.items(),
        key=lambda kv: (len(kv[1][0].resolve().parts), len(kv[1][1].resolve().parts)),
    )
    deduped: Dict[str, Tuple[Path, Path]] = {}
    accepted_dirs: List[Path] = []
    for app_id, (game_dir, marker) in sorted_items:
        resolved_dir = game_dir.resolve()
        if any(
            resolved_dir == existing or existing in resolved_dir.parents
            for existing in accepted_dirs
        ):
            continue
        deduped[app_id] = (game_dir, marker)
        accepted_dirs.append(resolved_dir)

    return deduped


async def resolve_steam_app_details(
    app_id: str,
    store: StateStore,
    client: Optional[httpx.AsyncClient] = None,
) -> AppMetadataCacheEntry:
    """Resolve an AppID to its Steam Store title and header image, caching locally."""
    app_id = str(app_id).strip()
    cached = store.manifest.app_metadata_cache.get(app_id)
    # Cache valid for 30 days unless title is generic fallback
    if cached and cached.title and not cached.title.startswith("Steam App ") and (
        time.time() - cached.cached_at < 30 * 86400
    ):
        return cached

    owns_client = client is None
    if owns_client:
        client = httpx.AsyncClient(timeout=12.0, follow_redirects=True)

    title = f"Steam App {app_id}"
    header_image = f"https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{app_id}/header.jpg"
    short_desc = ""

    try:
        resp = await client.get(
            "https://store.steampowered.com/api/appdetails",
            params={"appids": app_id, "l": "english"},
        )
        if resp.status_code == 200:
            payload = resp.json()
            app_node = payload.get(str(app_id), {})
            if app_node.get("success") and isinstance(app_node.get("data"), dict):
                data = app_node["data"]
                title = data.get("name") or title
                header_image = data.get("header_image") or header_image
                short_desc = data.get("short_description") or ""
    except Exception as exc:
        store.logs.push("SCAN", f"Could not fetch store metadata for AppID {app_id}: {exc}")
    finally:
        if owns_client and client is not None:
            await client.aclose()

    entry = AppMetadataCacheEntry(
        app_id=app_id,
        title=title,
        header_image=header_image,
        short_description=short_desc,
        cached_at=int(time.time()),
    )
    store.manifest.app_metadata_cache[app_id] = entry
    store.save_manifest()
    return entry


def prune_missing_games(store: StateStore, discovered_ids: Optional[set[str]] = None) -> List[str]:
    """
    Remove auto-detected (`is_manual == False`) games whose installation folder or marker file
    no longer exists on disk (or were no longer found during a full library scan).
    """
    pruned: List[str] = []
    for app_id, game in list(store.manifest.games.items()):
        if game.is_manual:
            continue
        missing_on_disk = not Path(game.install_path).is_dir() or not Path(game.detect_path).is_file()
        missing_from_scan = discovered_ids is not None and app_id not in discovered_ids
        if missing_on_disk or missing_from_scan:
            store.manifest.games.pop(app_id, None)
            pruned.append(app_id)
            store.logs.push(
                "SCAN",
                f'Pruned uninstalled game "{game.title}" (AppID: {app_id}) — folder no longer present.',
            )

    if pruned:
        store.save_manifest()
    return pruned


async def scan_configured_libraries(store: StateStore) -> List[TrackedGame]:
    """Scan all configured `game_root_dirs` (including Unity/Unreal plugin subtrees) and sync `workshop_manifest.json`."""
    roots = store.config.game_root_dirs
    store.logs.push(
        "SCAN",
        f"Scanning {len(roots)} root path(s) for steam_appid.txt & .ini AppID markers...",
    )

    discovered = discover_local_game_markers(roots, max_depth=7)
    prune_missing_games(store, discovered_ids=set(discovered.keys()))

    async with httpx.AsyncClient(timeout=12.0, follow_redirects=True) as client:
        for app_id, (game_dir, marker_path) in discovered.items():
            meta = await resolve_steam_app_details(app_id, store, client=client)
            existing = store.manifest.games.get(app_id)
            title = meta.title
            # Fallback to folder name if Steam Store didn't recognize the AppID
            if title == f"Steam App {app_id}" and game_dir.name:
                title = game_dir.name

            if existing:
                existing.install_path = str(game_dir)
                existing.detect_path = str(marker_path)
                if not existing.is_manual:
                    existing.title = title
                if meta.header_image:
                    existing.header_image = meta.header_image
            else:
                game = TrackedGame(
                    app_id=app_id,
                    title=title,
                    header_image=meta.header_image,
                    install_path=str(game_dir),
                    detect_path=str(marker_path),
                    is_manual=False,
                    subscribed_items=[],
                )
                store.manifest.games[app_id] = game
                store.get_rule_for_game(app_id, game)

    store.save_manifest()
    store.logs.push(
        "SCAN",
        f"Scan complete. Detected {len(discovered)} marker(s); tracking {len(store.manifest.games)} total game(s).",
    )
    store.logs.notify_state_changed()
    return list(store.manifest.games.values())


async def register_manual_game(
    store: StateStore,
    app_id: str,
    install_path: str,
    title: Optional[str] = None,
    mode: Optional[str] = "direct_copy",
    target_path: Optional[str] = None,
) -> TrackedGame:
    """Manually register a local game folder + AppID (e.g. DRM-free install without AppID file)."""
    clean_app_id = re.sub(r"\D", "", str(app_id))
    if not clean_app_id:
        raise ValueError("AppID must be numeric (e.g. 108600).")

    install_dir = Path(install_path.strip())
    meta = await resolve_steam_app_details(clean_app_id, store)

    resolved_title = (title or "").strip() or meta.title
    if resolved_title == f"Steam App {clean_app_id}" and install_dir.name:
        resolved_title = install_dir.name

    existing = store.manifest.games.get(clean_app_id)
    subscribed = existing.subscribed_items if existing else []

    detect_marker = install_dir / "steam_appid.txt"
    detect_str = str(detect_marker) if detect_marker.exists() else f"{install_dir} (Manual)"

    game = TrackedGame(
        app_id=clean_app_id,
        title=resolved_title,
        header_image=meta.header_image,
        install_path=str(install_dir),
        detect_path=detect_str,
        is_manual=True,
        subscribed_items=subscribed,
    )
    store.manifest.games[clean_app_id] = game

    canonical_mode = normalize_deployment_mode(mode)
    if target_path and target_path.strip():
        resolved_target = target_path.strip()
    elif canonical_mode == "gma_extract" and clean_app_id == "4000":
        resolved_target = str(install_dir / "garrysmod" / "addons")
    elif canonical_mode == "symlink" and (install_dir / "steam_settings").is_dir():
        resolved_target = str(install_dir / "steam_settings" / "mods")
    else:
        resolved_target = str(install_dir / "Mods")

    store.config.deployment_rules[clean_app_id] = DeploymentRule(
        mode=canonical_mode,
        target_path=resolved_target,
        auto_update_on_launch=True,
    )

    store.save_config()
    store.save_manifest()
    store.logs.push("DAEMON", f'Registered game "{resolved_title}" (AppID: {clean_app_id}) -> {install_dir}')
    store.logs.notify_state_changed()
    return game
