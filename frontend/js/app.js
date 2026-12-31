/**
 * Main frontend controller wiring UI interactions & SSE streams to LocalWorkshop REST endpoints.
 */

import { api } from './api.js';
import { appState, activeGame, applyBackendState } from './state.js';
import {
  renderAll,
  renderInstalledTab,
  renderBrowseTab,
  renderWebviewOverlay,
  renderRulesTab,
  renderSidebar,
  renderHeader,
  renderConsole,
  renderManifestJson,
  refreshIcons,
  showToast,
} from './render.js';

let browseDebounceTimer = null;

async function syncStateFromServer() {
  const payload = await api.getState();
  applyBackendState(payload);
  renderAll();
}

async function loadCatalogForActiveGame(force = false) {
  const game = activeGame();
  if (!game) return;

  const searchInput = document.getElementById('browse-search-input');
  const sortSelect = document.getElementById('browse-sort-select');
  const searchText = searchInput ? searchInput.value.trim() : '';
  const queryType = sortSelect ? sortSelect.value : 'popular';

  if (!force && appState.catalogByApp[game.appId] && !searchText && appState.browseTag === 'All') {
    renderBrowseTab();
    refreshIcons();
    return;
  }

  appState.browseLoading = true;
  renderBrowseTab();
  refreshIcons();

  try {
    const res = await api.browseWorkshop({
      appId: game.appId,
      searchText,
      queryType,
      tag: appState.browseTag,
    });
    appState.apiKeyConfigured = Boolean(res.api_key_configured);
    appState.catalogByApp[game.appId] = res.items || [];
    appState.catalogTagsByApp[game.appId] = res.tags || ['All'];
  } catch (err) {
    showToast(err.message || 'Failed browsing Workshop');
  } finally {
    appState.browseLoading = false;
    renderAll();
  }
}

function switchWorkspaceTab(tabName) {
  appState.activeTab = tabName;
  const panels = {
    installed: document.getElementById('panel-installed'),
    browse: document.getElementById('panel-browse'),
    rules: document.getElementById('panel-rules'),
  };

  Object.entries(panels).forEach(([key, el]) => {
    el.classList.toggle('hidden', key !== tabName);
  });

  document.querySelectorAll('.workspace-tab').forEach((btn) => {
    const isActive = btn.dataset.tab === tabName;
    btn.className = isActive
      ? 'workspace-tab px-4 py-2.5 text-xs font-medium border-b-2 border-sky-400 text-sky-300 flex items-center gap-2 transition'
      : 'workspace-tab px-4 py-2.5 text-xs font-medium border-b-2 border-transparent text-slate-400 hover:text-slate-200 flex items-center gap-2 transition';
  });

  if (tabName === 'browse') {
    loadCatalogForActiveGame(false);
  } else if (tabName === 'rules') {
    renderRulesTab();
  } else {
    renderInstalledTab();
  }
  refreshIcons();
}

async function handleSubscribeOrToggle(workshopIdOrUrl, explicitAppId = null) {
  const game = activeGame();
  const targetAppId = explicitAppId || (game ? game.appId : null);

  // Check if already subscribed on the active game -> unsubscribe
  if (game && game.mods.some((m) => m.workshopId === String(workshopIdOrUrl))) {
    try {
      const res = await api.unsubscribeWorkshop(workshopIdOrUrl, game.appId);
      applyBackendState({ games: res.games });
      renderAll();
      showToast(`Unsubscribed ${workshopIdOrUrl}`);
    } catch (err) {
      showToast(err.message || 'Failed to unsubscribe');
    }
    return;
  }

  try {
    // Resolve first via POST /api/workshop/resolve
    const resolved = await api.resolveWorkshop(workshopIdOrUrl);
    const wid = resolved.publishedfileid;
    const itemAppId = resolved.consumer_app_id || targetAppId;

    appState.downloadingIds.add(wid);
    const hookStatus = document.getElementById('webview-hook-status');
    if (hookStatus) hookStatus.textContent = `Downloading ${wid}...`;
    renderAll();

    await api.subscribeWorkshop({
      workshopId: wid,
      appId: itemAppId,
      background: true,
    });

    if (itemAppId) {
      appState.selectedAppId = String(itemAppId);
    }
    showToast(`Queued "${resolved.title}" via SteamCMD`);
    await syncStateFromServer();
  } catch (err) {
    showToast(err.message || 'Could not resolve Workshop item');
  }
}

