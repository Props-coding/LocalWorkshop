"""Per-game mod deployment engine supporting direct_copy, symlink/junction, and gma_extract."""

from __future__ import annotations

import io
import lzma
import os
import re
import shutil
import struct
import subprocess
import zipfile
from pathlib import Path
from typing import BinaryIO, List, Optional, Tuple

from backend.models import SubscribedItem, normalize_deployment_mode
from backend.storage import StateStore

SAFE_NAME_RE = re.compile(r"[^A-Za-z0-9._ -]+")


def sanitize_folder_name(title: str, workshop_id: str) -> str:
    """Create a filesystem-safe folder name combining sanitized mod title and Workshop ID."""
    cleaned = SAFE_NAME_RE.sub("", (title or "").strip()).strip(" ._-")
    cleaned = re.sub(r"\s+", "_", cleaned)[:48]
    if not cleaned or cleaned.lower().startswith("workshop_item"):
        return str(workshop_id)
    return f"{cleaned}_{workshop_id}"


def remove_deployed_target(target: Path) -> None:
    """Safely remove an existing deployed folder, symlink, junction, or file without deleting symlink targets."""
    if not target.exists() and not target.is_symlink() and not _is_junction(target):
        return

    if target.is_symlink() or _is_junction(target):
        try:
            # On Windows, directory junctions & directory symlinks are removed with os.rmdir
            os.rmdir(target)
        except OSError:
            target.unlink(missing_ok=True)
        return

    if target.is_dir():
        shutil.rmtree(target, ignore_errors=True)
    else:
        target.unlink(missing_ok=True)


def _is_junction(path: Path) -> bool:
    """Detect Windows NTFS directory junctions safely."""
    is_junc_fn = getattr(os.path, "isjunction", None)
    if callable(is_junc_fn):
        try:
            return bool(is_junc_fn(path))
        except OSError:
            return False
    return False


def _read_cstring(stream: BinaryIO) -> str:
    """Read a null-terminated UTF-8 string from a binary stream."""
    buf = bytearray()
    while True:
        ch = stream.read(1)
        if not ch:
            raise EOFError("Unexpected EOF while reading GMA string.")
        if ch == b"\x00":
            break
        buf.extend(ch)
    return buf.decode("utf-8", errors="replace")


def extract_gma_pure_python(gma_path: Path, dest_dir: Path) -> int:
    """
    Pure-Python Garry's Mod .gma (GMAD v1-v3) archive parser & extractor.
    Also transparently handles LZMA-compressed Workshop .gma/.bin payloads.
    Returns number of extracted files.
    """
    raw_bytes = gma_path.read_bytes()
    if not raw_bytes.startswith(b"GMAD"):
        # Attempt standard / Valve LZMA decompression if compressed
        try:
            raw_bytes = lzma.decompress(raw_bytes)
        except lzma.LZMAError as exc:
            raise ValueError(f"{gma_path.name} is not a valid GMAD archive: {exc}") from exc

    if not raw_bytes.startswith(b"GMAD"):
        raise ValueError(f"{gma_path.name} missing GMAD magic header.")

    stream = io.BytesIO(raw_bytes)
    magic = stream.read(4)
    assert magic == b"GMAD"

    version_bytes = stream.read(1)
    if len(version_bytes) < 1:
        raise ValueError("Truncated GMA version header.")
    version = version_bytes[0]

    # steamid (uint64) + timestamp (uint64)
    if len(stream.read(16)) < 16:
        raise ValueError("Truncated GMA metadata header.")

    if version > 1:
        # Null-terminated required content strings terminated by an empty string
        while True:
            req = _read_cstring(stream)
            if req == "":
                break

    _addon_name = _read_cstring(stream)
    _addon_desc = _read_cstring(stream)
    _addon_author = _read_cstring(stream)

    if len(stream.read(4)) < 4:
        raise ValueError("Truncated GMA addon version.")

    entries: List[Tuple[str, int]] = []
    while True:
        num_raw = stream.read(4)
        if len(num_raw) < 4:
            raise ValueError("Unexpected EOF in GMA file directory.")
        (file_num,) = struct.unpack("<I", num_raw)
        if file_num == 0:
            break
        rel_path = _read_cstring(stream)
        size_crc_raw = stream.read(12)
        if len(size_crc_raw) < 12:
            raise ValueError("Unexpected EOF reading GMA entry size/CRC.")
        file_size, _file_crc = struct.unpack("<qI", size_crc_raw)
        if file_size < 0:
            raise ValueError(f"Invalid negative file size in GMA for {rel_path}")
        entries.append((rel_path, file_size))

    dest_resolved = dest_dir.resolve()
    dest_resolved.mkdir(parents=True, exist_ok=True)

    extracted_count = 0
    for rel_path, file_size in entries:
        clean_parts = [
            p for p in re.split(r"[/\\]+", rel_path.strip("/\\")) if p and p not in (".", "..")
        ]
        if not clean_parts:
            stream.seek(file_size, io.SEEK_CUR)
            continue

        out_file = (dest_resolved / Path(*clean_parts)).resolve()
        # Enforce strict path containment inside dest_resolved
        if os.path.commonpath([str(dest_resolved), str(out_file)]) != str(dest_resolved):
            stream.seek(file_size, io.SEEK_CUR)
            continue

        out_file.parent.mkdir(parents=True, exist_ok=True)
        payload = stream.read(file_size)
        out_file.write_bytes(payload)
        extracted_count += 1

    return extracted_count


