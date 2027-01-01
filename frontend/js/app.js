/**
 * Main frontend controller wiring UI interactions & SSE streams to LocalWorkshop REST endpoints.
 */

import { api } from './api.js?v=1.4';
import { appState, activeGame, applyBackendState } from './state.js?v=1.4';
import {
  renderAll,
  renderInstalledTab,
  renderBrowseTab,
  renderRulesTab,
  renderSidebar,
  renderHeader,
  renderConsole,
  renderManifestJson,
  buildCardArtwork,
  formatDate,
  escapeHtml,
  refreshIcons,
  showToast,
} from './render.js?v=1.4';

let browseDebounceTimer = null;
let gameSearchDebounceTimer = null;

async function syncStateFromServer() {
  const payload = await api.getState();
  applyBackendState(payload);
  renderAll();
}

async function loadTagGroupsForActiveGame() {
  const game = activeGame();
  if (!game || appState.browseTagGroupsByApp[game.appId]) return;
  try {
    const res = await api.fetchWorkshopTags(game.appId);
    appState.browseTagGroupsByApp[game.appId] = res.groups || [];
    renderBrowseTab();
    refreshIcons();
  } catch {
    // Silent fallback if Steam Community is unreachable
  }
}

async function loadCatalogForActiveGame(force = false) {
  const game = activeGame();
  if (!game) return;

  const searchInput = document.getElementById('browse-search-input');
  const sortSelect = document.getElementById('browse-sort-select');
  const searchText = searchInput ? searchInput.value.trim() : '';
  const queryType = sortSelect ? sortSelect.value : 'popular';
  const hasFilters =
    Boolean(searchText) ||
    appState.browseRequiredTags.length > 0 ||
    appState.browseExcludedTags.length > 0 ||
    appState.browsePage > 1;

  if (!force && appState.catalogByApp[game.appId] && !hasFilters) {
    renderBrowseTab();
    refreshIcons();
    loadTagGroupsForActiveGame();
    return;
  }

  appState.browseLoading = true;
  renderBrowseTab();
  refreshIcons();
  loadTagGroupsForActiveGame();

  try {
    const res = await api.browseWorkshop({
      appId: game.appId,
      searchText,
      queryType,
      requiredTags: appState.browseRequiredTags,
      excludedTags: appState.browseExcludedTags,
      page: appState.browsePage,
    });
    appState.apiKeyConfigured = Boolean(res.api_key_configured);
    appState.catalogByApp[game.appId] = res.items || [];
    appState.browseTotalByApp[game.appId] = res.total ?? (res.items || []).length;
    appState.browseTotalPagesByApp[game.appId] = res.total_pages ?? 1;
  } catch (err) {
    showToast(err.message || 'Failed browsing Workshop', 'error');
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
    btn.setAttribute('aria-selected', String(isActive));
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

const workshopIdIn = (text) => String(text).match(/[?&]id=(\d{5,15})/)?.[1] || String(text).match(/^\s*(\d+)\s*$/)?.[1];

async function subscribe(workshopIdOrUrl) {
  const game = activeGame();
  const knownId = workshopIdIn(workshopIdOrUrl);
  const existing = (game?.mods || []).find((m) => m.workshopId === knownId);
  if (existing && existing.status !== 'error') {
    showToast(`"${existing.title}" is already in your list`);
    return;
  }

  let wid = null;
  try {
    const resolved = await api.resolveWorkshop(workshopIdOrUrl);
    wid = resolved.publishedfileid;
    const itemAppId = resolved.consumer_app_id || (game ? game.appId : null);

    appState.downloadingIds.add(wid);
    renderAll();

    const res = await api.subscribeWorkshop({ workshopId: wid, appId: itemAppId, background: true });
    if (itemAppId) appState.selectedAppId = String(itemAppId);
    showToast(
      res && res.is_collection
        ? `Downloading "${resolved.title}" (${res.item_count} mods)`
        : `Downloading "${resolved.title}"`
    );
    await syncStateFromServer();
  } catch (err) {
    if (wid) appState.downloadingIds.delete(wid);
    renderAll();
    showToast(err.message || 'Could not find that Workshop item', 'error');
  }
}

async function removeMod(workshopId) {
  const game = activeGame();
  if (!game) return;
  const title = game.mods.find((m) => m.workshopId === workshopId)?.title || workshopId;
  try {
    const res = await api.unsubscribeWorkshop(workshopId, game.appId);
    applyBackendState({ games: res.games });
    renderAll();
    showToast(`Removed "${title}"`);
  } catch (err) {
    showToast(err.message || 'Failed to remove mod', 'error');
  }
}

/** Removing deletes the download, so it takes a second click within three seconds. */
let confirmRemoveTimer = null;
function askThenRemove(workshopId) {
  clearTimeout(confirmRemoveTimer);
  if (appState.confirmRemove === workshopId) {
    appState.confirmRemove = null;
    removeMod(workshopId);
    return;
  }
  appState.confirmRemove = workshopId;
  renderAll();
  confirmRemoveTimer = setTimeout(() => {
    appState.confirmRemove = null;
    renderAll();
  }, 3000);
}

/** Dialogs take over the keyboard while open and give focus back when they close. */
let focusBeforeDialog = null;
function openDialog(el, firstField) {
  focusBeforeDialog = document.activeElement;
  document.getElementById('app-header').inert = true;
  document.getElementById('app-body').inert = true;
  el.classList.remove('hidden');
  firstField?.focus();
}
function closeDialog(el) {
  if (el.classList.contains('hidden')) return;
  el.classList.add('hidden');
  document.getElementById('app-header').inert = false;
  document.getElementById('app-body').inert = false;
  focusBeforeDialog?.focus?.({ preventScroll: true });
}

function connectLogStream() {
  const es = new EventSource('/api/logs/stream');
  let wasConnected = false;
  es.onopen = () => {
    // Anything that changed while the connection was down was missed, so catch up.
    if (wasConnected) syncStateFromServer().catch(() => {});
    wasConnected = true;
  };
  es.onmessage = async (ev) => {
    try {
      const payload = JSON.parse(ev.data);
      if (payload.type === 'log' && payload.entry) {
        appState.logs.push(payload.entry);
        if (appState.logs.length > 500) appState.logs.shift();
        renderConsole();
      } else if (payload.type === 'state_changed') {
        await syncStateFromServer();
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
    appState.config.steamcmd_path || '';
  document.getElementById('settings-gmad-input').value = appState.config.gmad_path || '';
  openDialog(modal, document.getElementById('settings-roots-input'));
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
    showToast(res.games.length === 1 ? 'Found 1 game' : `Found ${res.games.length} games`);
  } catch (err) {
    showToast(err.message || 'Scan failed', 'error');
  } finally {
    icon.classList.remove('animate-spin');
    label.textContent = 'Scan';
  }
}

document.addEventListener('DOMContentLoaded', async () => {
  // Initial load + SSE connection
  try {
    await syncStateFromServer();
  } catch (err) {
    showToast(`LocalWorkshop isn't responding: ${err.message}`, 'error');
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
    appState.confirmRemove = null;
    appState.browseRequiredTags = [];
    appState.browseExcludedTags = [];
    appState.browsePage = 1;
    renderAll();
    if (appState.activeTab === 'browse') {
      loadCatalogForActiveGame(false);
    }
  });

  // Global Check All Games for Updates
  document.getElementById('btn-check-all-games').addEventListener('click', async () => {
    const icon = document.getElementById('check-all-games-icon');
    if (icon) icon.classList.add('animate-spin');
    try {
      const res = await api.checkUpdates(null);
      applyBackendState({ games: res.games });
      renderAll();
      showToast(
        res.outdated > 0
          ? `${res.outdated} update(s) available across all games`
          : `Checked ${res.checked} mod(s): all up to date`
      );
    } catch (err) {
      showToast(err.message || 'Global update check failed', 'error');
    } finally {
      if (icon) icon.classList.remove('animate-spin');
    }
  });

  // Scan Drives (Sidebar + Empty State)
  document.getElementById('btn-scan-drives').addEventListener('click', triggerScanDrives);
  document.getElementById('btn-empty-scan').addEventListener('click', triggerScanDrives);

  // SteamCMD Bootstrap click in Daemon Status card
  document.getElementById('status-steamcmd').addEventListener('click', async () => {
    if (appState.steamcmdReady || appState.steamcmdBootstrapping) return;
    showToast('Downloading SteamCMD from Valve...');
    try {
      await api.bootstrapSteamCmd();
      await syncStateFromServer();
      showToast('SteamCMD is ready');
    } catch (err) {
      showToast(err.message || 'SteamCMD bootstrap failed', 'error');
    }
  });

  // Untrack Game Button (2-click inline confirmation)
  const removeGameBtn = document.getElementById('btn-remove-game');
  removeGameBtn.addEventListener('click', async () => {
    const game = activeGame();
    if (!game) return;
    if (removeGameBtn.dataset.confirmPending !== '1') {
      removeGameBtn.dataset.confirmPending = '1';
      removeGameBtn.classList.add('bg-rose-500/20', 'text-rose-300', 'border-rose-400/40');
      removeGameBtn.innerHTML = `<span class="text-xs font-semibold">Confirm?</span>`;
      clearTimeout(removeGameBtn.__confirmTimer);
      removeGameBtn.__confirmTimer = setTimeout(() => {
        removeGameBtn.dataset.confirmPending = '0';
        removeGameBtn.classList.remove('bg-rose-500/20', 'text-rose-300', 'border-rose-400/40');
        removeGameBtn.innerHTML = `<i data-lucide="trash-2" class="w-3.5 h-3.5"></i>`;
        refreshIcons();
      }, 3000);
      return;
    }
    clearTimeout(removeGameBtn.__confirmTimer);
    removeGameBtn.dataset.confirmPending = '0';
    removeGameBtn.classList.remove('bg-rose-500/20', 'text-rose-300', 'border-rose-400/40');
    removeGameBtn.innerHTML = `<i data-lucide="trash-2" class="w-3.5 h-3.5"></i>`;
    try {
      const res = await api.removeGame(game.appId);
      applyBackendState({ games: res.games });
      renderAll();
      showToast(`Stopped managing ${game.title}. Its installed mods were left in place.`);
    } catch (err) {
      showToast(err.message || 'Could not remove game', 'error');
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
      showToast(err.message || 'Update check failed', 'error');
    } finally {
      icon.classList.remove('animate-spin');
    }
  });

  // Smart Check / Update All Button
  document.getElementById('btn-update-all').addEventListener('click', async () => {
    const game = activeGame();
    if (!game) return;
    const outdatedCount = (game.mods || []).filter((m) => m.status === 'outdated').length;
    if (outdatedCount > 0) {
      try {
        await api.updateAll(game.appId, true);
        showToast(`Updating ${outdatedCount} outdated mod(s) for ${game.title}`);
      } catch (err) {
        showToast(err.message || 'Batch update failed', 'error');
      }
    } else {
      document.getElementById('btn-check-updates').click();
    }
  });

  // Quick-Add Bar (URL or Workshop ID)
  const submitQuickFetch = async () => {
    const input = document.getElementById('quick-add-input');
    const raw = input.value.trim();
    if (!raw) {
      showToast('Paste a Steam Workshop link or ID first', 'error');
      return;
    }
    input.value = '';
    await subscribe(raw);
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
    const toggleBtn = e.target.closest('[data-toggle-mod-enabled]');
    const steamBtn = e.target.closest('[data-open-steam-mod]');
    const updBtn = e.target.closest('[data-update-mod]');
    const folderBtn = e.target.closest('[data-open-folder]');
    const unsubBtn = e.target.closest('[data-unsub-mod]');
    const game = activeGame();
    if (!game) return;

    if (steamBtn) {
      const wid = steamBtn.dataset.openSteamMod;
      const url = `https://steamcommunity.com/sharedfiles/filedetails/?id=${wid}`;
      try {
        await api.openWebview(game.appId, url);
      } catch {
        window.open(url, '_blank');
      }
      return;
    }

    if (toggleBtn) {
      const wid = toggleBtn.dataset.toggleModEnabled;
      const nextEnabled = toggleBtn.dataset.nextEnabled === '1';
      try {
        const res = await api.toggleWorkshopMod(wid, nextEnabled, game.appId);
        applyBackendState({ games: res.games });
        renderAll();
        showToast(nextEnabled ? 'Mod turned on' : 'Mod turned off. Its download is kept.');
      } catch (err) {
        showToast(err.message || 'Could not toggle mod', 'error');
        await syncStateFromServer();
      }
    } else if (updBtn) {
      const wid = updBtn.dataset.updateMod;
      appState.downloadingIds.add(wid);
      renderAll();
      try {
        await api.subscribeWorkshop({ workshopId: wid, appId: game.appId, background: true });
        const title = game.mods.find((m) => m.workshopId === wid)?.title || wid;
        showToast(`Updating "${title}"`);
      } catch (err) {
        appState.downloadingIds.delete(wid);
        renderAll();
        showToast(err.message || 'Failed to update mod', 'error');
      }
    } else if (folderBtn) {
      const wid = folderBtn.dataset.openFolder;
      try {
        const res = await api.openFolder(game.appId, wid);
        showToast(`Folder: ${res.path}`);
      } catch (err) {
        showToast(err.message || 'Could not open folder', 'error');
      }
    } else if (unsubBtn) {
      askThenRemove(unsubBtn.dataset.unsubMod);
    }
  });

  // Browse Search, Sort, Steam Facet Sidebar (+/-), Pagination & Mod Detail Modal
  const modDetailModal = document.getElementById('mod-detail-modal');
  let activeDetailItem = null;

  const closeModDetail = () => {
    activeDetailItem = null;
    if (modDetailModal) closeDialog(modDetailModal);
  };

  const openModDetail = (item) => {
    const game = activeGame();
    if (!item || !game || !modDetailModal) return;
    activeDetailItem = item;
    document.getElementById('mod-detail-media').innerHTML = item.preview_url
      ? `<img src="${escapeHtml(item.preview_url)}" alt="" class="w-full h-full object-cover" />`
      : buildCardArtwork(item);
    document.getElementById('mod-detail-title').textContent = item.title;
    document.getElementById('mod-detail-meta').textContent = `${item.author ? `by ${item.author} • ` : ''}${item.size} • Updated ${formatDate(item.updated || item.time_updated)} • ID ${item.workshopId}`;
    document.getElementById('mod-detail-tags').innerHTML = (item.tags || [])
      .map(
        (t) =>
          `<span class="px-2 py-0.5 rounded bg-card border border-stroke text-[11px] text-slate-300">${escapeHtml(t)}</span>`
      )
      .join('');
    document.getElementById('mod-detail-desc').textContent =
      item.raw_description || item.description || 'No description provided.';

    const isSub = (game.mods || []).some((m) => m.workshopId === item.workshopId);
    const subBtn = document.getElementById('btn-mod-detail-sub');
    subBtn.textContent = isSub ? 'Remove Mod' : 'Subscribe & Download';
    subBtn.className = isSub
      ? 'px-4 py-1.5 rounded-lg bg-rose-500/20 hover:bg-rose-500/30 text-rose-200 border border-rose-400/40 font-semibold text-xs inline-flex items-center gap-1.5 transition'
      : 'px-4 py-1.5 rounded-lg bg-sky-400 hover:bg-sky-300 text-slate-950 font-semibold text-xs inline-flex items-center gap-1.5 transition';

    openDialog(modDetailModal, subBtn);
    refreshIcons();
  };

  document.getElementById('btn-close-mod-detail').addEventListener('click', closeModDetail);
  modDetailModal.addEventListener('click', (e) => {
    if (e.target === modDetailModal) closeModDetail();
  });
  document.getElementById('btn-mod-detail-steam').addEventListener('click', async () => {
    const game = activeGame();
    if (!activeDetailItem || !game) return;
    const url = `https://steamcommunity.com/sharedfiles/filedetails/?id=${activeDetailItem.workshopId}`;
    try {
      await api.openWebview(game.appId, url);
    } catch {
      window.open(url, '_blank');
    }
  });
  document.getElementById('btn-mod-detail-sub').addEventListener('click', async () => {
    const game = activeGame();
    if (!activeDetailItem || !game) return;
    const wid = activeDetailItem.workshopId;
    const isSub = (game.mods || []).some((m) => m.workshopId === wid);
    closeModDetail();
    // "Remove Mod" in the dialog is already a second, deliberate click.
    await (isSub ? removeMod(wid) : subscribe(wid));
  });

  document.getElementById('browse-search-input').addEventListener('input', () => {
    clearTimeout(browseDebounceTimer);
    browseDebounceTimer = setTimeout(() => {
      appState.browsePage = 1;
      loadCatalogForActiveGame(true);
    }, 350);
  });

  document.getElementById('browse-sort-select').addEventListener('change', () => {
    appState.browsePage = 1;
    loadCatalogForActiveGame(true);
  });

  document.getElementById('btn-browse-prev').addEventListener('click', () => {
    if (appState.browsePage > 1) {
      appState.browsePage -= 1;
      loadCatalogForActiveGame(true);
    }
  });

  document.getElementById('btn-browse-next').addEventListener('click', () => {
    appState.browsePage += 1;
    loadCatalogForActiveGame(true);
  });

  document.getElementById('panel-browse').addEventListener('click', async (e) => {
    const subBtn = e.target.closest('[data-toggle-sub]');
    if (subBtn) {
      const wid = subBtn.dataset.toggleSub;
      const isSub = (activeGame()?.mods || []).some((m) => m.workshopId === wid);
      if (isSub) askThenRemove(wid);
      else await subscribe(wid);
      return;
    }

    const detailBtn = e.target.closest('[data-open-mod-detail]');
    if (detailBtn) {
      const game = activeGame();
      if (!game) return;
      const wid = detailBtn.dataset.openModDetail;
      const item = (appState.catalogByApp[game.appId] || []).find((i) => i.workshopId === wid);
      if (item) openModDetail(item);
      return;
    }

    const incBtn = e.target.closest('[data-facet-include]');
    if (incBtn) {
      const tag = incBtn.dataset.facetInclude;
      appState.browseExcludedTags = appState.browseExcludedTags.filter((t) => t !== tag);
      if (appState.browseRequiredTags.includes(tag)) {
        appState.browseRequiredTags = appState.browseRequiredTags.filter((t) => t !== tag);
      } else {
        appState.browseRequiredTags = [...appState.browseRequiredTags, tag];
      }
      appState.browsePage = 1;
      loadCatalogForActiveGame(true);
      return;
    }

    const excBtn = e.target.closest('[data-facet-exclude]');
    if (excBtn) {
      const tag = excBtn.dataset.facetExclude;
      appState.browseRequiredTags = appState.browseRequiredTags.filter((t) => t !== tag);
      if (appState.browseExcludedTags.includes(tag)) {
        appState.browseExcludedTags = appState.browseExcludedTags.filter((t) => t !== tag);
      } else {
        appState.browseExcludedTags = [...appState.browseExcludedTags, tag];
      }
      appState.browsePage = 1;
      loadCatalogForActiveGame(true);
      return;
    }

    const remReq = e.target.closest('[data-remove-req-tag]');
    if (remReq) {
      appState.browseRequiredTags = appState.browseRequiredTags.filter(
        (t) => t !== remReq.dataset.removeReqTag
      );
      appState.browsePage = 1;
      loadCatalogForActiveGame(true);
      return;
    }

    const remExc = e.target.closest('[data-remove-exc-tag]');
    if (remExc) {
      appState.browseExcludedTags = appState.browseExcludedTags.filter(
        (t) => t !== remExc.dataset.removeExcTag
      );
      appState.browsePage = 1;
      loadCatalogForActiveGame(true);
      return;
    }

    if (e.target.closest('#btn-clear-browse-filters')) {
      appState.browseRequiredTags = [];
      appState.browseExcludedTags = [];
      appState.browsePage = 1;
      loadCatalogForActiveGame(true);
    }
  });

  document.getElementById('btn-launch-live-webview').addEventListener('click', async () => {
    const game = activeGame();
    if (!game) return;
    try {
      const res = await api.openWebview(game.appId, null);
      if (!res.opened) showToast(res.message || 'Could not open Steam Workshop', 'error');
    } catch (err) {
      showToast(err.message || 'Failed opening Steam Workshop', 'error');
    }
  });

  // Deployment Rules edits stay a draft until saved
  const editRule = (change) => {
    const game = activeGame();
    if (!game) return;
    const draft = appState.ruleDraft?.appId === game.appId ? appState.ruleDraft : { appId: game.appId };
    appState.ruleDraft = { ...draft, ...change };
    renderRulesTab();
    refreshIcons();
  };
  document.getElementById('rule-target-path-input').addEventListener('input', (e) => {
    editRule({ targetPath: e.target.value });
  });

  const saveRule = async (game) => {
    const draft = appState.ruleDraft?.appId === game.appId ? appState.ruleDraft : {};
    const res = await api.saveRule(game.appId, {
      mode: draft.mode ?? game.mode,
      target_path: (draft.targetPath ?? game.targetPath ?? '').trim(),
      auto_update_on_launch: game.autoUpdateOnLaunch,
    });
    appState.ruleDraft = null;
    return res;
  };

  document.getElementById('btn-pick-rule-folder').addEventListener('click', async () => {
    try {
      const res = await api.pickFolder();
      if (res && res.path) {
        editRule({ targetPath: res.path });
      }
    } catch (err) {
      showToast(err.message || 'Could not open folder picker', 'error');
    }
  });

  // Deployment Rules Tab Controls
  document.getElementById('rule-strategy-cards').addEventListener('click', (e) => {
    const card = e.target.closest('[data-rule-mode]');
    if (card) editRule({ mode: card.dataset.ruleMode });
  });

  document.getElementById('btn-save-rule').addEventListener('click', async () => {
    const game = activeGame();
    if (!game) return;
    const targetPath = document.getElementById('rule-target-path-input').value.trim();
    if (!targetPath) {
      showToast('Enter the folder mods should go to', 'error');
      return;
    }
    try {
      const res = await saveRule(game);
      applyBackendState({ games: res.games });
      renderAll();
      showToast(`Saved. Press "Deploy Cached Mods Now" to move mods you already have.`);
    } catch (err) {
      showToast(err.message || 'Could not save rule', 'error');
    }
  });

  document.getElementById('btn-deploy-now').addEventListener('click', async () => {
    const game = activeGame();
    if (!game) return;
    try {
      // Save first, so mods go where the screen says they will
      if (document.getElementById('rule-target-path-input').value.trim()) await saveRule(game);
      const res = await api.deployGame(game.appId);
      applyBackendState({ games: res.games });
      renderAll();
      const mods = (n) => (n === 1 ? '1 mod' : `${n} mods`);
      if (res.failed_count > 0) {
        showToast(`${mods(res.deployed_count)} in place, ${res.failed_count} failed. See Installed Mods.`, 'error');
      } else {
        showToast(`${mods(res.deployed_count)} in place`);
      }
    } catch (err) {
      showToast(err.message || 'Deployment failed', 'error');
    }
  });

  // Manifest JSON Slide-Over Drawer
  const openManifest = async () => {
    const settingsM = document.getElementById('settings-modal');
    if (settingsM) closeDialog(settingsM);
    try {
      appState.manifestRaw = await api.getManifest();
      renderManifestJson();
    } catch (err) {
      showToast(err.message || 'Failed loading workshop_manifest.json', 'error');
    }
    document.getElementById('manifest-backdrop').classList.remove('hidden');
    const drawer = document.getElementById('manifest-drawer');
    drawer.inert = false;
    drawer.classList.remove('translate-x-full');
    document.getElementById('btn-close-manifest').focus();
  };
  const closeManifest = () => {
    document.getElementById('manifest-backdrop').classList.add('hidden');
    const drawer = document.getElementById('manifest-drawer');
    drawer.classList.add('translate-x-full');
    drawer.inert = true;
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
    // Keep messages clear of the open log panel
    document.getElementById('toast-box').classList.toggle('bottom-5', !appState.consoleVisible);
    document.getElementById('toast-box').classList.toggle('bottom-44', appState.consoleVisible);
  });

  document.getElementById('btn-clear-console').addEventListener('click', async () => {
    await api.clearLogs();
    appState.logs = [];
    renderConsole();
  });

  // Add Game Modal + Steam Name Search + Native Folder Picker
  const customModal = document.getElementById('custom-game-modal');
  const gameSearchInput = document.getElementById('custom-game-search-input');
  const gameSearchResults = document.getElementById('custom-game-search-results');

  const customErrorBox = document.getElementById('custom-game-error');
  const setCustomError = (msg) => {
    if (!customErrorBox) return;
    if (!msg) {
      customErrorBox.textContent = '';
      customErrorBox.classList.add('hidden');
    } else {
      customErrorBox.textContent = msg;
      customErrorBox.classList.remove('hidden');
    }
  };

  const openCustomModal = () => {
    if (gameSearchInput) gameSearchInput.value = '';
    if (gameSearchResults) {
      gameSearchResults.innerHTML = '';
      gameSearchResults.classList.add('hidden');
    }
    setCustomError('');
    openDialog(customModal, gameSearchInput);
  };
  const closeCustomModal = () => {
    setCustomError('');
    closeDialog(customModal);
  };

  if (gameSearchInput && gameSearchResults) {
    gameSearchInput.addEventListener('input', () => {
      const q = gameSearchInput.value.trim();
      clearTimeout(gameSearchDebounceTimer);
      if (q.length < 2) {
        gameSearchResults.innerHTML = '';
        gameSearchResults.classList.add('hidden');
        return;
      }
      gameSearchDebounceTimer = setTimeout(async () => {
        try {
          const res = await api.searchGames(q);
          const items = res.items || [];
          if (items.length === 0) {
            gameSearchResults.innerHTML = `<div class="px-3 py-2 text-[11px] text-slate-400">No Steam games found.</div>`;
          } else {
            gameSearchResults.innerHTML = items
              .map(
                (it) => `
                  <button type="button" data-pick-game-appid="${escapeHtml(it.appId)}" data-pick-game-title="${escapeHtml(it.title)}" class="w-full text-left px-3 py-2 hover:bg-hover flex items-center gap-2.5 transition">
                    <img src="${escapeHtml(it.headerImage)}" alt="" class="w-10 h-5 rounded object-cover bg-base shrink-0" onerror="this.style.display='none'" />
                    <span class="text-xs text-slate-100 truncate flex-1">${escapeHtml(it.title)}</span>
                    <span class="font-mono text-[10px] text-sky-300 shrink-0">${escapeHtml(it.appId)}</span>
                  </button>
                `
              )
              .join('');
          }
          gameSearchResults.classList.remove('hidden');
        } catch {
          gameSearchResults.classList.add('hidden');
        }
      }, 280);
    });

    gameSearchResults.addEventListener('click', (e) => {
      const btn = e.target.closest('[data-pick-game-appid]');
      if (!btn) return;
      document.getElementById('custom-appid-input').value = btn.dataset.pickGameAppid;
      document.getElementById('custom-title-input').value = btn.dataset.pickGameTitle;
      gameSearchInput.value = btn.dataset.pickGameTitle;
      gameSearchResults.classList.add('hidden');
    });
  }

  document.getElementById('btn-pick-custom-folder').addEventListener('click', async () => {
    try {
      const res = await api.pickFolder();
      if (res && res.path) {
        document.getElementById('custom-path-input').value = res.path;
      }
    } catch (err) {
      showToast(err.message || 'Could not open folder picker', 'error');
    }
  });

  document.getElementById('btn-pick-scan-root').addEventListener('click', async () => {
    try {
      const res = await api.pickFolder();
      if (res && res.path) {
        const ta = document.getElementById('settings-roots-input');
        const current = ta.value.trim();
        const lines = current ? current.split(/\r?\n/).map((s) => s.trim()) : [];
        if (!lines.includes(res.path)) {
          lines.push(res.path);
          ta.value = lines.join('\n');
        }
      }
    } catch (err) {
      showToast(err.message || 'Could not open folder picker', 'error');
    }
  });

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
      setCustomError('Enter both a Steam AppID (or search by name above) and a Game Install Path.');
      return;
    }
    setCustomError('');

    try {
      const res = await api.addManualGame({
        app_id: appId,
        install_path: installPath,
        title: title || null,
        mode: mode || null,
      });
      appState.selectedAppId = String(res.app_id);
      applyBackendState({ games: res.games });
      closeCustomModal();
      document.getElementById('custom-title-input').value = '';
      document.getElementById('custom-appid-input').value = '';
      document.getElementById('custom-path-input').value = '';
      renderAll();
      const added = res.games.find((g) => g.appId === String(res.app_id));
      showToast(`Added ${added ? added.title : 'game'}`);
    } catch (err) {
      setCustomError(err.message || 'Could not add game');
    }
  });

  // Settings Modal (config.json)
  const settingsModal = document.getElementById('settings-modal');
  const closeSettingsModal = () => closeDialog(settingsModal);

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
      showToast('Settings saved');
    } catch (err) {
      showToast(err.message || 'Failed saving settings', 'error');
    }
  });

  // Global Escape key closes open modals & drawers
  document.addEventListener('keydown', (e) => {
    if (e.key !== 'Escape') return;
    if (modDetailModal && !modDetailModal.classList.contains('hidden')) closeModDetail();
    if (!customModal.classList.contains('hidden')) closeCustomModal();
    if (!settingsModal.classList.contains('hidden')) closeSettingsModal();
    if (!document.getElementById('manifest-backdrop').classList.contains('hidden')) {
      closeManifest();
    }
  });
});