function connectLogStream() {
  const es = new EventSource('/api/logs/stream');
  es.onmessage = async (ev) => {
    try {
      const payload = JSON.parse(ev.data);
      if (payload.type === 'log' && payload.entry) {
        appState.logs.push(payload.entry);
        if (appState.logs.length > 500) appState.logs.shift();
        renderConsole();
      } else if (payload.type === 'state_changed') {
        const hookStatus = document.getElementById('webview-hook-status');
        await syncStateFromServer();
        if (hookStatus && appState.downloadingIds.size === 0) {
          hookStatus.textContent = 'Ready';
        }
      }
    } catch {
      // Ignore malformed SSE frames
    }
  };
}

function openSettingsModal() {
  const modal = document.getElementById('settings-modal');
  document.getElementById('settings-roots-input').value = (
    appState.config.game_root_dirs || []
  ).join('\n');
  document.getElementById('settings-apikey-input').value =
    appState.config.steam_web_api_key || '';
  document.getElementById('settings-steamcmd-input').value =
    appState.config.steamcmd_path || './bin/steamcmd/steamcmd.exe';
  document.getElementById('settings-gmad-input').value = appState.config.gmad_path || '';
  modal.classList.remove('hidden');
}

async function triggerScanDrives() {
  const icon = document.getElementById('scan-icon');
  const label = document.getElementById('scan-btn-label');
  icon.classList.add('animate-spin');
  label.textContent = 'Scanning...';
  try {
    const res = await api.scanGames();
    applyBackendState({ games: res.games });
    renderAll();
    showToast(`Detected ${res.games.length} local game(s)`);
  } catch (err) {
    showToast(err.message || 'Scan failed');
  } finally {
    icon.classList.remove('animate-spin');
    label.textContent = 'Scan Drives';
  }
}

