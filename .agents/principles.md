# LocalWorkshop — Project Principles

## Core Principles

### 1. Gamer-First over Daemon-First
- **Tradeoff:** Clear consumer workflows over exposing internal daemon/filesystem mechanics.
- **In practice:** Collapse diagnostic consoles and raw JSON inspectors by default; write copy around player intent ("Add a game", "Subscribe to mods") rather than implementation details (`steam_appid.txt`, "Local Daemon").
- **Exception bar:** Power-user diagnostics remain 1 click away inside Settings or the Activity Console toggle.

### 2. Keyless-First over API-Key-Gated
- **Tradeoff:** Features that work out of the box without a Steam Web API key over features requiring manual developer keys.
- **In practice:** Prioritize keyless Valve endpoints (`GetPublishedFileDetails/v1/`, `GetCollectionDetails/v1/`, `storesearch`) and the Edge WebView2 userscript bridge. Treat API-key features as optional enhancements.
- **Exception bar:** Optional Steam Web API key support may remain in Settings for users who want native full-text Workshop search.

### 3. Honest Controls over Placebo UI
- **Tradeoff:** Fewer controls that actually work over impressive-looking toggles or previews that do nothing.
- **In practice:** Never ship an unwired toggle (e.g., `Auto-update on launch` without a launcher) or inaccurate UI hints (`depth 3` when scanning `depth 7`).
- **Exception bar:** None.

### 4. Non-Destructive Mod Management over Destructive Toggles
- **Tradeoff:** Keeping downloaded cache intact when disabling a mod over saving a few megabytes by deleting it on every toggle.
- **In practice:** Separate **Disable** (undeploy from game folder, preserve cache) from **Unsubscribe** (undeploy + delete cache).
- **Exception bar:** Explicit "Unsubscribe" or user-triggered cache cleanup.

### 5. Local-Only & Boring Dependencies
- **Tradeoff:** Zero-build static frontend and lightweight Python backend over heavy JS bundlers or cloud accounts.
- **In practice:** Keep the frontend in vanilla ES modules + Tailwind CDN and backend in FastAPI + httpx + pywebview.
- **Exception bar:** A dependency that eliminates a major cross-platform bug or unlocks a core capability with minimal footprint.

## Explicit Non-Goals
- Hosting pirated game files or cracked binaries.
- Requiring a Steam login for normal operation (anonymous SteamCMD remains the default).
- Acting as a full game launcher or cloud-synced account service.
