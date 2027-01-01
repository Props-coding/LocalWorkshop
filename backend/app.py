"""FastAPI REST application for LocalWorkshop."""

from __future__ import annotations

import asyncio
import json
import os
from contextlib import asynccontextmanager
from pathlib import Path
from typing import AsyncGenerator, Optional

from fastapi import BackgroundTasks, FastAPI, HTTPException, Query, Request, Response
from fastapi.middleware.cors import CORSMiddleware
from fastapi.responses import FileResponse, PlainTextResponse, StreamingResponse
from fastapi.staticfiles import StaticFiles

from backend import __version__
from backend.deployer import DeploymentEngine
from backend.models import (
    CheckUpdatesRequest,
    ConfigUpdateRequest,
    DeploymentRule,
    ManualGameRequest,
    OpenFolderRequest,
    ResolveWorkshopRequest,
    RuleUpdateRequest,
    SubscribeRequest,
    ToggleModRequest,
    UpdateAllRequest,
    WebViewOpenRequest,
    mode_display_label,
    normalize_deployment_mode,
)
from backend.scanner import prune_missing_games, register_manual_game, scan_configured_libraries
from backend.steamcmd import SteamCMDManager
from backend.storage import PROJECT_ROOT, store
from backend.webview_bridge import WebViewController, build_userscript_js
from backend.workshop_api import browse_workshop_catalog, resolve_workshop_item, search_steam_games

FRONTEND_DIR = PROJECT_ROOT / "frontend"

deployer = DeploymentEngine(store)
steamcmd = SteamCMDManager(store)
webview_ctrl = WebViewController(store)


@asynccontextmanager
async def lifespan(_app: FastAPI) -> AsyncGenerator[None, None]:
    prune_missing_games(store)
    store.logs.push(
        "DAEMON",
        f"LocalWorkshop v{__version__} initialized. Cache: {store.resolve_path(store.config.cache_dir)}",
    )
    # Trigger non-blocking SteamCMD bootstrap on startup if binary is missing
    if not steamcmd.is_ready():
        asyncio.create_task(_background_bootstrap())
    else:
        store.logs.push("READY", f"SteamCMD anonymous session standby ({steamcmd.get_binary_path()}).")
    yield


async def _background_bootstrap() -> None:
    try:
        await steamcmd.ensure_steamcmd()
    except Exception:
        pass


app = FastAPI(
    title="LocalWorkshop Local Daemon",
    version=__version__,
    lifespan=lifespan,
)

# Allow Steam Community WebView pages & local frontend to call REST endpoints cleanly
app.add_middleware(
    CORSMiddleware,
    allow_origins=["*"],
    allow_credentials=False,
    allow_methods=["*"],
    allow_headers=["*"],
)


@app.middleware("http")
async def allow_private_network_middleware(request: Request, call_next):
    """Support Chromium Private Network Access preflights when Steam HTTPS page calls 127.0.0.1."""
    if request.method == "OPTIONS" and request.headers.get("access-control-request-private-network"):
        resp = Response(status_code=204)
        resp.headers["Access-Control-Allow-Origin"] = "*"
        resp.headers["Access-Control-Allow-Methods"] = "GET, POST, PUT, DELETE, OPTIONS"
        resp.headers["Access-Control-Allow-Headers"] = "*"
        resp.headers["Access-Control-Allow-Private-Network"] = "true"
        return resp

    response = await call_next(request)
    response.headers["Access-Control-Allow-Private-Network"] = "true"
    if request.url.path == "/" or request.url.path.startswith("/static/"):
        response.headers["Cache-Control"] = "no-store, no-cache, must-revalidate, max-age=0"
        response.headers["Pragma"] = "no-cache"
    return response


# --- Health, Config, State & Manifest ---


@app.get("/api/health")
async def api_health():
    total_mods = sum(len(g.subscribed_items) for g in store.manifest.games.values())
    return {
        "status": "ok",
        "service": "LocalWorkshop",
        "version": __version__,
        "steamcmd_ready": steamcmd.is_ready(),
        "steamcmd_bootstrapping": steamcmd.bootstrapping,
        "steamcmd_path": str(steamcmd.get_binary_path()),
        "api_key_configured": bool(store.config.steam_web_api_key.strip()),
        "tracked_games": len(store.manifest.games),
        "subscribed_mods": total_mods,
        "api_base_url": webview_ctrl.api_base_url,
    }