document.addEventListener('DOMContentLoaded', async () => {
  // Initial load + SSE connection
  try {
    await syncStateFromServer();
  } catch (err) {
    showToast(`Backend connection error: ${err.message}`);
  }
  connectLogStream();

  // Workspace Tab Switching
  document.querySelectorAll('.workspace-tab').forEach((btn) => {
    btn.addEventListener('click', () => switchWorkspaceTab(btn.dataset.tab));
  });

  // Sidebar Game Selection
  document.getElementById('sidebar-game-list').addEventListener('click', (e) => {
    const btn = e.target.closest('[data-select-game]');
    if (!btn) return;
    appState.selectedAppId = btn.dataset.selectGame;
    appState.browseTag = 'All';
    renderAll();
    if (appState.activeTab === 'browse') {
      loadCatalogForActiveGame(false);
    }
  });

  // Scan Drives (Sidebar + Empty State)
  document.getElementById('btn-scan-drives').addEventListener('click', triggerScanDrives);
  document.getElementById('btn-empty-scan').addEventListener('click', triggerScanDrives);

  // SteamCMD Bootstrap click in Daemon Status card
  document.getElementById('status-steamcmd').addEventListener('click', async () => {
    if (appState.steamcmdReady || appState.steamcmdBootstrapping) return;
    showToast('Bootstrapping official SteamCMD...');
    try {
      await api.bootstrapSteamCmd();
      await syncStateFromServer();
      showToast('SteamCMD ready!');
    } catch (err) {
      showToast(err.message || 'SteamCMD bootstrap failed');
    }
  });

  // Untrack Game Button
  document.getElementById('btn-remove-game').addEventListener('click', async () => {
    const game = activeGame();
    if (!game) return;
    try {
      const res = await api.removeGame(game.appId);
      applyBackendState({ games: res.games });
      renderAll();
      showToast(`Untracked ${game.title}`);
    } catch (err) {
      showToast(err.message || 'Could not untrack game');
    }
  });

  // Check Updates (Batch GetPublishedFileDetails/v1)
  document.getElementById('btn-check-updates').addEventListener('click', async () => {
    const game = activeGame();
    if (!game) return;
    const icon = document.getElementById('check-updates-icon');
    icon.classList.add('animate-spin');
    try {
      const res = await api.checkUpdates(game.appId);
      applyBackendState({ games: res.games });
      renderAll();
      showToast(
        res.outdated > 0
          ? `${res.outdated} update(s) available`
          : `Checked ${res.checked} mod(s): all up to date`
      );
    } catch (err) {
      showToast(err.message || 'Update check failed');
    } finally {
      icon.classList.remove('animate-spin');
    }
  });

  // Check & Update All
  document.getElementById('btn-update-all').addEventListener('click', async () => {
    const game = activeGame();
    if (!game) return;
    try {
      await api.updateAll(game.appId, true);
      showToast(`Started batch check & update for ${game.title}`);
    } catch (err) {
      showToast(err.message || 'Batch update failed');
    }
  });

  // Quick-Add Bar (URL or Workshop ID)
  const submitQuickFetch = async () => {
    const input = document.getElementById('quick-add-input');
    const raw = input.value.trim();
    if (!raw) {
      showToast('Paste a Steam Workshop URL or numeric ID');
      return;
    }
    input.value = '';
    const game = activeGame();
    await handleSubscribeOrToggle(raw, game ? game.appId : null);
  };

  document.getElementById('btn-quick-fetch').addEventListener('click', submitQuickFetch);
  document.getElementById('quick-add-input').addEventListener('keydown', (e) => {
    if (e.key === 'Enter') submitQuickFetch();
  });

  // Installed Mods Filter & Search
  document.getElementById('installed-search-input').addEventListener('input', () => {
    renderInstalledTab();
    refreshIcons();
  });

  document.querySelectorAll('.mod-filter-btn').forEach((btn) => {
    btn.addEventListener('click', () => {
      appState.installedFilter = btn.dataset.modFilter;
      document.querySelectorAll('.mod-filter-btn').forEach((b) => {
        b.className =
          b.dataset.modFilter === appState.installedFilter
            ? 'mod-filter-btn px-2.5 py-1 rounded-md text-xs font-medium bg-card text-slate-100'
            : 'mod-filter-btn px-2.5 py-1 rounded-md text-xs font-medium text-slate-400 hover:text-slate-200';
      });
      renderInstalledTab();
      refreshIcons();
    });
  });

  // Installed Mods Table Actions
  document.getElementById('installed-mods-tbody').addEventListener('click', async (e) => {
    const updBtn = e.target.closest('[data-update-mod]');
    const folderBtn = e.target.closest('[data-open-folder]');
    const unsubBtn = e.target.closest('[data-unsub-mod]');
    const game = activeGame();
    if (!game) return;

    if (updBtn) {
      const wid = updBtn.dataset.updateMod;
      appState.downloadingIds.add(wid);
      renderAll();
      try {
        await api.subscribeWorkshop({ workshopId: wid, appId: game.appId, background: true });
        showToast(`Updating Workshop item ${wid}...`);
      } catch (err) {
        showToast(err.message || 'Failed to update mod');
      }
    } else if (folderBtn) {
      const wid = folderBtn.dataset.openFolder;
      try {
        const res = await api.openFolder(game.appId, wid);
        showToast(`Folder: ${res.path}`);
      } catch (err) {
        showToast(err.message || 'Could not open folder');
      }
    } else if (unsubBtn) {
      const wid = unsubBtn.dataset.unsubMod;
      try {
        const res = await api.unsubscribeWorkshop(wid, game.appId);
        applyBackendState({ games: res.games });
        renderAll();
        showToast(`Unsubscribed ${wid}`);
      } catch (err) {
        showToast(err.message || 'Failed to unsubscribe');
      }
    }
  });

  // Browse Mode Switcher
  document.getElementById('btn-browse-mode-native').addEventListener('click', () => {
    appState.browseMode = 'native';
    document.getElementById('btn-browse-mode-native').className =
      'px-3 py-1.5 rounded-md text-xs font-medium bg-card text-sky-300 border border-sky-400/30 flex items-center gap-1.5 transition';
    document.getElementById('btn-browse-mode-webview').className =
      'px-3 py-1.5 rounded-md text-xs font-medium text-slate-400 hover:text-slate-200 flex items-center gap-1.5 transition';
    document.getElementById('browse-native-wrapper').classList.remove('hidden');
    document.getElementById('browse-webview-wrapper').classList.add('hidden');
  });

  document.getElementById('btn-browse-mode-webview').addEventListener('click', () => {
    appState.browseMode = 'webview';
    document.getElementById('btn-browse-mode-webview').className =
      'px-3 py-1.5 rounded-md text-xs font-medium bg-card text-sky-300 border border-sky-400/30 flex items-center gap-1.5 transition';
    document.getElementById('btn-browse-mode-native').className =
      'px-3 py-1.5 rounded-md text-xs font-medium text-slate-400 hover:text-slate-200 flex items-center gap-1.5 transition';
    document.getElementById('browse-native-wrapper').classList.add('hidden');
    document.getElementById('browse-webview-wrapper').classList.remove('hidden');
    renderBrowseTab();
    refreshIcons();
  });

  document.getElementById('browse-search-input').addEventListener('input', () => {
    clearTimeout(browseDebounceTimer);
    browseDebounceTimer = setTimeout(() => loadCatalogForActiveGame(true), 350);
  });

  document.getElementById('browse-sort-select').addEventListener('change', () => {
    loadCatalogForActiveGame(true);
  });

  document.getElementById('browse-tags-container').addEventListener('click', (e) => {
    const tagBtn = e.target.closest('[data-browse-tag]');
    if (!tagBtn) return;
    appState.browseTag = tagBtn.dataset.browseTag;
    loadCatalogForActiveGame(true);
  });

  document.getElementById('panel-browse').addEventListener('click', async (e) => {
    const subBtn = e.target.closest('[data-toggle-sub]');
    if (subBtn) {
      const game = activeGame();
      await handleSubscribeOrToggle(subBtn.dataset.toggleSub, game ? game.appId : null);
      return;
    }

    const openItemWebview = e.target.closest('[data-open-item-webview]');
    if (openItemWebview) {
      const game = activeGame();
      const wid = openItemWebview.dataset.openItemWebview;
      const targetUrl = `https://steamcommunity.com/sharedfiles/filedetails/?id=${wid}`;
      const res = await api.openWebview(game ? game.appId : '108600', targetUrl);
      showToast(res.opened ? 'Opened Workshop item in Edge WebView2' : res.message);
    }
  });

  document.getElementById('webview-item-selector').addEventListener('change', () => {
    const game = activeGame();
    if (!game) return;
    const items = appState.catalogByApp[game.appId] || [];
    renderWebviewOverlay(items);
  });

  document.getElementById('btn-launch-live-webview').addEventListener('click', async () => {
    const game = activeGame();
    if (!game) return;
    const urlInput = document.getElementById('webview-url-input');
    const customUrl = urlInput ? urlInput.value.trim() : '';
    try {
      const res = await api.openWebview(game.appId, customUrl || null);
      showToast(
        res.opened
          ? `Opened Steam Workshop WebView2 for ${game.title}`
          : res.message || 'WebView requires desktop window mode'
      );
    } catch (err) {
      showToast(err.message || 'Failed opening WebView');
    }
  });

  // Deployment Rules Tab Controls
  document.getElementById('rule-strategy-cards').addEventListener('click', (e) => {
    const card = e.target.closest('[data-rule-mode]');
    const game = activeGame();
    if (!card || !game) return;
    game.mode = card.dataset.ruleMode;
    renderRulesTab();
    refreshIcons();
  });

  document.getElementById('btn-toggle-autolaunch').addEventListener('click', () => {
    const game = activeGame();
    if (!game) return;
    game.autoUpdateOnLaunch = !game.autoUpdateOnLaunch;
    renderRulesTab();
  });

  document.getElementById('btn-save-rule').addEventListener('click', async () => {
    const game = activeGame();
    if (!game) return;
    const targetPath = document.getElementById('rule-target-path-input').value.trim();
    if (!targetPath) {
      showToast('Enter a target deployment path');
      return;
    }
    try {
      const res = await api.saveRule(game.appId, {
        mode: game.mode,
        target_path: targetPath,
        auto_update_on_launch: game.autoUpdateOnLaunch,
      });
      applyBackendState({ games: res.games });
      renderAll();
      showToast('Deployment rule saved to config.json');
    } catch (err) {
      showToast(err.message || 'Could not save rule');
    }
  });

  document.getElementById('btn-deploy-now').addEventListener('click', async () => {
    const game = activeGame();
    if (!game) return;
    try {
      // Save rule first so target path & mode match what's visible on screen
      const targetPath = document.getElementById('rule-target-path-input').value.trim();
      if (targetPath) {
        await api.saveRule(game.appId, {
          mode: game.mode,
          target_path: targetPath,
          auto_update_on_launch: game.autoUpdateOnLaunch,
        });
      }
      const res = await api.deployGame(game.appId);
      applyBackendState({ games: res.games });
      renderAll();
      showToast(`Deployed ${res.deployed_count} cached mod(s) (${res.mode})`);
    } catch (err) {
      showToast(err.message || 'Deployment failed');
    }
  });

  // Manifest JSON Slide-Over Drawer
  const openManifest = async () => {
    try {
      appState.manifestRaw = await api.getManifest();
      renderManifestJson();
    } catch (err) {
      showToast(err.message || 'Failed loading workshop_manifest.json');
    }
    document.getElementById('manifest-backdrop').classList.remove('hidden');
    document.getElementById('manifest-drawer').classList.remove('translate-x-full');
  };
  const closeManifest = () => {
    document.getElementById('manifest-backdrop').classList.add('hidden');
    document.getElementById('manifest-drawer').classList.add('translate-x-full');
  };
  document.getElementById('btn-open-manifest').addEventListener('click', openManifest);
  document.getElementById('btn-close-manifest').addEventListener('click', closeManifest);
  document.getElementById('manifest-backdrop').addEventListener('click', closeManifest);

  document.getElementById('btn-copy-manifest').addEventListener('click', async () => {
    const text = document.getElementById('manifest-json-output').textContent;
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      const ta = document.createElement('textarea');
      ta.value = text;
      document.body.appendChild(ta);
      ta.select();
      document.execCommand('copy');
      document.body.removeChild(ta);
    }
    showToast('workshop_manifest.json copied to clipboard');
  });

  // Console Drawer Toggle & Clear
  document.getElementById('btn-toggle-console').addEventListener('click', () => {
    appState.consoleVisible = !appState.consoleVisible;
    document
      .getElementById('bottom-console')
      .classList.toggle('hidden', !appState.consoleVisible);
  });

  document.getElementById('btn-clear-console').addEventListener('click', async () => {
    await api.clearLogs();
    appState.logs = [];
    renderConsole();
  });

  // Register Custom Game Path Modal
  const customModal = document.getElementById('custom-game-modal');
  const openCustomModal = () => customModal.classList.remove('hidden');
  const closeCustomModal = () => customModal.classList.add('hidden');

  document.getElementById('btn-open-custom-modal').addEventListener('click', openCustomModal);
  document.getElementById('btn-empty-custom').addEventListener('click', openCustomModal);
  document.getElementById('btn-close-custom-modal').addEventListener('click', closeCustomModal);
  document.getElementById('btn-cancel-custom-modal').addEventListener('click', closeCustomModal);

  document.getElementById('btn-submit-custom-game').addEventListener('click', async () => {
    const title = document.getElementById('custom-title-input').value.trim();
    const appId = document.getElementById('custom-appid-input').value.trim();
    const mode = document.getElementById('custom-mode-input').value;
    const installPath = document.getElementById('custom-path-input').value.trim();

    if (!appId || !installPath) {
      showToast('Please enter Steam AppID and Game Install Path');
      return;
    }

    try {
      const res = await api.addManualGame({
        app_id: appId,
        install_path: installPath,
        title: title || null,
        mode,
      });
      appState.selectedAppId = String(res.app_id);
      applyBackendState({ games: res.games });
      closeCustomModal();
      document.getElementById('custom-title-input').value = '';
      document.getElementById('custom-appid-input').value = '';
      document.getElementById('custom-path-input').value = '';
      renderAll();
      showToast(`Registered AppID ${res.app_id}`);
    } catch (err) {
      showToast(err.message || 'Could not register game');
    }
  });

  // Settings Modal (config.json)
  const settingsModal = document.getElementById('settings-modal');
  const closeSettingsModal = () => settingsModal.classList.add('hidden');

  document.getElementById('btn-open-settings').addEventListener('click', openSettingsModal);
  document.getElementById('btn-empty-settings').addEventListener('click', openSettingsModal);
  document.getElementById('btn-banner-settings').addEventListener('click', openSettingsModal);
  document.getElementById('btn-close-settings-modal').addEventListener('click', closeSettingsModal);
  document.getElementById('btn-cancel-settings-modal').addEventListener('click', closeSettingsModal);

  document.getElementById('btn-save-settings').addEventListener('click', async () => {
    const rootsRaw = document.getElementById('settings-roots-input').value;
    const roots = rootsRaw
      .split(/\r?\n/)
      .map((s) => s.trim())
      .filter(Boolean);
    const apiKey = document.getElementById('settings-apikey-input').value.trim();
    const steamcmdPath = document.getElementById('settings-steamcmd-input').value.trim();
    const gmadPath = document.getElementById('settings-gmad-input').value.trim();

    try {
      await api.updateConfig({
        game_root_dirs: roots,
        steam_web_api_key: apiKey,
        steamcmd_path: steamcmdPath,
        gmad_path: gmadPath,
      });
      closeSettingsModal();
      // Clear cached catalog so new API key takes immediate effect
      appState.catalogByApp = {};
      await syncStateFromServer();
      if (appState.activeTab === 'browse') {
        await loadCatalogForActiveGame(true);
      }
      showToast('Saved configuration to data/config.json');
    } catch (err) {
      showToast(err.message || 'Failed saving settings');
    }
  });
});
