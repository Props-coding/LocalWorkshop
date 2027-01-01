"""Persistence manager for data/config.json, data/workshop_manifest.json, and live console logs."""

from __future__ import annotations

import asyncio
import json
import os
import threading
import time
from collections import deque
from datetime import datetime
from pathlib import Path
from typing import Any, Deque, Dict, List, Optional

from backend.models import (
    AppConfig,
    DeploymentRule,
    TrackedGame,
    WorkshopManifest,
    mode_display_label,
    normalize_deployment_mode,
)

PROJECT_ROOT = Path(__file__).resolve().parent.parent
DATA_DIR = PROJECT_ROOT / "data"
CONFIG_PATH = DATA_DIR / "config.json"
MANIFEST_PATH = DATA_DIR / "workshop_manifest.json"


def _default_game_roots() -> List[str]:
    """Build sensible default Windows game root directories."""
    candidates = [
        r"C:\Games",
        r"D:\Games",
        r"E:\Games",
        r"C:\Program Files (x86)\Steam\steamapps\common",
        r"D:\SteamLibrary\steamapps\common",
    ]
    existing = [p for p in candidates if os.path.isdir(p)]
    return existing if existing else [r"C:\Games", r"D:\Games"]


class LogBus:
    """Thread-safe ring buffer and async SSE broadcaster for console logs & UI refresh events."""

    def __init__(self, max_entries: int = 500) -> None:
        self._lock = threading.Lock()
        self._logs: Deque[Dict[str, str]] = deque(maxlen=max_entries)
        self._subscribers: List[tuple[asyncio.AbstractEventLoop, asyncio.Queue[Dict[str, Any]]]] = []

    def push(self, tag: str, text: str) -> Dict[str, str]:
        now_str = datetime.now().strftime("%H:%M:%S")
        entry = {"time": now_str, "tag": tag.upper(), "text": str(text)}
        with self._lock:
            self._logs.append(entry)
            subs = list(self._subscribers)
        self._broadcast({"type": "log", "entry": entry}, subs)
        return entry

    def notify_state_changed(self) -> None:
        with self._lock:
            subs = list(self._subscribers)
        self._broadcast({"type": "state_changed", "ts": time.time()}, subs)

    def _broadcast(
        self,
        payload: Dict[str, Any],
        subs: List[tuple[asyncio.AbstractEventLoop, asyncio.Queue[Dict[str, Any]]]],
    ) -> None:
        for loop, queue in subs:
            try:
                loop.call_soon_threadsafe(self._safe_put, queue, payload)
            except RuntimeError:
                pass

    @staticmethod
    def _safe_put(queue: asyncio.Queue[Dict[str, Any]], payload: Dict[str, Any]) -> None:
        if queue.full():
            try:
                queue.get_nowait()
            except asyncio.QueueEmpty:
                pass
        queue.put_nowait(payload)

    def list_logs(self) -> List[Dict[str, str]]:
        with self._lock:
            return list(self._logs)

    def clear(self) -> None:
        with self._lock:
            self._logs.clear()

    def subscribe(self) -> tuple[asyncio.AbstractEventLoop, asyncio.Queue[Dict[str, Any]]]:
        loop = asyncio.get_running_loop()
        queue: asyncio.Queue[Dict[str, Any]] = asyncio.Queue(maxsize=250)
        with self._lock:
            self._subscribers.append((loop, queue))
        return loop, queue

    def unsubscribe(self, sub: tuple[asyncio.AbstractEventLoop, asyncio.Queue[Dict[str, Any]]]) -> None:
        with self._lock:
            if sub in self._subscribers:
                self._subscribers.remove(sub)