@app.get("/api/state")
async def api_get_state():
    return {
        "version": __version__,
        "steamcmdReady": steamcmd.is_ready(),
        "steamcmdBootstrapping": steamcmd.bootstrapping,
        "apiKeyConfigured": bool(store.config.steam_web_api_key.strip()),
        "apiBaseUrl": webview_ctrl.api_base_url,
        "webviewSupported": webview_ctrl.webview_module is not None,
        "config": store.config.model_dump(),
        "games": store.build_frontend_games_payload(),
        "logs": store.logs.list_logs(),
    }


@app.get("/api/manifest")
async def api_get_manifest():
    return store.manifest.model_dump()


@app.get("/api/config")
async def api_get_config():
    return store.config.model_dump()


@app.put("/api/config")
async def api_update_config(req: ConfigUpdateRequest):
    if req.game_root_dirs is not None:
        store.config.game_root_dirs = [p.strip() for p in req.game_root_dirs if p and p.strip()]
    if req.steam_web_api_key is not None:
        store.config.steam_web_api_key = req.steam_web_api_key.strip()
    if req.steamcmd_path is not None and req.steamcmd_path.strip():
        store.config.steamcmd_path = req.steamcmd_path.strip()
    if req.gmad_path is not None:
        store.config.gmad_path = req.gmad_path.strip()
    if req.cache_dir is not None and req.cache_dir.strip():
        store.config.cache_dir = req.cache_dir.strip()
        store.resolve_path(store.config.cache_dir).mkdir(parents=True, exist_ok=True)

    store.save_config()
    store.save_manifest()
    store.logs.push("DAEMON", "Updated data/config.json settings.")
    store.logs.notify_state_changed()
    return {"ok": True, "config": store.config.model_dump()}


@app.post("/api/steamcmd/bootstrap")
async def api_bootstrap_steamcmd():
    try:
        path = await steamcmd.ensure_steamcmd()
        return {"ok": True, "steamcmd_path": str(path)}
    except Exception as exc:
        raise HTTPException(status_code=500, detail=str(exc)) from exc


# --- 1. Local Game Library Scanner ---


@app.get("/api/scan")
async def api_scan_games():
    await scan_configured_libraries(store)
    return {
        "ok": True,
        "games": store.build_frontend_games_payload(),
    }


@app.post("/api/games/manual")
async def api_register_manual_game(req: ManualGameRequest):
    try:
        game = await register_manual_game(
            store=store,
            app_id=req.app_id,
            install_path=req.install_path,
            title=req.title,
            mode=req.mode,
            target_path=req.target_path,
        )
        return {
            "ok": True,
            "app_id": game.app_id,
            "games": store.build_frontend_games_payload(),
        }
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc


@app.get("/api/games/search")
async def api_search_games(q: str = Query("", description="Steam game title query")):
    try:
        items = await search_steam_games(q)
        return {"ok": True, "items": items}
    except Exception as exc:
        raise HTTPException(status_code=502, detail=f"Steam store search failed: {exc}") from exc


@app.post("/api/system/pick-folder")
async def api_pick_folder():
    chosen = await asyncio.to_thread(webview_ctrl.pick_folder, "Select Game Folder")
    return {"ok": True, "path": chosen or ""}


@app.delete("/api/games/{app_id}")
async def api_remove_game(app_id: str):
    if app_id not in store.manifest.games:
        raise HTTPException(status_code=404, detail=f"AppID {app_id} not found.")
    removed = store.manifest.games.pop(app_id)
    store.save_manifest()
    store.logs.push("DAEMON", f'Removed game "{removed.title}" (AppID {app_id}) from manifest.')
    store.logs.notify_state_changed()
    return {"ok": True, "games": store.build_frontend_games_payload()}


# --- 2. Steam Workshop Metadata & Search ---


@app.post("/api/workshop/resolve")
async def api_resolve_workshop(req: ResolveWorkshopRequest):
    try:
        details = await resolve_workshop_item(req.url_or_id, store=store)
        return details
    except ValueError as exc:
        raise HTTPException(status_code=404, detail=str(exc)) from exc
    except Exception as exc:
        raise HTTPException(status_code=502, detail=f"Steam API error: {exc}") from exc


@app.get("/api/workshop/browse")
async def api_browse_workshop(
    appid: str = Query(..., description="Steam AppID to browse"),
    search_text: str = Query("", description="Optional search text or Workshop ID"),
    query_type: str = Query("popular", description="Sort mode: popular, recent, rated"),
    tag: str = Query("All", description="Optional category tag"),
    page: int = Query(1, ge=1),
):
    try:
        return await browse_workshop_catalog(
            store=store,
            app_id=appid,
            search_text=search_text,
            query_type=query_type,
            tag=tag,
            page=page,
        )
    except PermissionError as exc:
        raise HTTPException(status_code=403, detail=str(exc)) from exc
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc
    except Exception as exc:
        raise HTTPException(status_code=502, detail=f"Failed querying Steam Workshop: {exc}") from exc


