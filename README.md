<div align="center">

<img src=".github/readme/header-dark.svg" width="100%" alt="LocalWorkshop. A Workshop manager for games outside the Steam client.">

<p>
  <a href="#what-it-does">Features</a> ·
  <a href="#deployment">Deployment</a> ·
  <a href="#get-started">Get started</a> ·
  <a href="#privacy">Privacy</a>
</p>

<img src=".github/readme/preview-dark.svg" width="100%" alt="LocalWorkshop: library and updates, embedded Workshop browser, and per-game deployment rules">

</div>

<!-- DRAG & DROP localworkshop-launch-web.mp4 ONTO THE BLANK LINE BELOW IN GITHUB'S README WEB EDITOR -->


---

<a id="what-it-does"></a>
## What it does

- **Finds games across folders.** Scans the root directories you configure (including Unity `*_Data\Plugins\x86_64` and Unreal plugin subtrees) for `steam_appid.txt` or `.ini` AppID markers, caches titles and cover headers from Steam, and prunes entries when a game folder is removed. GOG, Epic or standalone installs without an AppID file can be registered manually with a folder path and AppID.
- **Subscribes straight from Workshop pages.** Opens Steam Community Workshop in a secondary Edge WebView2 window. Clicking `+ Subscribe` or a collection's `Subscribe to all` sends the item ID straight to your local daemon queue instead of prompting for a Steam login.
- **Resolves links without a key, searches catalogs with one.** Pasting any Workshop URL or numeric ID fetches its title, size, preview and update timestamp through `GetPublishedFileDetails/v1` with no API key. Entering an optional [Steam Web API key](https://steamcommunity.com/dev/apikey) in Settings unlocks full text search, tag filters and sorting inside the native catalog grid.
- **Bootstraps and drives SteamCMD.** Downloads Valve's official `steamcmd.zip` into `./bin/steamcmd/` on first use, runs anonymous Workshop downloads in the background, and streams live progress to the activity console over Server-Sent Events.
- **Checks updates in one pass.** Queries `GetPublishedFileDetails/v1` for every tracked Workshop ID in a single batch `POST` request, flags mods whose remote `time_updated` is newer than your local copy, and downloads + redeploys only what changed.
- **Unpacks Garry's Mod archives.** Includes a pure-Python GMAD (`v1`–`v3` and LZMA) parser so `.gma` Workshop payloads extract cleanly into `garrysmod/addons` even when `gmad.exe` is not installed.

<a id="deployment"></a>
## Deployment

Each tracked game has its own target directory and deployment rule:

| Mode | What it writes | When to use it |
| --- | --- | --- |
| `direct_copy` | Mirrors the downloaded folder from `./cache` into the game's `/Mods` directory | Games that expect plain folders or write config files beside the mod (*RimWorld*, *Timberborn*, *Project Zomboid*, *7 Days to Die*) |
| `symlink` | Creates a directory symlink or Windows NTFS junction (`mklink /J`) pointing at `./cache` | Large modpacks or multi-drive libraries where duplicating gigabytes wastes disk space; junctions need no Administrator prompt |
| `gma_extract` | Extracts `.gma`, LZMA or `.zip` Workshop archives via `gmad.exe` or the built-in Python parser | *Garry's Mod* (`garrysmod/addons`) and games that distribute packed Workshop archives |

LocalWorkshop logs into SteamCMD as `anonymous`. Games with open Workshop depots (*RimWorld*, *Project Zomboid*, *Timberborn*, *Garry's Mod*, *People Playground* and many others) download without an account. Titles whose publishers restrict Workshop depots to logged-in Steam accounts owning the base game cannot be fetched anonymously.

<a id="get-started"></a>
## Get started

LocalWorkshop ships as plain Python and ES6 JavaScript source — no precompiled executables. It runs on Windows 10 or 11 (using the built-in Microsoft Edge WebView2 runtime) with [Python 3.10 or newer](https://www.python.org/downloads/) on your `PATH`.

```powershell
git clone https://github.com/Props-coding/LocalWorkshop.git
cd LocalWorkshop
pip install -r requirements.txt
python run.py
```

Once dependencies are installed, `Start-LocalWorkshop.bat` opens the desktop window directly via `pythonw.exe` without keeping a console window open. Pass `python run.py --headless --port 48920` if you prefer opening the interface in a regular browser.

<details>
<summary><b>Project layout &amp; local REST API</b></summary>

<br>

```text
LocalWorkshop/
├── run.py                    # FastAPI server thread + pywebview (Edge WebView2) window
├── Start-LocalWorkshop.bat   # Optional windowless shortcut (pythonw.exe)
├── requirements.txt          # fastapi, uvicorn, pywebview, httpx, pydantic
├── backend/
│   ├── app.py                # REST routes & SSE log/state stream (127.0.0.1)
│   ├── models.py             # Pydantic schemas
│   ├── storage.py            # Atomic JSON persistence & SSE log bus
│   ├── scanner.py            # Local game folder scanner & Steam appdetails cache
│   ├── workshop_api.py       # Keyless URL/ID resolver & QueryFiles search
│   ├── steamcmd.py           # Official steamcmd.zip bootstrapper & batch runner
│   ├── deployer.py           # direct_copy, symlink/junction & pure-Python GMAD parser
│   └── webview_bridge.py     # Secondary Steam Workshop WebView2 window & subscribe bridge
├── frontend/                 # HTML, CSS & modular ES6 frontend (api, state, render, app)
└── data/
    └── config.example.json   # Configuration template (live data/*.json is gitignored)
```

Key endpoints served on `http://127.0.0.1:48920`:

| Endpoint | Purpose |
| --- | --- |
| `GET /api/health` | Daemon status, SteamCMD readiness and tracked counts |
| `GET /api/scan` · `POST /api/games/manual` | Scan configured game roots or register a custom folder + AppID |
| `POST /api/workshop/resolve` | Resolve a Steam Workshop URL or ID without an API key |
| `GET /api/workshop/browse` | Search Workshop items via `IPublishedFileService/QueryFiles/v1` |
| `POST /api/workshop/subscribe` · `DELETE /api/workshop/{id}` | Download & deploy via SteamCMD, or unsubscribe & clean up |
| `POST /api/workshop/check-updates` · `POST /api/workshop/update-all` | Batch timestamp check and one-click update of outdated mods |
| `PUT /api/rules/{app_id}` · `POST /api/deploy/{app_id}` | Configure and run per-game deployment rules |
| `GET /api/logs/stream` | Server-Sent Events stream for real-time console output |

</details>

<a id="privacy"></a>
## Privacy

LocalWorkshop has no accounts, no analytics and no telemetry. Your game folders, optional Steam Web API key, manifest (`data/workshop_manifest.json`) and downloaded Workshop cache (`cache/`) stay in the app directory on your machine and are excluded by `.gitignore`. The local server binds strictly to `127.0.0.1` and goes online only to:

- download official `steamcmd.zip` from `steamcdn-a.akamaihd.net` when `./bin/steamcmd/steamcmd.exe` is missing, and pull the Workshop depots you subscribe to
- query Workshop item details and timestamps at `api.steampowered.com` (sending your Steam Web API key only to `IPublishedFileService/QueryFiles/v1` if you choose to enter one)
- look up game titles and cover headers at `store.steampowered.com` for detected AppIDs, caching the result locally
- load `steamcommunity.com` inside the secondary WebView2 window only when you open it.

## Status

LocalWorkshop is an independent project tested on Windows 10 and 11. Expect rough edges around unusual mod folder layouts, and please [open an issue](https://github.com/Props-coding/LocalWorkshop/issues) if a game needs custom path or archive handling.

## License

Copyright © LocalWorkshop Contributors. Released under the [MIT License](LICENSE).

---

<div align="center">
<sub>Built with Python, FastAPI, pywebview and SteamCMD, for people who run their games outside the Steam client.</sub>
</div>
