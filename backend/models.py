"""Pydantic data models for LocalWorkshop configuration, manifest, and API payloads."""

from __future__ import annotations

from typing import Dict, List, Literal, Optional
from pydantic import BaseModel, Field

DeploymentMode = Literal["direct_copy", "symlink", "gma_extract"]
ModStatus = Literal["uptodate", "outdated", "downloading", "error"]


def normalize_deployment_mode(raw: Optional[str]) -> DeploymentMode:
    """Normalize UI or legacy mode strings into canonical DeploymentMode values."""
    if not raw:
        return "direct_copy"
    cleaned = raw.strip().lower().replace("-", "_").replace(" ", "_")
    mapping: dict[str, DeploymentMode] = {
        "direct_copy": "direct_copy",
        "direct_drop": "direct_copy",
        "copy": "direct_copy",
        "symlink": "symlink",
        "junction": "symlink",
        "link": "symlink",
        "gma_extract": "gma_extract",
        "gma": "gma_extract",
        "archive_extraction": "gma_extract",
    }
    return mapping.get(cleaned, "direct_copy")


def mode_display_label(mode: str) -> str:
    """Human-readable badge label for deployment modes."""
    canonical = normalize_deployment_mode(mode)
    return {
        "direct_copy": "Direct Copy",
        "symlink": "Symlink",
        "gma_extract": "GMA Extract",
    }[canonical]


def format_bytes(size_bytes: int | float | None) -> str:
    """Format byte size into human-readable string (e.g., 12.4 MB)."""
    if not size_bytes or size_bytes <= 0:
        return "Unknown"
    units = ["B", "KB", "MB", "GB", "TB"]
    value = float(size_bytes)
    for unit in units:
        if value < 1024.0 or unit == units[-1]:
            if unit == "B":
                return f"{int(value)} B"
            return f"{value:.1f} {unit}"
        value /= 1024.0
    return f"{value:.1f} TB"


class DeploymentRule(BaseModel):
    mode: DeploymentMode = "direct_copy"
    target_path: str = ""
    auto_update_on_launch: bool = True


class AppConfig(BaseModel):
    game_root_dirs: List[str] = Field(default_factory=list)
    steam_web_api_key: str = ""
    steamcmd_path: str = "./bin/steamcmd/steamcmd.exe"
    gmad_path: str = ""
    cache_dir: str = "./cache"
    deployment_rules: Dict[str, DeploymentRule] = Field(default_factory=dict)


class SubscribedItem(BaseModel):
    publishedfileid: str
    title: str
    author: str = "Steam Creator"
    file_size: int = 0
    file_size_formatted: str = "Unknown"
    preview_url: str = ""
    time_updated: int = 0
    remote_time_updated: int = 0
    status: ModStatus = "uptodate"
    enabled: bool = True
    error_message: str = ""
    local_cache_path: str = ""
    deployed_target_path: str = ""


class TrackedGame(BaseModel):
    app_id: str
    title: str
    header_image: str = ""
    install_path: str
    detect_path: str
    is_manual: bool = False
    subscribed_items: List[SubscribedItem] = Field(default_factory=list)


class AppMetadataCacheEntry(BaseModel):
    app_id: str
    title: str
    header_image: str = ""
    short_description: str = ""
    cached_at: int = 0


class WorkshopManifest(BaseModel):
    daemon_version: str = "1.0.0"
    cache_root: str = "./cache"
    games: Dict[str, TrackedGame] = Field(default_factory=dict)
    app_metadata_cache: Dict[str, AppMetadataCacheEntry] = Field(default_factory=dict)


# --- API Request / Response Schemas ---


class ManualGameRequest(BaseModel):
    app_id: str
    install_path: str
    title: Optional[str] = None
    mode: Optional[str] = "direct_copy"
    target_path: Optional[str] = None


class ResolveWorkshopRequest(BaseModel):
    url_or_id: str


class SubscribeRequest(BaseModel):
    workshop_id: str
    app_id: Optional[str] = None
    background: bool = True


class ToggleModRequest(BaseModel):
    enabled: bool
    app_id: Optional[str] = None


class CheckUpdatesRequest(BaseModel):
    app_id: Optional[str] = None


class UpdateAllRequest(BaseModel):
    app_id: Optional[str] = None
    background: bool = True


class RuleUpdateRequest(BaseModel):
    mode: str
    target_path: str
    auto_update_on_launch: bool = True


class ConfigUpdateRequest(BaseModel):
    game_root_dirs: Optional[List[str]] = None
    steam_web_api_key: Optional[str] = None
    steamcmd_path: Optional[str] = None
    gmad_path: Optional[str] = None
    cache_dir: Optional[str] = None


class OpenFolderRequest(BaseModel):
    app_id: str
    workshop_id: Optional[str] = None


class WebViewOpenRequest(BaseModel):
    app_id: str
    url: Optional[str] = None