# --- 3. SteamCMD Downloader & Batch Update Checker ---


@app.post("/api/workshop/subscribe")
async def api_subscribe_workshop(req: SubscribeRequest, background_tasks: BackgroundTasks):
    try:
        # Resolve quickly upfront so invalid IDs fail immediately with 404 and UI gets item title
        details = await resolve_workshop_item(req.workshop_id, store=store)
        resolved_app = str(req.app_id or details.get("consumer_app_id") or "").strip()
        if not resolved_app or resolved_app == "0":
            raise HTTPException(
                status_code=400,
                detail="Unable to determine consumer_app_id for this item; pass app_id explicitly.",
            )

        if details.get("is_collection") and details.get("children_ids"):
            if req.background:
                background_tasks.add_task(
                    steamcmd.subscribe_collection,
                    details,
                    resolved_app,
                    deployer,
                )
                return {
                    "ok": True,
                    "queued": True,
                    "is_collection": True,
                    "item_count": len(details["children_ids"]),
                    "workshop_id": details["publishedfileid"],
                    "app_id": resolved_app,
                    "title": details["title"],
                }

            items = await steamcmd.subscribe_collection(
                details,
                resolved_app,
                deployer=deployer,
            )
            return {
                "ok": True,
                "queued": False,
                "is_collection": True,
                "item_count": len(items),
                "games": store.build_frontend_games_payload(),
            }

        if req.background:
            background_tasks.add_task(
                steamcmd.subscribe_and_download,
                details["publishedfileid"],
                resolved_app,
                deployer,
            )
            return {
                "ok": True,
                "queued": True,
                "is_collection": False,
                "workshop_id": details["publishedfileid"],
                "app_id": resolved_app,
                "title": details["title"],
            }

        item = await steamcmd.subscribe_and_download(
            details["publishedfileid"],
            resolved_app,
            deployer=deployer,
        )
        return {
            "ok": True,
            "queued": False,
            "is_collection": False,
            "item": item.model_dump(),
            "games": store.build_frontend_games_payload(),
        }
    except ValueError as exc:
        raise HTTPException(status_code=404, detail=str(exc)) from exc


@app.post("/api/workshop/{workshop_id}/toggle")
async def api_toggle_workshop_item(workshop_id: str, req: ToggleModRequest):
    item = await steamcmd.toggle_item_enabled(
        workshop_id=workshop_id,
        enabled=req.enabled,
        app_id=req.app_id,
        deployer=deployer,
    )
    if item is None:
        raise HTTPException(status_code=404, detail=f"Workshop item {workshop_id} is not subscribed.")
    return {
        "ok": True,
        "workshop_id": item.publishedfileid,
        "enabled": item.enabled,
        "games": store.build_frontend_games_payload(),
    }


@app.post("/api/workshop/check-updates")
async def api_check_updates(req: CheckUpdatesRequest):
    summary = await steamcmd.check_updates(app_id=req.app_id)
    return {
        "ok": True,
        **summary,
        "games": store.build_frontend_games_payload(),
    }


@app.post("/api/workshop/update-all")
async def api_update_all(req: UpdateAllRequest, background_tasks: BackgroundTasks):
    if req.background:
        background_tasks.add_task(
            steamcmd.update_all_outdated,
            req.app_id,
            deployer,
        )
        return {"ok": True, "queued": True}

    summary = await steamcmd.update_all_outdated(app_id=req.app_id, deployer=deployer)
    return {
        "ok": True,
        "queued": False,
        **summary,
        "games": store.build_frontend_games_payload(),
    }


@app.delete("/api/workshop/{workshop_id}")
async def api_unsubscribe_workshop(
    workshop_id: str,
    app_id: Optional[str] = Query(None),
):
    removed = steamcmd.unsubscribe_item(
        workshop_id=workshop_id,
        app_id=app_id,
        deployer=deployer,
        delete_cache=True,
    )
    if not removed:
        raise HTTPException(status_code=404, detail=f"Workshop item {workshop_id} is not subscribed.")
    return {
        "ok": True,
        "workshop_id": workshop_id,
        "games": store.build_frontend_games_payload(),
    }


# --- 4. Per-Game Deployment Engine ---