class StateStore:
    """Thread-safe persistence store for config.json and workshop_manifest.json."""

    def __init__(
        self,
        config_path: Path = CONFIG_PATH,
        manifest_path: Path = MANIFEST_PATH,
    ) -> None:
        self.config_path = config_path
        self.manifest_path = manifest_path
        self._lock = threading.RLock()
        self.logs = LogBus()
        self.config: AppConfig = AppConfig()
        self.manifest: WorkshopManifest = WorkshopManifest()
        self._ensure_initialized()

    def _ensure_initialized(self) -> None:
        self.config_path.parent.mkdir(parents=True, exist_ok=True)
        self.manifest_path.parent.mkdir(parents=True, exist_ok=True)

        if self.config_path.exists():
            try:
                raw = json.loads(self.config_path.read_text(encoding="utf-8"))
                self.config = AppConfig.model_validate(raw)
            except Exception as exc:
                self.logs.push("DAEMON", f"Warning reading config.json, using defaults: {exc}")
                self.config = AppConfig(game_root_dirs=_default_game_roots())
                self.save_config()
        else:
            self.config = AppConfig(game_root_dirs=_default_game_roots())
            self.save_config()

        if self.manifest_path.exists():
            try:
                raw_m = json.loads(self.manifest_path.read_text(encoding="utf-8"))
                self.manifest = WorkshopManifest.model_validate(raw_m)
            except Exception as exc:
                self.logs.push("DAEMON", f"Warning reading workshop_manifest.json, resetting: {exc}")
                self.manifest = WorkshopManifest(cache_root=self.config.cache_dir)
                self.save_manifest()
        else:
            self.manifest = WorkshopManifest(cache_root=self.config.cache_dir)
            self.save_manifest()

        # Ensure cache directory exists
        self.resolve_path(self.config.cache_dir).mkdir(parents=True, exist_ok=True)

    @staticmethod
    def resolve_path(path_str: str) -> Path:
        p = Path(path_str)
        if not p.is_absolute():
            p = (PROJECT_ROOT / p).resolve()
        return p

    def _atomic_write(self, target: Path, data: Dict[str, Any]) -> None:
        target.parent.mkdir(parents=True, exist_ok=True)
        tmp = target.with_suffix(target.suffix + ".tmp")
        tmp.write_text(json.dumps(data, indent=2, ensure_ascii=False), encoding="utf-8")
        os.replace(tmp, target)

    def save_config(self) -> None:
        with self._lock:
            self._atomic_write(self.config_path, self.config.model_dump())

    def save_manifest(self) -> None:
        with self._lock:
            self.manifest.cache_root = self.config.cache_dir
            self._atomic_write(self.manifest_path, self.manifest.model_dump())

    def get_rule_for_game(self, app_id: str, game: Optional[TrackedGame] = None) -> DeploymentRule:
        with self._lock:
            if app_id in self.config.deployment_rules:
                return self.config.deployment_rules[app_id]

            # Build default deployment rule based on game type / install folder
            if game is None:
                game = self.manifest.games.get(app_id)
            install_dir = Path(game.install_path) if game else PROJECT_ROOT / "cache" / app_id

            if app_id == "4000":
                mode = "gma_extract"
                target = str(install_dir / "garrysmod" / "addons")
            elif app_id == "1062090":
                # Timberborn loads local mods from %USERPROFILE%\Documents\Timberborn\Mods
                mode = "direct_copy"
                target = str(Path.home() / "Documents" / "Timberborn" / "Mods")
            elif (install_dir / "steam_settings").is_dir():
                mode = "symlink"
                target = str(install_dir / "steam_settings" / "mods")
            else:
                mode = "direct_copy"
                target = str(install_dir / "Mods")

            rule = DeploymentRule(
                mode=normalize_deployment_mode(mode),
                target_path=target,
                auto_update_on_launch=True,
            )
            self.config.deployment_rules[app_id] = rule
            self.save_config()
            return rule

    def build_frontend_games_payload(self) -> List[Dict[str, Any]]:
        """Serialize tracked games + deployment rules in a clean frontend-ready format."""
        with self._lock:
            result: List[Dict[str, Any]] = []
            for app_id, game in self.manifest.games.items():
                rule = self.get_rule_for_game(app_id, game)
                result.append(
                    {
                        "appId": str(game.app_id),
                        "title": game.title,
                        "headerImage": game.header_image,
                        "installPath": game.install_path,
                        "detectPath": game.detect_path,
                        "isManual": game.is_manual,
                        "mode": rule.mode,
                        "modeLabel": mode_display_label(rule.mode),
                        "targetPath": rule.target_path,
                        "autoUpdateOnLaunch": rule.auto_update_on_launch,
                        "mods": [
                            {
                                "workshopId": str(m.publishedfileid),
                                "title": m.title,
                                "author": m.author,
                                "fileSize": m.file_size,
                                "size": m.file_size_formatted,
                                "previewUrl": m.preview_url,
                                "localTs": m.time_updated,
                                "steamTs": m.remote_time_updated or m.time_updated,
                                "status": m.status,
                                "enabled": m.enabled,
                                "errorMessage": m.error_message,
                                "localCachePath": m.local_cache_path,
                                "deployedTargetPath": m.deployed_target_path,
                            }
                            for m in game.subscribed_items
                        ],
                    }
                )
            return result


store = StateStore()
