"""
LocalWorkshop — Desktop Mod & Steam Workshop Manager Entry Point.

Starts the local FastAPI REST daemon on 127.0.0.1:<port> and launches the
standalone pywebview desktop window backed by Edge WebView2 on Windows.
"""

from __future__ import annotations

import argparse
import os
import socket
import sys
import threading
import time

import httpx
import uvicorn

from backend.app import app, webview_ctrl


def find_available_port(preferred: int = 48920, host: str = "127.0.0.1") -> int:
    """Use `preferred` port if free, otherwise bind an available ephemeral localhost port."""
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        try:
            sock.bind((host, preferred))
            return preferred
        except OSError:
            pass

    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind((host, 0))
        return int(sock.getsockname()[1])


def wait_for_server(base_url: str, timeout_sec: float = 15.0) -> bool:
    """Wait until FastAPI /api/health responds with HTTP 200."""
    deadline = time.monotonic() + timeout_sec
    while time.monotonic() < deadline:
        try:
            resp = httpx.get(f"{base_url}/api/health", timeout=1.5)
            if resp.status_code == 200:
                return True
        except Exception:
            pass
        time.sleep(0.15)
    return False


def main() -> None:
    # Guard against sys.stdout / sys.stderr being None when launched windowless via pythonw.exe
    if sys.stdout is None:
        sys.stdout = open(os.devnull, "w", encoding="utf-8")
    if sys.stderr is None:
        sys.stderr = open(os.devnull, "w", encoding="utf-8")

    parser = argparse.ArgumentParser(description="LocalWorkshop Desktop Mod & SteamCMD Manager")
    parser.add_argument("--host", default="127.0.0.1", help="Bind host (default: 127.0.0.1)")
    parser.add_argument("--port", type=int, default=48920, help="Preferred local port (default: 48920)")
    parser.add_argument(
        "--headless",
        action="store_true",
        help="Run FastAPI REST server only without launching pywebview desktop window",
    )
    args = parser.parse_args()

    port = find_available_port(args.port, args.host)
    base_url = f"http://{args.host}:{port}"

    if args.headless:
        webview_ctrl.attach_runtime(None, base_url)
        print(f"LocalWorkshop server running at {base_url}")
        uvicorn.run(app, host=args.host, port=port, log_level="info")
        return

    import webview

    webview_ctrl.attach_runtime(webview, base_url)

    server_config = uvicorn.Config(
        app=app,
        host=args.host,
        port=port,
        log_level="warning",
    )
    server = uvicorn.Server(config=server_config)

    server_thread = threading.Thread(target=server.run, name="LocalWorkshopAPI", daemon=True)
    server_thread.start()

    if not wait_for_server(base_url):
        print("Error: LocalWorkshop backend server failed to start in time.", file=sys.stderr)
        sys.exit(1)

    main_window = webview.create_window(
        title="LocalWorkshop — Local Mod & SteamCMD Manager",
        url=f"{base_url}/?t={int(time.time())}",
        width=1340,
        height=860,
        min_size=(960, 640),
        background_color="#0b0e14",
    )
    webview_ctrl.attach_main_window(main_window)

    gui_backend = "edgechromium" if os.name == "nt" else None
    try:
        webview.start(gui=gui_backend, private_mode=False)
    finally:
        server.should_exit = True


if __name__ == "__main__":
    main()
