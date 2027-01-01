# LocalWorkshop — Project Goals

## Overall Project Success
- **Primary outcome:** A non-Steam gamer can add a game, subscribe to Workshop items or collections, toggle mods on/off, and understand any SteamCMD failure without touching config files or terminals.
- **Key metrics:**
  - Duplicate onboarding CTAs on empty state: `<= 2` (down from 6)
  - First-launch diagnostic console footprint: `0px` (collapsed by default; down from 144px)
  - Unwired / placebo UI controls: `0` (down from 1)
  - Steps to add a game without knowing its AppID: in-app name search + native folder picker
- **How to measure:** Inspect rendered DOM in `frontend/index.html` / `render.js` and run automated FastAPI endpoint verification.

## Subsystem Goals

### Game Discovery & Registration
- **Goal:** Let users add games by name and folder dialog without manual AppID lookup or path typing.
- **Target:** `GET /api/games/search?q=...` returns live Steam Store matches; `POST /api/system/pick-folder` opens a native OS folder dialog.
- **How to measure:** Endpoint test against FastAPI `TestClient`.

### Workshop Downloads & Mod Lifecycle
- **Goal:** Support single items, Workshop collections, non-destructive enable/disable toggles, and human-readable SteamCMD error messages.
- **Target:** Collection URLs resolve to child Workshop IDs; toggling a mod undeploys/redeploys without deleting cache; anonymous-restricted errors report a plain-English `errorMessage`.
- **How to measure:** Unit/API test verifying collection parsing, toggle state transitions, and error classifier.

## Guardrails (Must Not Regress)
- Local-only operation preserved (no cloud telemetry or accounts).
- Anonymous SteamCMD workflow preserved.
- Zero new frontend build tools or external Python packages required.
- All existing REST endpoints remain backward-compatible.
