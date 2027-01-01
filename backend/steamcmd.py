"""SteamCMD auto-bootstrapper, asynchronous Workshop downloader, and batch update checker."""

from __future__ import annotations

import asyncio
import io
import os
import shutil
import subprocess
import time
import zipfile
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

import httpx

from backend.models import SubscribedItem, TrackedGame
from backend.scanner import resolve_steam_app_details
from backend.storage import StateStore
from backend.workshop_api import (
    extract_workshop_id,
    fetch_published_file_details,
    resolve_workshop_item,
)

STEAMCMD_ZIP_URL = "https://steamcdn-a.akamaihd.net/client/installer/steamcmd.zip"


def diagnose_steamcmd_error(out_lines: List[str], exit_code: int) -> str:
    """Translate raw SteamCMD output into a plain-English explanation for the user."""
    joined = "\n".join(out_lines).lower()
    if (
        "no subscription" in joined
        or "access denied" in joined
        or "failed (access denied)" in joined
        or "failed (no subscription)" in joined
        or "account does not own" in joined
    ):
        return "Steam restricts anonymous Workshop downloads for this game."
    if "rate limit" in joined or "too many requests" in joined:
        return "Steam rate-limited anonymous downloads — wait a minute and retry."
    if "timeout" in joined or "no connection" in joined or "failed (timeout)" in joined:
        return "SteamCMD timed out connecting to Valve servers — check connection and retry."
    if "failed (failure)" in joined or "failed (generic)" in joined:
        return "Steam rejected this download (this game likely blocks anonymous Workshop downloads)."
    return f"SteamCMD download failed (exit code {exit_code}). Open Activity Console for details."