@app.put("/api/rules/{app_id}")
async def api_update_rule(app_id: str, req: RuleUpdateRequest):
    canonical_mode = normalize_deployment_mode(req.mode)
    target = req.target_path.strip()
    if not target:
        raise HTTPException(status_code=400, detail="Target deployment path cannot be empty.")

    rule = DeploymentRule(
        mode=canonical_mode,
        target_path=target,
        auto_update_on_launch=req.auto_update_on_launch,
    )
    store.config.deployment_rules[str(app_id)] = rule
    store.save_config()

    game = store.manifest.games.get(str(app_id))
    g_title = game.title if game else f"AppID {app_id}"
    store.logs.push(
        "DAEMON",
        f"Saved deployment rule for {g_title}: [{canonical_mode}] -> {target}",
    )
    store.logs.notify_state_changed()

    return {
        "ok": True,
        "app_id": str(app_id),
        "rule": rule.model_dump(),
        "modeLabel": mode_display_label(rule.mode),
        "games": store.build_frontend_games_payload(),
    }


@app.post("/api/deploy/{app_id}")
async def api_deploy_game(app_id: str):
    try:
        result = await asyncio.to_thread(deployer.deploy_game, str(app_id))
        return {
            "ok": True,
            **result,
            "games": store.build_frontend_games_payload(),
        }
    except KeyError as exc:
        raise HTTPException(status_code=404, detail=str(exc)) from exc
    except Exception as exc:
        raise HTTPException(status_code=500, detail=str(exc)) from exc


@app.post("/api/open-folder")
async def api_open_folder(req: OpenFolderRequest):
    game = store.manifest.games.get(str(req.app_id))
    target_path: Optional[Path] = None

    if game and req.workshop_id:
        mod = next((m for m in game.subscribed_items if m.publishedfileid == req.workshop_id), None)
        if mod:
            if mod.deployed_target_path and Path(mod.deployed_target_path).exists():
                target_path = Path(mod.deployed_target_path)
            elif mod.local_cache_path and Path(mod.local_cache_path).exists():
                target_path = Path(mod.local_cache_path)

    if target_path is None:
        rule = store.get_rule_for_game(str(req.app_id), game)
        target_path = store.resolve_path(rule.target_path)
        target_path.mkdir(parents=True, exist_ok=True)

    opened = False
    if os.name == "nt" and hasattr(os, "startfile"):
        try:
            os.startfile(str(target_path))  # type: ignore[attr-defined]
            opened = True
        except OSError:
            opened = False

    store.logs.push("DAEMON", f"Resolved folder path: {target_path}")
    return {"ok": True, "opened": opened, "path": str(target_path)}


# --- 5. Embedded WebView + Userscript Bridge ---


@app.post("/api/webview/open")
async def api_open_webview(req: WebViewOpenRequest):
    return webview_ctrl.open_workshop_window(app_id=req.app_id, url=req.url)


@app.get("/api/webview/userscript.js", response_class=PlainTextResponse)
async def api_get_userscript(app_id: str = Query("108600")):
    sub_ids = webview_ctrl.get_subscribed_ids()
    return build_userscript_js(webview_ctrl.api_base_url, app_id, sub_ids)


# --- Console Log Stream (SSE) & Log Management ---


@app.get("/api/logs")
async def api_get_logs():
    return {"logs": store.logs.list_logs()}


@app.delete("/api/logs")
async def api_clear_logs():
    store.logs.clear()
    return {"ok": True}


@app.get("/api/logs/stream")
async def api_stream_logs(request: Request):
    sub = store.logs.subscribe()
    _, queue = sub

    async def event_generator():
        try:
            while True:
                if await request.is_disconnected():
                    break
                try:
                    event = await asyncio.wait_for(queue.get(), timeout=15.0)
                    yield f"data: {json.dumps(event)}\n\n"
                except asyncio.TimeoutError:
                    yield ": keepalive\n\n"
        finally:
            store.logs.unsubscribe(sub)

    return StreamingResponse(
        event_generator(),
        media_type="text/event-stream",
        headers={
            "Cache-Control": "no-cache",
            "Connection": "keep-alive",
            "X-Accel-Buffering": "no",
        },
    )


# --- Frontend Static Hosting ---

if FRONTEND_DIR.is_dir():
    app.mount("/static", StaticFiles(directory=str(FRONTEND_DIR)), name="static")


@app.get("/")
async def serve_index():
    index_file = FRONTEND_DIR / "index.html"
    if not index_file.is_file():
        raise HTTPException(status_code=404, detail="Frontend index.html not found.")
    return FileResponse(str(index_file))