class DeploymentEngine:
    """Executes per-AppID deployment strategies (direct_copy, symlink, gma_extract)."""

    def __init__(self, store: StateStore) -> None:
        self.store = store

    def _find_gmad_binary(self, app_id: str) -> Optional[Path]:
        if self.store.config.gmad_path:
            configured = self.store.resolve_path(self.store.config.gmad_path)
            if configured.is_file():
                return configured

        game = self.store.manifest.games.get(app_id)
        if game:
            install = Path(game.install_path)
            for rel in ("bin/gmad.exe", "bin/win64/gmad.exe"):
                candidate = install / rel
                if candidate.is_file():
                    return candidate
        return None

    def undeploy_item(self, item: SubscribedItem) -> None:
        if item.deployed_target_path:
            target = Path(item.deployed_target_path)
            remove_deployed_target(target)
            item.deployed_target_path = ""

    def deploy_item(self, app_id: str, item: SubscribedItem) -> Path:
        """Deploy a single cached Workshop item into the game's configured target path."""
        rule = self.store.get_rule_for_game(app_id)
        mode = normalize_deployment_mode(rule.mode)
        target_root = self.store.resolve_path(rule.target_path)
        target_root.mkdir(parents=True, exist_ok=True)

        src_dir = Path(item.local_cache_path)
        if not src_dir.exists():
            raise FileNotFoundError(
                f"Workshop cache folder missing for {item.publishedfileid}: {src_dir}"
            )

        # Clean previous deployment location if rule or folder changed
        if item.deployed_target_path:
            old_target = Path(item.deployed_target_path)
            remove_deployed_target(old_target)

        folder_name = sanitize_folder_name(item.title, item.publishedfileid)
        dest_dir = target_root / folder_name
        remove_deployed_target(dest_dir)

        if mode == "direct_copy":
            if src_dir.is_dir():
                shutil.copytree(src_dir, dest_dir, dirs_exist_ok=True)
            else:
                dest_dir.mkdir(parents=True, exist_ok=True)
                shutil.copy2(src_dir, dest_dir / src_dir.name)
            self.store.logs.push(
                "DAEMON",
                f"[direct_copy] Mirrored {item.publishedfileid} -> {dest_dir}",
            )
            return dest_dir

        if mode == "symlink":
            linked = False
            try:
                os.symlink(str(src_dir), str(dest_dir), target_is_directory=True)
                linked = True
            except OSError:
                # On Windows without Developer Mode, create an NTFS Directory Junction (no admin required)
                if os.name == "nt" and src_dir.is_dir():
                    creation_flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
                    res = subprocess.run(
                        ["cmd", "/c", "mklink", "/J", str(dest_dir), str(src_dir)],
                        capture_output=True,
                        text=True,
                        creationflags=creation_flags,
                    )
                    if res.returncode == 0 and dest_dir.exists():
                        linked = True

            if not linked:
                # Graceful fallback if filesystem does not support symlinks/junctions (e.g. exFAT)
                shutil.copytree(src_dir, dest_dir, dirs_exist_ok=True)
                self.store.logs.push(
                    "DAEMON",
                    f"[symlink->copy fallback] Filesystem rejected link; copied -> {dest_dir}",
                )
            else:
                self.store.logs.push(
                    "DAEMON",
                    f"[symlink] Linked {dest_dir} <=> {src_dir}",
                )
            return dest_dir

        if mode == "gma_extract":
            gma_files = list(src_dir.rglob("*.gma")) + list(src_dir.rglob("*.bin"))
            zip_files = list(src_dir.rglob("*.zip"))
            gmad_exe = self._find_gmad_binary(app_id)

            if gma_files:
                dest_dir.mkdir(parents=True, exist_ok=True)
                total_extracted = 0
                for gma_file in gma_files:
                    used_gmad = False
                    if gmad_exe and gma_file.suffix.lower() == ".gma":
                        creation_flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
                        res = subprocess.run(
                            [
                                str(gmad_exe),
                                "extract",
                                "-file",
                                str(gma_file),
                                "-out",
                                str(dest_dir),
                            ],
                            capture_output=True,
                            text=True,
                            creationflags=creation_flags,
                        )
                        if res.returncode == 0 and any(dest_dir.iterdir()):
                            used_gmad = True
                            self.store.logs.push(
                                "DAEMON",
                                f"[gma_extract] Extracted {gma_file.name} via gmad.exe -> {dest_dir}",
                            )
                    if not used_gmad:
                        count = extract_gma_pure_python(gma_file, dest_dir)
                        total_extracted += count
                        self.store.logs.push(
                            "DAEMON",
                            f"[gma_extract] Extracted {count} file(s) from {gma_file.name} (pure-Python parser) -> {dest_dir}",
                        )
                return dest_dir

            if zip_files:
                dest_dir.mkdir(parents=True, exist_ok=True)
                for zf_path in zip_files:
                    with zipfile.ZipFile(zf_path, "r") as zf:
                        zf.extractall(dest_dir)
                self.store.logs.push(
                    "DAEMON",
                    f"[gma_extract] Unpacked {len(zip_files)} zip archive(s) -> {dest_dir}",
                )
                return dest_dir

            # Unpacked folder fallback
            shutil.copytree(src_dir, dest_dir, dirs_exist_ok=True)
            self.store.logs.push(
                "DAEMON",
                f"[gma_extract] No .gma archive needed; copied unpacked addon -> {dest_dir}",
            )
            return dest_dir

        raise ValueError(f"Unsupported deployment mode: {mode}")

    def deploy_game(self, app_id: str) -> dict:
        """Deploy or re-deploy all cached subscribed mods for `app_id`."""
        game = self.store.manifest.games.get(str(app_id))
        if not game:
            raise KeyError(f"Game AppID {app_id} is not tracked.")

        deployed_ids: List[str] = []
        skipped_ids: List[str] = []

        for item in game.subscribed_items:
            if not item.enabled:
                skipped_ids.append(item.publishedfileid)
                continue
            if item.local_cache_path and Path(item.local_cache_path).exists():
                out_path = self.deploy_item(str(app_id), item)
                item.deployed_target_path = str(out_path)
                deployed_ids.append(item.publishedfileid)
            else:
                skipped_ids.append(item.publishedfileid)

        self.store.save_manifest()
        self.store.logs.notify_state_changed()
        return {
            "app_id": str(app_id),
            "mode": self.store.get_rule_for_game(str(app_id), game).mode,
            "deployed_count": len(deployed_ids),
            "deployed_ids": deployed_ids,
            "skipped_ids": skipped_ids,
        }