class SteamCMDManager:
    """Manages SteamCMD bootstrap, runscript execution, Workshop downloads, and update checks."""

    def __init__(self, store: StateStore) -> None:
        self.store = store
        self._bootstrap_lock = asyncio.Lock()
        self._download_lock = asyncio.Lock()
        self.bootstrapping: bool = False

    def get_binary_path(self) -> Path:
        return self.store.resolve_path(self.store.config.steamcmd_path)

    def is_ready(self) -> bool:
        return self.get_binary_path().is_file()

    def get_workshop_cache_item_path(self, app_id: str, workshop_id: str) -> Path:
        cache_root = self.store.resolve_path(self.store.config.cache_dir)
        return cache_root / "steamapps" / "workshop" / "content" / str(app_id) / str(workshop_id)

    async def ensure_steamcmd(self) -> Path:
        """Download and extract official Valve steamcmd.zip into ./bin/steamcmd/ if missing."""
        bin_path = self.get_binary_path()
        if bin_path.is_file():
            return bin_path

        async with self._bootstrap_lock:
            bin_path = self.get_binary_path()
            if bin_path.is_file():
                return bin_path

            self.bootstrapping = True
            target_dir = bin_path.parent
            target_dir.mkdir(parents=True, exist_ok=True)
            self.store.logs.push(
                "STEAMCMD",
                f"SteamCMD missing at {bin_path}. Downloading official steamcmd.zip...",
            )
            self.store.logs.notify_state_changed()

            try:
                async with httpx.AsyncClient(timeout=45.0, follow_redirects=True) as client:
                    resp = await client.get(STEAMCMD_ZIP_URL)
                    resp.raise_for_status()
                    zip_bytes = resp.content

                def _extract() -> None:
                    with zipfile.ZipFile(io.BytesIO(zip_bytes)) as zf:
                        zf.extractall(target_dir)

                await asyncio.to_thread(_extract)

                if not bin_path.is_file():
                    # Check if extracted as steamcmd.exe when custom filename was given
                    default_exe = target_dir / "steamcmd.exe"
                    if default_exe.is_file():
                        bin_path = default_exe

                self.store.logs.push("READY", f"SteamCMD bootstrapped at {bin_path}")
                return bin_path
            except Exception as exc:
                self.store.logs.push("STEAMCMD", f"Failed to bootstrap SteamCMD: {exc}")
                raise
            finally:
                self.bootstrapping = False
                self.store.logs.notify_state_changed()

    async def _run_steamcmd_once(self, items: List[Tuple[str, str]]) -> Tuple[int, List[str]]:
        """Execute a single SteamCMD runscript pass for `(app_id, workshop_id)` pairs."""
        steamcmd_exe = await self.ensure_steamcmd()
        cache_dir = self.store.resolve_path(self.store.config.cache_dir)
        cache_dir.mkdir(parents=True, exist_ok=True)

        script_dir = self.store.config_path.parent
        script_dir.mkdir(parents=True, exist_ok=True)
        script_path = script_dir / f"runscript_{int(time.time() * 1000)}_{os.getpid()}.txt"

        # Note: force_install_dir must precede `login anonymous` in modern SteamCMD.
        # Omit `validate` on `workshop_download_item` (only 2 args are standard).
        lines = [
            "@ShutdownOnFailedCommand 0",
            "@NoPromptForPassword 1",
            f'force_install_dir "{cache_dir}"',
            "login anonymous",
        ]
        for app_id, wid in items:
            lines.append(f"workshop_download_item {app_id} {wid}")
        lines.append("quit")
        script_path.write_text("\n".join(lines) + "\n", encoding="utf-8")

        captured_lines: List[str] = []

        def _exec_blocking() -> int:
            creation_flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
            proc = subprocess.Popen(
                [str(steamcmd_exe), "+runscript", str(script_path)],
                cwd=str(steamcmd_exe.parent),
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                encoding="utf-8",
                errors="replace",
                bufsize=1,
                creationflags=creation_flags,
            )
            assert proc.stdout is not None
            for raw_line in proc.stdout:
                clean = raw_line.strip()
                if not clean:
                    continue
                captured_lines.append(clean)
                if len(clean) > 2:
                    self.store.logs.push("STEAMCMD", clean)
            return proc.wait()

        try:
            async with self._download_lock:
                exit_code = await asyncio.to_thread(_exec_blocking)
            return exit_code, captured_lines
        finally:
            try:
                script_path.unlink(missing_ok=True)
            except OSError:
                pass

    async def _run_steamcmd_batch(self, items: List[Tuple[str, str]]) -> Tuple[int, List[str]]:
        """
        Execute SteamCMD for `(app_id, workshop_id)` pairs with automatic retry when
        SteamCMD performs a first-run self-update (exit code 7) or cold AppInfo depot fetch.
        """
        cmd_summary = ", ".join(f"{aid}:{wid}" for aid, wid in items[:4])
        if len(items) > 4:
            cmd_summary += f" (+{len(items) - 4} more)"
        self.store.logs.push("STEAMCMD", f"Executing runscript for [{cmd_summary}]...")

        exit_code, out_lines = await self._run_steamcmd_once(items)

        # Check which items still lack populated cache folders (e.g. exit 7 self-update or cold AppInfo depot)
        missing = [
            (aid, wid)
            for aid, wid in items
            if not (
                self.get_workshop_cache_item_path(aid, wid).exists()
                and any(self.get_workshop_cache_item_path(aid, wid).iterdir())
            )
        ]

        if missing:
            self.store.logs.push(
                "STEAMCMD",
                f"SteamCMD initialized AppInfo/client state (code {exit_code}); retrying {len(missing)} item(s)...",
            )
            exit_code2, out_lines2 = await self._run_steamcmd_once(missing)
            return exit_code2, out_lines + out_lines2

        return exit_code, out_lines

    async def ensure_game_tracked(self, app_id: str) -> TrackedGame:
        """Ensure an AppID exists in workshop_manifest.json even if subscribed via URL/WebView first."""
        app_id = str(app_id).strip()
        existing = self.store.manifest.games.get(app_id)
        if existing:
            return existing

        meta = await resolve_steam_app_details(app_id, self.store)
        default_install = self.store.resolve_path(self.store.config.cache_dir) / "games" / app_id
        game = TrackedGame(
            app_id=app_id,
            title=meta.title,
            header_image=meta.header_image,
            install_path=str(default_install),
            detect_path=f"{default_install} (Auto-Tracked)",
            is_manual=True,
            subscribed_items=[],
        )
        self.store.manifest.games[app_id] = game
        self.store.get_rule_for_game(app_id, game)
        self.store.save_manifest()
        return game

    async def subscribe_and_download(
        self,
        workshop_id_or_url: str,
        app_id: Optional[str] = None,
        deployer: Any = None,
    ) -> SubscribedItem:
        """
        Resolve Workshop item metadata, download via SteamCMD into ./cache,
        deploy via per-AppID deployment engine, and persist in workshop_manifest.json.
        """
        wid = extract_workshop_id(workshop_id_or_url)
        details = await resolve_workshop_item(wid, store=self.store)

        resolved_app_id = str(app_id or details.get("consumer_app_id") or "").strip()
        if not resolved_app_id or resolved_app_id == "0":
            raise ValueError(
                f"Could not determine target AppID for Workshop item {wid}. Please select a game first."
            )

        game = await self.ensure_game_tracked(resolved_app_id)
        remote_ts = int(details.get("time_updated") or int(time.time()))
        cache_item_dir = self.get_workshop_cache_item_path(resolved_app_id, wid)

        # Upsert downloading placeholder in manifest so UI reflects live status immediately
        sub_item = next((m for m in game.subscribed_items if m.publishedfileid == wid), None)
        if sub_item is None:
            sub_item = SubscribedItem(
                publishedfileid=wid,
                title=details["title"],
                author=details["author"],
                file_size=details["file_size"],
                file_size_formatted=details["file_size_formatted"],
                preview_url=details["preview_url"],
                time_updated=0,
                remote_time_updated=remote_ts,
                status="downloading",
                local_cache_path=str(cache_item_dir),
                deployed_target_path="",
            )
            game.subscribed_items.insert(0, sub_item)
        else:
            sub_item.title = details["title"]
            sub_item.author = details["author"]
            sub_item.file_size = details["file_size"]
            sub_item.file_size_formatted = details["file_size_formatted"]
            sub_item.preview_url = details["preview_url"]
            sub_item.remote_time_updated = remote_ts
            sub_item.status = "downloading"

        self.store.save_manifest()
        self.store.logs.notify_state_changed()

        exit_code, out_lines = await self._run_steamcmd_batch([(resolved_app_id, wid)])

        joined_out = "\n".join(out_lines)
        download_ok = cache_item_dir.exists() and (
            "Success. Downloaded item" in joined_out or any(cache_item_dir.iterdir())
        )

        if not download_ok:
            sub_item.status = "error"
            sub_item.error_message = diagnose_steamcmd_error(out_lines, exit_code)
            self.store.save_manifest()
            self.store.logs.push(
                "STEAMCMD",
                f'Warning: SteamCMD exited ({exit_code}) without populating cache for "{sub_item.title}" ({wid}). '
                f"{sub_item.error_message}",
            )
            self.store.logs.notify_state_changed()
            return sub_item

        sub_item.local_cache_path = str(cache_item_dir)
        sub_item.time_updated = remote_ts
        sub_item.remote_time_updated = remote_ts
        sub_item.status = "uptodate"
        sub_item.error_message = ""

        if deployer is not None and sub_item.enabled:
            deployed_path = await asyncio.to_thread(
                deployer.deploy_item, resolved_app_id, sub_item
            )
            sub_item.deployed_target_path = str(deployed_path)

        self.store.save_manifest()
        self.store.logs.push(
            "STEAMCMD",
            f'Completed "{sub_item.title}" ({wid}) -> {sub_item.deployed_target_path or sub_item.local_cache_path}',
        )
        self.store.logs.notify_state_changed()
        return sub_item

    async def subscribe_collection(
        self,
        collection_details: Dict[str, Any],
        app_id: Optional[str] = None,
        deployer: Any = None,
    ) -> List[SubscribedItem]:
        """Batch-subscribe and download all child items in a Steam Workshop collection."""
        children_ids: List[str] = list(collection_details.get("children_ids") or [])
        if not children_ids:
            return []

        child_details = await fetch_published_file_details(
            children_ids, store=self.store, resolve_authors_xml=False
        )
        if not child_details:
            return []

        fallback_app = str(app_id or collection_details.get("consumer_app_id") or "").strip()
        queued_pairs: List[Tuple[TrackedGame, SubscribedItem]] = []

        for details in child_details:
            wid = details["publishedfileid"]
            resolved_app_id = str(details.get("consumer_app_id") or fallback_app or "").strip()
            if not resolved_app_id or resolved_app_id == "0":
                continue

            game = await self.ensure_game_tracked(resolved_app_id)
            remote_ts = int(details.get("time_updated") or int(time.time()))
            cache_item_dir = self.get_workshop_cache_item_path(resolved_app_id, wid)

            sub_item = next((m for m in game.subscribed_items if m.publishedfileid == wid), None)
            if sub_item is None:
                sub_item = SubscribedItem(
                    publishedfileid=wid,
                    title=details["title"],
                    author=details["author"],
                    file_size=details["file_size"],
                    file_size_formatted=details["file_size_formatted"],
                    preview_url=details["preview_url"],
                    time_updated=0,
                    remote_time_updated=remote_ts,
                    status="downloading",
                    enabled=True,
                    error_message="",
                    local_cache_path=str(cache_item_dir),
                    deployed_target_path="",
                )
                game.subscribed_items.insert(0, sub_item)
            else:
                sub_item.title = details["title"]
                sub_item.remote_time_updated = remote_ts
                sub_item.status = "downloading"
                sub_item.error_message = ""
            queued_pairs.append((game, sub_item))

        if not queued_pairs:
            return []

        self.store.save_manifest()
        self.store.logs.notify_state_changed()

        batch_pairs = [(g.app_id, item.publishedfileid) for g, item in queued_pairs]
        exit_code, out_lines = await self._run_steamcmd_batch(batch_pairs)
        err_msg = diagnose_steamcmd_error(out_lines, exit_code)

        for g, item in queued_pairs:
            cache_dir = self.get_workshop_cache_item_path(g.app_id, item.publishedfileid)
            if cache_dir.exists() and any(cache_dir.iterdir()):
                item.local_cache_path = str(cache_dir)
                item.time_updated = item.remote_time_updated or int(time.time())
                item.status = "uptodate"
                item.error_message = ""
                if deployer is not None and item.enabled:
                    deployed = await asyncio.to_thread(deployer.deploy_item, g.app_id, item)
                    item.deployed_target_path = str(deployed)
            else:
                item.status = "error"
                item.error_message = err_msg

        self.store.save_manifest()
        self.store.logs.push(
            "STEAMCMD",
            f'Collection "{collection_details.get("title", "")}" finished ({len(queued_pairs)} item(s)).',
        )
        self.store.logs.notify_state_changed()
        return [item for _, item in queued_pairs]

    async def toggle_item_enabled(
        self,
        workshop_id: str,
        enabled: bool,
        app_id: Optional[str] = None,
        deployer: Any = None,
    ) -> Optional[SubscribedItem]:
        """Enable or disable a subscribed mod without deleting its local cache."""
        wid = extract_workshop_id(workshop_id)
        games_to_search = (
            [self.store.manifest.games[app_id]]
            if app_id and app_id in self.store.manifest.games
            else list(self.store.manifest.games.values())
        )

        for game in games_to_search:
            item = next((m for m in game.subscribed_items if m.publishedfileid == wid), None)
            if item is None:
                continue

            item.enabled = bool(enabled)
            if not enabled:
                if deployer is not None:
                    await asyncio.to_thread(deployer.undeploy_item, item)
                self.store.logs.push("DAEMON", f'Disabled "{item.title}" ({wid}) — cache preserved.')
            else:
                cache_dir = Path(item.local_cache_path) if item.local_cache_path else self.get_workshop_cache_item_path(game.app_id, wid)
                if deployer is not None and cache_dir.exists() and any(cache_dir.iterdir()):
                    item.local_cache_path = str(cache_dir)
                    deployed = await asyncio.to_thread(deployer.deploy_item, game.app_id, item)
                    item.deployed_target_path = str(deployed)
                self.store.logs.push("DAEMON", f'Enabled "{item.title}" ({wid}).')

            self.store.save_manifest()
            self.store.logs.notify_state_changed()
            return item

        return None

    async def check_updates(self, app_id: Optional[str] = None) -> Dict[str, Any]:
        """
        Batch-query GetPublishedFileDetails/v1/ in a single POST request for all tracked
        Workshop IDs (or for a single `app_id`), flagging items where remote time_updated > local time_updated.
        """
        target_games: List[TrackedGame] = []
        if app_id:
            g = self.store.manifest.games.get(str(app_id))
            if g:
                target_games.append(g)
        else:
            target_games = list(self.store.manifest.games.values())

        item_lookup: Dict[str, List[Tuple[TrackedGame, SubscribedItem]]] = {}
        for g in target_games:
            for item in g.subscribed_items:
                item_lookup.setdefault(item.publishedfileid, []).append((g, item))

        all_ids = list(item_lookup.keys())
        if not all_ids:
            return {"checked": 0, "outdated": 0, "outdated_ids": []}

        remote_details = await fetch_published_file_details(all_ids, store=self.store)
        remote_by_id = {d["publishedfileid"]: d for d in remote_details}

        outdated_ids: List[str] = []
        for wid, pairs in item_lookup.items():
            remote = remote_by_id.get(wid)
            if not remote:
                continue
            remote_ts = int(remote.get("time_updated") or 0)
            for game, item in pairs:
                item.title = remote["title"] or item.title
                item.file_size = remote["file_size"] or item.file_size
                item.file_size_formatted = remote["file_size_formatted"] or item.file_size_formatted
                item.preview_url = remote["preview_url"] or item.preview_url
                item.remote_time_updated = remote_ts

                if item.status != "downloading":
                    if remote_ts > item.time_updated:
                        item.status = "outdated"
                        if wid not in outdated_ids:
                            outdated_ids.append(wid)
                        self.store.logs.push(
                            "DIFF",
                            f'AppID {game.app_id}: "{item.title}" ({wid}) remote timestamp newer ({remote_ts} > {item.time_updated}).',
                        )
                    else:
                        item.status = "uptodate"

        self.store.save_manifest()
        if not outdated_ids:
            self.store.logs.push("API", f"Checked {len(all_ids)} Workshop item(s): all up to date.")
        self.store.logs.notify_state_changed()

        return {
            "checked": len(all_ids),
            "outdated": len(outdated_ids),
            "outdated_ids": outdated_ids,
        }

    async def update_all_outdated(
        self,
        app_id: Optional[str] = None,
        deployer: Any = None,
    ) -> Dict[str, Any]:
        """
        Check remote timestamps via batch GetPublishedFileDetails/v1/, then download
        and redeploy ONLY outdated items in a batch SteamCMD session.
        """
        await self.check_updates(app_id=app_id)

        target_games: List[TrackedGame] = []
        if app_id:
            g = self.store.manifest.games.get(str(app_id))
            if g:
                target_games.append(g)
        else:
            target_games = list(self.store.manifest.games.values())

        to_update: List[Tuple[TrackedGame, SubscribedItem]] = []
        for g in target_games:
            for item in g.subscribed_items:
                cache_missing = not item.local_cache_path or not Path(item.local_cache_path).exists()
                if item.status in ("outdated", "error") or item.remote_time_updated > item.time_updated or cache_missing:
                    item.status = "downloading"
                    to_update.append((g, item))

        if not to_update:
            self.store.logs.push("STEAMCMD", "No outdated Workshop items require downloading.")
            return {"updated": 0, "items": []}

        self.store.save_manifest()
        self.store.logs.notify_state_changed()

        batch_pairs = [(g.app_id, item.publishedfileid) for g, item in to_update]
        exit_code, out_lines = await self._run_steamcmd_batch(batch_pairs)
        err_msg = diagnose_steamcmd_error(out_lines, exit_code)

        updated_ids: List[str] = []
        for g, item in to_update:
            cache_dir = self.get_workshop_cache_item_path(g.app_id, item.publishedfileid)
            if cache_dir.exists() and any(cache_dir.iterdir()):
                item.local_cache_path = str(cache_dir)
                item.time_updated = item.remote_time_updated or int(time.time())
                item.status = "uptodate"
                item.error_message = ""
                if deployer is not None and item.enabled:
                    deployed = await asyncio.to_thread(deployer.deploy_item, g.app_id, item)
                    item.deployed_target_path = str(deployed)
                updated_ids.append(item.publishedfileid)
            else:
                item.status = "error"
                item.error_message = err_msg

        self.store.save_manifest()
        self.store.logs.push(
            "STEAMCMD",
            f"Batch update finished: {len(updated_ids)}/{len(to_update)} item(s) updated & redeployed.",
        )
        self.store.logs.notify_state_changed()
        return {"updated": len(updated_ids), "items": updated_ids}

    def unsubscribe_item(
        self,
        workshop_id: str,
        app_id: Optional[str] = None,
        deployer: Any = None,
        delete_cache: bool = True,
    ) -> bool:
        """Remove a Workshop item from manifest, undeploy target files/junction, and optionally clean cache."""
        wid = extract_workshop_id(workshop_id)
        removed_any = False

        games_to_search = (
            [self.store.manifest.games[app_id]]
            if app_id and app_id in self.store.manifest.games
            else list(self.store.manifest.games.values())
        )

        for game in games_to_search:
            kept: List[SubscribedItem] = []
            for item in game.subscribed_items:
                if item.publishedfileid == wid:
                    removed_any = True
                    if deployer is not None:
                        deployer.undeploy_item(item)
                    if delete_cache and item.local_cache_path:
                        cache_p = Path(item.local_cache_path)
                        if cache_p.exists():
                            shutil.rmtree(cache_p, ignore_errors=True)
                    self.store.logs.push(
                        "DAEMON",
                        f'Unsubscribed "{item.title}" ({wid}) from {game.title}',
                    )
                else:
                    kept.append(item)
            game.subscribed_items = kept

        if removed_any:
            self.store.save_manifest()
            self.store.logs.notify_state_changed()
        return removed_any
