<div align="center">

<img src=".github/readme/header-dark.svg" width="100%" alt="LocalWorkshop. A Workshop manager for games outside the Steam client.">

<p>
  <a href="#features">Features</a> ·
  <a href="#deployment">Deployment</a> ·
  <a href="#download">Download</a> ·
  <a href="#building-from-source">Build</a> ·
  <a href="#privacy">Privacy</a>
</p>

<img src=".github/readme/preview-dark.svg" width="100%" alt="LocalWorkshop: library and updates, Steam Workshop browser, and per-game deployment rules">

</div>

<!-- DRAG & DROP localworkshop-launch.mp4 ONTO THE BLANK LINE BELOW IN GITHUB'S README WEB EDITOR -->


---

<a id="features"></a>
## Features

- **Native Cross-Platform Desktop App (Windows, macOS, Linux)** — Built with **Rust + Tauri v2** (~12–16 MB self-contained executable, zero Python or Node runtime required, 100% offline-ready embedded UI).
- **Zero-Friction Game Discovery** — Auto-scans game folders for `steam_appid.txt` & `.ini` AppID markers (with nested `bin/` deduplication), or add any GOG, Epic, or standalone game via **Steam name search** + **native OS folder picker**.
- **Keyless Steam Workshop Browser + Userscript Bridge** — Opens the real Steam Workshop in a native window with 1-click **Subscribe** and **Collection** interception, or paste any Workshop item / Collection URL directly.
- **Steam-Grade Native Browse (Optional API Key)** — Add an optional [Steam Web API key](https://steamcommunity.com/dev/apikey) in Settings to unlock full-text search, Steam's official **grouped `+` Include / `-` Exclude category facets**, real total item counts, pagination, and a Mod Detail view.
- **Non-Destructive Mod Lifecycle** — Enable/disable mods without deleting cached downloads, batch update checks across one or all games, live download queue indicator, and plain-English SteamCMD error diagnostics.

<a id="deployment"></a>
## Deployment

Built-in presets automatically configure the right folder & strategy for popular Workshop titles, and every game can be customized in **Deployment Rules**:

| Mode | What it writes | When to use it |
| --- | --- | --- |
| `direct_copy` | Mirrors each mod into its own subfolder in the target directory | Games expecting plain mod folders (*RimWorld*, *Project Zomboid*, *Wallpaper Engine*, *Cities: Skylines*, *Timberborn*) |
| `flat_copy` | Copies mod files directly into the target addons folder without nested subfolders | Single-file / `.vpk` games (*Left 4 Dead 2* `left4dead2/addons`) |
| `symlink` | Creates a directory symlink (macOS/Linux) or Windows NTFS junction (`mklink /J`) pointing at local cache | Large modpacks or multi-drive libraries without duplicating gigabytes |
| `gma_extract` | Extracts `.gma`, LZMA, or `.zip` Workshop archives via `gmad` or the built-in pure-Rust GMAD parser | *Garry's Mod* (`garrysmod/addons`) and packed Workshop archives |

<a id="download"></a>
## Download

Grab the latest pre-built installer from [GitHub Releases](https://github.com/Props-coding/LocalWorkshop/releases):

- **Windows:** `.msi` installer or `.exe`
- **macOS:** `.dmg` (Apple Silicon `aarch64` & Intel `x64`)
- **Linux:** `.AppImage` or `.deb`

<a id="building-from-source"></a>
## Building From Source

Requires [Rust](https://rustup.rs/) (stable).

```bash
cargo test --manifest-path src-tauri/Cargo.toml
cargo build --release --manifest-path src-tauri/Cargo.toml
```

Output binary: `src-tauri/target/release/localworkshop` (`.exe` on Windows).

### Cutting a Cross-Platform Release

Push a version tag to trigger [.github/workflows/release.yml](.github/workflows/release.yml):

```bash
git tag v2.0.0
git push origin v2.0.0
```

GitHub Actions builds clean, stripped Windows, macOS (Apple Silicon + Intel), and Linux release bundles automatically.

<a id="privacy"></a>
## Privacy & Local-Only Operation

- Runs 100% locally (`127.0.0.1`) with zero telemetry, analytics, or external accounts.
- Your configuration (`data/config.json`, including any optional Steam Web API key) and mod manifest (`data/workshop_manifest.json`) stay strictly on your machine.
- Uses anonymous SteamCMD sessions by default (`login anonymous`).
