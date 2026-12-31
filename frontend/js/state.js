/**
 * Centralized reactive frontend state store for LocalWorkshop.
 */

export const appState = {
  version: '1.0.0',
  apiBaseUrl: window.location.origin,
  steamcmdReady: false,
  steamcmdBootstrapping: false,
  apiKeyConfigured: false,
  webviewSupported: false,
  config: {
    game_root_dirs: [],
    steam_web_api_key: '',
    steamcmd_path: './bin/steamcmd/steamcmd.exe',
    gmad_path: '',
    cache_dir: './cache',
  },

  selectedAppId: null,
  activeTab: 'installed',
  installedFilter: 'all',
  browseMode: 'native',
  browseTag: 'All',
  browseLoading: false,
  consoleVisible: true,

  // Pending optimistic download IDs before SSE refresh arrives
  downloadingIds: new Set(),

  games: [],
  catalogByApp: {},
  catalogTagsByApp: {},
  manifestRaw: null,
  logs: [],
};

export function activeGame() {
  if (!appState.games || appState.games.length === 0) {
    return null;
  }
  const found = appState.games.find((g) => g.appId === appState.selectedAppId);
  if (found) return found;
  appState.selectedAppId = appState.games[0].appId;
  return appState.games[0];
}

export function applyBackendState(payload) {
  if (!payload) return;
  if (payload.version) appState.version = payload.version;
  if (payload.apiBaseUrl) appState.apiBaseUrl = payload.apiBaseUrl;
  if (typeof payload.steamcmdReady === 'boolean') appState.steamcmdReady = payload.steamcmdReady;
  if (typeof payload.steamcmdBootstrapping === 'boolean') {
    appState.steamcmdBootstrapping = payload.steamcmdBootstrapping;
  }
  if (typeof payload.apiKeyConfigured === 'boolean') {
    appState.apiKeyConfigured = payload.apiKeyConfigured;
  }
  if (typeof payload.webviewSupported === 'boolean') {
    appState.webviewSupported = payload.webviewSupported;
  }
  if (payload.config) {
    appState.config = payload.config;
  }
  if (Array.isArray(payload.games)) {
    appState.games = payload.games;
    // Reconcile optimistic downloadingIds against live server mod status
    const stillDownloading = new Set();
    for (const g of appState.games) {
      for (const m of g.mods || []) {
        if (m.status === 'downloading') {
          stillDownloading.add(m.workshopId);
        }
      }
    }
    appState.downloadingIds = stillDownloading;

    if (appState.games.length > 0) {
      const exists = appState.games.some((g) => g.appId === appState.selectedAppId);
      if (!exists) {
        appState.selectedAppId = appState.games[0].appId;
      }
    } else {
      appState.selectedAppId = null;
    }
  }
  if (Array.isArray(payload.logs)) {
    appState.logs = payload.logs;
  }
}
