/**
 * Draws the interface from appState.
 */

import { appState, activeGame } from './state.js?v=1.4';

export function escapeHtml(str) {
  return String(str ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

export function formatDate(unixSec) {
  if (!unixSec || unixSec <= 0) return 'Pending';
  return new Date(unixSec * 1000).toLocaleDateString('en-US', {
    month: 'short',
    day: 'numeric',
    year: 'numeric',
  });
}

export function showToast(msg, kind = 'ok') {
  const box = document.getElementById('toast-box');
  const textEl = document.getElementById('toast-text');
  if (!box || !textEl) return;
  const isError = kind === 'error';
  textEl.textContent = msg;
  document.getElementById('toast-icon-ok').classList.toggle('hidden', isError);
  document.getElementById('toast-icon-error').classList.toggle('hidden', !isError);
  box.classList.remove('opacity-0');
  clearTimeout(window.__toastTimer);
  // Long messages need longer to read, and an error more than a confirmation.
  const readMs = Math.min(9000, 1800 + String(msg).length * 45) + (isError ? 2000 : 0);
  window.__toastTimer = setTimeout(() => box.classList.add('opacity-0'), readMs);
}

/** "by Name", or nothing when Steam didn't tell us who made it (that needs an API key). */
function authorOf(mod) {
  const name = String(mod.author || '').trim();
  return !name || /^(Steam Creator|Creator \d+)$/.test(name) ? '' : name;
}

export function refreshIcons() {
  if (window.lucide && typeof window.lucide.createIcons === 'function') {
    window.lucide.createIcons();
  }
}

export function buildCardArtwork(item) {
  const id = escapeHtml(item.workshopId);
  const tag = escapeHtml((item.tag || 'Mod').toUpperCase());
  const h1 = Number(item.hue || 195);
  const h2 = (h1 + 42) % 360;
  const picture = item.preview_url
    ? `<img src="${escapeHtml(item.preview_url)}" alt="" loading="lazy" class="w-full h-full object-cover opacity-90" />`
    : `<svg viewBox="0 0 360 120" preserveAspectRatio="xMidYMid slice" aria-hidden="true" class="w-full h-full block" xmlns="http://www.w3.org/2000/svg">
        <defs>
          <linearGradient id="bg_${id}" x1="0%" y1="0%" x2="100%" y2="100%">
            <stop offset="0%" stop-color="hsl(${h1}, 48%, 17%)" />
            <stop offset="100%" stop-color="hsl(${h2}, 55%, 10%)" />
          </linearGradient>
        </defs>
        <rect width="360" height="120" fill="url(#bg_${id})" />
        <circle cx="300" cy="24" r="56" fill="hsl(${h1}, 75%, 56%)" fill-opacity="0.14" />
        <polygon points="40,120 110,45 180,120" fill="hsl(${h2}, 70%, 50%)" fill-opacity="0.09" />
      </svg>`;
  return `
    <div class="relative w-full h-28 bg-base overflow-hidden">
      ${picture}
      <div class="absolute inset-0 bg-gradient-to-t from-base/80 via-transparent to-black/30"></div>
      <span class="absolute top-2.5 left-2.5 px-2 py-0.5 rounded bg-base/80 border border-white/10 font-mono text-[11px] font-medium text-sky-300">${tag}</span>
      <span class="absolute bottom-2 right-2.5 font-mono text-[11px] text-white/75">ID ${id}</span>
    </div>
  `;
}

export function renderDaemonStatus() {
  const versionBadge = document.getElementById('daemon-version-badge');
  if (versionBadge) {
    versionBadge.textContent = appState.version ? `v${appState.version}` : '';
  }

  const steamcmdEl = document.getElementById('status-steamcmd');
  if (steamcmdEl) {
    if (appState.steamcmdBootstrapping) {
      steamcmdEl.className = 'text-sky-300 flex items-center gap-1.5 font-mono';
      steamcmdEl.innerHTML = `<span class="w-1.5 h-1.5 rounded-full bg-sky-400 animate-pulse"></span>Downloading...`;
    } else if (appState.steamcmdReady) {
      steamcmdEl.className = 'text-emerald-400 flex items-center gap-1.5 font-mono';
      steamcmdEl.innerHTML = `<span class="w-1.5 h-1.5 rounded-full bg-emerald-400"></span>Ready`;
    } else {
      steamcmdEl.className = 'text-amber-300 flex items-center gap-1.5 font-mono cursor-pointer hover:underline';
      steamcmdEl.innerHTML = `<span class="w-1.5 h-1.5 rounded-full bg-amber-400"></span>Install`;
    }
  }

  // Live Download Queue Pill in top bar
  const queuePill = document.getElementById('download-queue-pill');
  const queueText = document.getElementById('download-queue-text');
  if (queuePill && queueText) {
    let activeDl = 0;
    for (const g of appState.games || []) {
      for (const m of g.mods || []) {
        if (m.status === 'downloading' || appState.downloadingIds.has(m.workshopId)) {
          activeDl++;
        }
      }
    }
    if (activeDl > 0) {
      queueText.textContent = `Downloading ${activeDl} mod${activeDl === 1 ? '' : 's'}...`;
      queuePill.classList.remove('hidden');
      queuePill.classList.add('flex');
    } else {
      queuePill.classList.add('hidden');
      queuePill.classList.remove('flex');
    }
  }
}

export function renderSidebar() {
  const list = document.getElementById('sidebar-game-list');
  const countEl = document.getElementById('sidebar-game-count');
  countEl.textContent = appState.games.length;

  if (appState.games.length === 0) {
    list.innerHTML = `
      <div class="px-3 py-6 text-center text-xs text-slate-400">
        No games tracked yet.
      </div>
    `;
    return;
  }

  list.innerHTML = appState.games
    .map((g) => {
      const selected = g.appId === appState.selectedAppId;
      const outdatedCount = (g.mods || []).filter((m) => m.status === 'outdated').length;
      const thumbHtml = `
        <div class="w-10 h-6 rounded overflow-hidden border border-stroke shrink-0 bg-base flex items-center justify-center">
          ${
            g.headerImage
              ? `<img src="${escapeHtml(g.headerImage)}" alt="" loading="lazy" class="w-full h-full object-cover" onerror="this.classList.add('opacity-0')" />`
              : `<i data-lucide="gamepad-2" class="w-3.5 h-3.5 text-slate-400"></i>`
          }
        </div>
      `;
      return `
        <button type="button" data-select-game="${escapeHtml(g.appId)}" class="w-full text-left p-2 rounded-xl border transition flex items-center gap-2.5 ${
          selected
            ? 'bg-card border-sky-400/40 shadow-sm'
            : 'bg-transparent border-transparent hover:bg-card/60 hover:border-stroke'
        }">
          ${thumbHtml}
          <div class="min-w-0 flex-1">
            <div class="flex items-center justify-between gap-2">
              <span class="font-medium text-xs truncate ${selected ? 'text-slate-100' : 'text-slate-300'}">${escapeHtml(g.title)}</span>
              ${
                outdatedCount > 0
                  ? `<span class="font-mono tabular-nums text-[11px] px-1.5 py-0.2 rounded-full bg-amber-400/15 text-amber-300 border border-amber-400/25 shrink-0">${outdatedCount}</span>`
                  : `<span class="font-mono tabular-nums text-[11px] text-slate-400 shrink-0">${(g.mods || []).length}</span>`
              }
            </div>
            <div class="mt-0.5 flex items-center justify-between text-[11px] font-mono tabular-nums text-slate-400">
              <span>${escapeHtml(g.appId)}</span>
              <span>${escapeHtml(g.modeLabel || g.mode)}</span>
            </div>
          </div>
        </button>
      `;
    })
    .join('');
}

export function renderHeader() {
  const emptyWorkspace = document.getElementById('workspace-no-game');
  const activeWorkspace = document.getElementById('workspace-has-game');
  const game = activeGame();

  if (!game) {
    emptyWorkspace.classList.remove('hidden');
    activeWorkspace.classList.add('hidden');
    return;
  }

  emptyWorkspace.classList.add('hidden');
  activeWorkspace.classList.remove('hidden');

  const mods = game.mods || [];
  const outdatedCount = mods.filter((m) => m.status === 'outdated').length;

  const bannerBg = document.getElementById('header-banner-bg');
  if (bannerBg) {
    if (game.headerImage) {
      bannerBg.style.backgroundImage = `url('${game.headerImage.replace(/'/g, "\\'")}')`;
      bannerBg.classList.remove('opacity-0');
    } else {
      bannerBg.style.backgroundImage = 'none';
      bannerBg.classList.add('opacity-0');
    }
  }

  document.getElementById('header-title').textContent = game.title;
  document.getElementById('header-appid').textContent = `AppID: ${game.appId}`;
  document.getElementById('header-mode-pill').textContent = game.modeLabel || game.mode;
  const pathEl = document.getElementById('header-detect-path');
  const isMissing = game.installPathExists === false && !game.isManual;
  pathEl.textContent = isMissing
    ? `Folder not found: ${game.installPath} (your mod list is kept)`
    : game.detectPath;
  pathEl.classList.toggle('text-amber-300', isMissing);
  document.getElementById('tab-installed-badge').textContent = mods.length;

  const updateAllBtn = document.getElementById('btn-update-all');
  const updateAllLabel = document.getElementById('update-all-label');
  updateAllLabel.textContent = outdatedCount > 0 ? `Update All (${outdatedCount})` : 'Check for Updates';
  updateAllBtn.disabled = mods.length === 0;
}

export function renderInstalledTab() {
  const game = activeGame();
  if (!game) return;

  const tbody = document.getElementById('installed-mods-tbody');
  const emptyBox = document.getElementById('installed-empty');
  const query = (document.getElementById('installed-search-input').value || '').toLowerCase().trim();

  const rows = (game.mods || []).filter((m) => {
    const matchQuery =
      m.title.toLowerCase().includes(query) || m.workshopId.includes(query);
    if (!matchQuery) return false;
    if (appState.installedFilter === 'uptodate') return m.status === 'uptodate' && m.enabled !== false;
    if (appState.installedFilter === 'outdated') return m.status === 'outdated';
    if (appState.installedFilter === 'disabled') return m.enabled === false;
    return true;
  });

  if (rows.length === 0) {
    tbody.innerHTML = '';
    emptyBox.classList.remove('hidden');
    return;
  }

  emptyBox.classList.add('hidden');
  tbody.innerHTML = rows
    .map((m) => {
      const isEnabled = m.enabled !== false;
      let badge = '';
      if (m.status === 'downloading' || appState.downloadingIds.has(m.workshopId)) {
        badge = `<span class="whitespace-nowrap inline-flex items-center gap-1.5 px-2.5 py-0.5 rounded-full text-[11px] font-medium bg-sky-400/15 text-sky-300 border border-sky-400/30"><i data-lucide="loader-2" class="w-3 h-3 animate-spin"></i>Downloading...</span>`;
      } else if (!isEnabled) {
        badge = `<span class="whitespace-nowrap inline-flex items-center gap-1.5 px-2.5 py-0.5 rounded-full text-[11px] font-medium bg-slate-500/15 text-slate-400 border border-slate-500/30">Disabled</span>`;
      } else if (m.status === 'outdated') {
        badge = `<span class="whitespace-nowrap inline-flex items-center gap-1.5 px-2.5 py-0.5 rounded-full text-[11px] font-medium bg-amber-400/15 text-amber-300 border border-amber-400/30"><span class="w-1.5 h-1.5 rounded-full bg-amber-400"></span>Update Available</span>`;
      } else if (m.status === 'error') {
        badge = `<span class="whitespace-nowrap inline-flex items-center gap-1.5 px-2.5 py-0.5 rounded-full text-[11px] font-medium bg-rose-500/15 text-rose-300 border border-rose-400/30"><span class="w-1.5 h-1.5 rounded-full bg-rose-400"></span>Needs Attention</span>`;
      } else {
        badge = `<span class="whitespace-nowrap inline-flex items-center gap-1.5 px-2.5 py-0.5 rounded-full text-[11px] font-medium bg-emerald-400/15 text-emerald-300 border border-emerald-400/30"><span class="w-1.5 h-1.5 rounded-full bg-emerald-400"></span>Up to Date</span>`;
      }

      const errorBanner =
        m.status === 'error' && m.errorMessage
          ? `<div class="mt-1 text-[11px] text-rose-300/90 leading-snug">${escapeHtml(m.errorMessage)}</div>`
          : '';

      return `
        <tr class="hover:bg-card/60 transition ${isEnabled ? '' : 'opacity-65'}">
          <td class="py-3 pl-4 pr-2">
            <button type="button" role="switch" aria-checked="${isEnabled ? 'true' : 'false'}" aria-label="${isEnabled ? 'Disable' : 'Enable'} ${escapeHtml(m.title)}" data-toggle-mod-enabled="${escapeHtml(m.workshopId)}" data-next-enabled="${isEnabled ? '0' : '1'}" title="${isEnabled ? 'Disable mod (keeps cache)' : 'Enable mod'}" class="w-9 h-5 rounded-full p-0.5 flex items-center transition ${
              isEnabled ? 'bg-sky-400 justify-end' : 'bg-card border border-stroke justify-start'
            }">
              <span class="w-4 h-4 rounded-full ${isEnabled ? 'bg-slate-950' : 'bg-slate-400'} block"></span>
            </button>
          </td>
          <td class="py-3 px-3">
            <div class="font-medium text-slate-100">${escapeHtml(m.title)}</div>
            <div class="text-xs text-slate-400">${authorOf(m) ? `by ${escapeHtml(authorOf(m))} • ` : ''}<span class="font-mono tabular-nums">${escapeHtml(m.size)}</span></div>
            ${errorBanner}
          </td>
          <td class="py-3 px-3 font-mono tabular-nums text-xs text-slate-300">${escapeHtml(m.workshopId)}</td>
          <td class="py-3 px-3 hidden lg:table-cell font-mono tabular-nums text-xs whitespace-nowrap">
            <span class="text-slate-400">${escapeHtml(formatDate(m.localTs))}</span>
            <span class="text-slate-400 mx-1">vs</span>
            <span class="${m.status === 'outdated' ? 'text-amber-300' : 'text-emerald-400'}">${escapeHtml(formatDate(m.steamTs))}</span>
          </td>
          <td class="py-3 px-3">${badge}</td>
          <td class="py-3 pl-3 pr-4 text-right">
            <div class="inline-flex items-center gap-1.5">
              ${
                m.status === 'outdated' || m.status === 'error'
                  ? `<button type="button" data-update-mod="${escapeHtml(m.workshopId)}" class="px-2.5 py-1 rounded-md bg-amber-400/15 hover:bg-amber-400/25 text-amber-300 border border-amber-400/30 text-xs font-medium transition">${m.status === 'error' ? 'Retry' : 'Update'}</button>`
                  : ''
              }
              <button type="button" data-open-steam-mod="${escapeHtml(m.workshopId)}" title="Open Steam Workshop page" aria-label="Open ${escapeHtml(m.title)} on Steam" class="p-1.5 rounded-md bg-card hover:bg-hover text-slate-300 hover:text-sky-300 border border-stroke transition">
                <i data-lucide="external-link" class="w-3.5 h-3.5"></i>
              </button>
              <button type="button" data-open-folder="${escapeHtml(m.workshopId)}" aria-label="Open the folder of ${escapeHtml(m.title)}" class="px-2.5 py-1 rounded-md bg-card hover:bg-hover text-slate-200 border border-stroke text-xs transition">Folder</button>
              <button type="button" data-unsub-mod="${escapeHtml(m.workshopId)}" aria-label="Remove ${escapeHtml(m.title)}" class="min-w-[4.25rem] px-2.5 py-1 rounded-md border text-xs transition ${
                appState.confirmRemove === m.workshopId
                  ? 'bg-rose-500/25 text-rose-200 border-rose-400/40'
                  : 'bg-card hover:bg-rose-500/20 text-slate-300 hover:text-rose-300 border-stroke'
              }">${appState.confirmRemove === m.workshopId ? 'Sure?' : 'Remove'}</button>
            </div>
          </td>
        </tr>
      `;
    })
    .join('');
}

export function renderBrowseTab() {
  const game = activeGame();
  if (!game) return;

  document.getElementById('browse-game-label').textContent = game.title;

  const keyBanner = document.getElementById('browse-apikey-banner');
  if (keyBanner) {
    keyBanner.classList.toggle('hidden', appState.apiKeyConfigured);
  }

  const items = appState.catalogByApp[game.appId] || [];
  const total = appState.browseTotalByApp[game.appId] ?? items.length;
  const totalPages = appState.browseTotalPagesByApp[game.appId] ?? 1;
  const groups = appState.browseTagGroupsByApp[game.appId] || [];

  const controlsBar = document.getElementById('browse-controls-bar');
  if (controlsBar) {
    controlsBar.classList.toggle('hidden', !appState.apiKeyConfigured && items.length <= 6);
  }

  const totalEl = document.getElementById('browse-total-label');
  if (totalEl) {
    totalEl.textContent = appState.apiKeyConfigured
      ? `${Number(total).toLocaleString()} matching items`
      : items.length > 0
      ? `${items.length} starter picks`
      : '';
  }

  // Active Include/Exclude Filter Chips
  const chipsEl = document.getElementById('browse-active-filters');
  if (chipsEl) {
    const req = appState.browseRequiredTags || [];
    const exc = appState.browseExcludedTags || [];
    if (req.length === 0 && exc.length === 0) {
      chipsEl.classList.add('hidden');
      chipsEl.innerHTML = '';
    } else {
      chipsEl.classList.remove('hidden');
      const reqHtml = req
        .map(
          (t) => `
            <button type="button" data-remove-req-tag="${escapeHtml(t)}" class="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md bg-sky-400/15 text-sky-300 border border-sky-400/35 text-xs font-medium hover:bg-sky-400/25 transition">
              <i data-lucide="plus" class="w-3 h-3"></i>
              <span>${escapeHtml(t)}</span>
              <i data-lucide="x" class="w-3 h-3 opacity-75"></i>
            </button>
          `
        )
        .join('');
      const excHtml = exc
        .map(
          (t) => `
            <button type="button" data-remove-exc-tag="${escapeHtml(t)}" class="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md bg-rose-500/15 text-rose-300 border border-rose-400/35 text-xs font-medium hover:bg-rose-500/25 transition">
              <i data-lucide="minus" class="w-3 h-3"></i>
              <span>${escapeHtml(t)}</span>
              <i data-lucide="x" class="w-3 h-3 opacity-75"></i>
            </button>
          `
        )
        .join('');
      chipsEl.innerHTML =
        reqHtml +
        excHtml +
        `<button type="button" id="btn-clear-browse-filters" class="px-2.5 py-1 rounded-md text-xs text-slate-300 hover:text-slate-100 underline underline-offset-2">Clear filters</button>`;
    }
  }

  // Grouped Steam Facet Sidebar (+ Include / - Exclude)
  const sidebar = document.getElementById('browse-facet-sidebar');
  if (sidebar) {
    const showSidebar = appState.apiKeyConfigured && groups.length > 0;
    sidebar.classList.toggle('hidden', !showSidebar);
    if (showSidebar) {
      const reqSet = new Set(appState.browseRequiredTags || []);
      const excSet = new Set(appState.browseExcludedTags || []);
      sidebar.innerHTML = groups
        .map((grp) => {
          const rowsHtml = (grp.tags || [])
            .map((t) => {
              const name = t.name;
              const label = t.display_name || t.name;
              const isReq = reqSet.has(name);
              const isExc = excSet.has(name);
              return `
                <div class="flex items-center gap-1.5 py-0.5 text-xs">
                  <button type="button" data-facet-include="${escapeHtml(name)}" title="Include ${escapeHtml(label)}" class="w-5 h-5 rounded flex items-center justify-center border transition shrink-0 ${
                    isReq
                      ? 'bg-sky-400 text-slate-950 border-sky-400'
                      : 'bg-base text-slate-400 hover:text-sky-300 border-stroke'
                  }">
                    <i data-lucide="plus" class="w-3 h-3"></i>
                  </button>
                  <button type="button" data-facet-exclude="${escapeHtml(name)}" title="Exclude ${escapeHtml(label)}" class="w-5 h-5 rounded flex items-center justify-center border transition shrink-0 ${
                    isExc
                      ? 'bg-rose-500 text-white border-rose-500'
                      : 'bg-base text-slate-400 hover:text-rose-300 border-stroke'
                  }">
                    <i data-lucide="minus" class="w-3 h-3"></i>
                  </button>
                  <button type="button" data-facet-include="${escapeHtml(name)}" class="truncate text-left flex-1 ${
                    isReq
                      ? 'text-sky-300 font-medium'
                      : isExc
                      ? 'text-rose-300 line-through'
                      : 'text-slate-300 hover:text-slate-100'
                  }">${escapeHtml(label)}</button>
                </div>
              `;
            })
            .join('');
          return `
            <div class="space-y-1.5">
              <div class="text-[11px] font-semibold uppercase tracking-wider text-sky-300/90">${escapeHtml(grp.name)}</div>
              <div class="space-y-0.5">${rowsHtml}</div>
            </div>
          `;
        })
        .join('');
    }
  }

  // Pagination Bar
  const pagination = document.getElementById('browse-pagination');
  if (pagination) {
    const showPages = appState.apiKeyConfigured && totalPages > 1;
    pagination.classList.toggle('hidden', !showPages);
    if (showPages) {
      document.getElementById('browse-page-label').textContent = `Page ${appState.browsePage} of ${Number(totalPages).toLocaleString()}`;
      document.getElementById('btn-browse-prev').disabled = appState.browsePage <= 1 || appState.browseLoading;
      document.getElementById('btn-browse-next').disabled = appState.browsePage >= totalPages || appState.browseLoading;
    }
  }

  const grid = document.getElementById('browse-cards-grid');
  if (appState.browseLoading) {
    grid.innerHTML = Array.from({ length: 6 })
      .map(
        () => `
          <div class="bg-panel border border-stroke rounded-xl overflow-hidden animate-pulse">
            <div class="h-28 bg-card"></div>
            <div class="p-4 space-y-2.5">
              <div class="h-4 bg-card rounded w-3/4"></div>
              <div class="h-3 bg-card rounded w-1/2"></div>
              <div class="h-3 bg-card rounded w-full"></div>
            </div>
            <div class="px-4 py-3 bg-base/40 border-t border-stroke flex justify-between items-center">
              <div class="h-3 bg-card rounded w-20"></div>
              <div class="h-7 bg-card rounded-lg w-24"></div>
            </div>
          </div>
        `
      )
      .join('');
  } else if (items.length === 0) {
    grid.innerHTML = `
      <div class="col-span-full bg-panel border border-stroke rounded-xl py-10 px-6 text-center text-xs text-slate-400 space-y-2">
        <div>Click <span class="text-sky-300 font-medium">Open Steam Workshop</span> above to browse all mods and collections for ${escapeHtml(game.title)}.</div>
        <div class="text-slate-400">Or paste any Workshop URL / Collection ID directly in the <span class="text-slate-200">Installed Mods</span> tab.</div>
      </div>
    `;
  } else {
    grid.innerHTML = items
      .map((item) => {
        const modEntry = (game.mods || []).find((m) => m.workshopId === item.workshopId);
        const isSubscribed = Boolean(modEntry);
        const isDownloading =
          appState.downloadingIds.has(item.workshopId) ||
          (modEntry && modEntry.status === 'downloading');

        let btnHtml = '';
        if (isDownloading) {
          btnHtml = `
            <button type="button" disabled class="px-3 py-1.5 rounded-lg bg-sky-400/20 border border-sky-400/40 text-sky-300 text-xs font-medium flex items-center gap-1.5">
              <i data-lucide="loader-2" class="w-3.5 h-3.5 animate-spin"></i>
              <span>Downloading...</span>
            </button>
          `;
        } else if (isSubscribed) {
          const asking = appState.confirmRemove === item.workshopId;
          btnHtml = `
            <button type="button" data-toggle-sub="${escapeHtml(item.workshopId)}" title="Remove this mod" class="px-3 py-1.5 rounded-lg border text-xs font-semibold flex items-center gap-1.5 transition ${
              asking
                ? 'bg-rose-500/25 border-rose-400/40 text-rose-200'
                : 'bg-emerald-400/15 border-emerald-400/35 text-emerald-300 hover:bg-rose-500/20 hover:border-rose-400/40 hover:text-rose-300'
            }">
              <i data-lucide="${asking ? 'trash-2' : 'check'}" class="w-3.5 h-3.5"></i>
              <span>${asking ? 'Remove it?' : 'Subscribed'}</span>
            </button>
          `;
        } else {
          btnHtml = `
            <button type="button" data-toggle-sub="${escapeHtml(item.workshopId)}" class="px-3 py-1.5 rounded-lg bg-sky-400 hover:bg-sky-300 text-slate-950 text-xs font-semibold flex items-center gap-1 transition">
              <i data-lucide="plus" class="w-3.5 h-3.5"></i>
              <span>Subscribe</span>
            </button>
          `;
        }

        return `
          <article class="bg-panel border border-stroke hover:border-sky-400/30 rounded-xl overflow-hidden flex flex-col justify-between transition">
            <div>
              <button type="button" data-open-mod-detail="${escapeHtml(item.workshopId)}" class="w-full text-left block border-b border-stroke">${buildCardArtwork(item)}</button>
              <div class="p-4 space-y-2">
                <div class="flex items-start justify-between gap-2">
                  <button type="button" data-open-mod-detail="${escapeHtml(item.workshopId)}" class="text-left text-sm font-semibold text-slate-100 hover:text-sky-300 leading-snug transition">${escapeHtml(item.title)}</button>
                  <span class="font-mono tabular-nums text-[11px] px-1.5 py-0.5 rounded bg-card text-slate-300 border border-stroke shrink-0">${escapeHtml(item.size)}</span>
                </div>
                <div class="flex items-center justify-between text-xs text-slate-400">
                  <span>${authorOf(item) ? `by <span class="text-slate-300">${escapeHtml(authorOf(item))}</span>` : ''}</span>
                  ${item.rating ? `<span class="font-mono tabular-nums text-amber-400 inline-flex items-center gap-1"><i data-lucide="star" class="w-3 h-3 fill-amber-400"></i>${escapeHtml(item.rating)}</span>` : ''}
                </div>
                <p class="text-xs text-slate-400 line-clamp-2 leading-relaxed">${escapeHtml(item.desc || item.description)}</p>
              </div>
            </div>
            <div class="px-4 py-3 bg-base/40 border-t border-stroke flex items-center justify-between gap-2">
              <span class="font-mono tabular-nums text-xs text-slate-400">Upd: ${escapeHtml(formatDate(item.updated || item.time_updated))}</span>
              ${btnHtml}
            </div>
          </article>
        `;
      })
      .join('');
  }
}

export function renderRulesTab() {
  const game = activeGame();
  if (!game) return;

  document.getElementById('rules-game-title').textContent = game.title;
  document.getElementById('rules-cache-dir').textContent = appState.config.cache_dir || './cache';

  // Show unsaved edits if there are any: this tab is redrawn whenever a download changes state.
  const draft = appState.ruleDraft && appState.ruleDraft.appId === game.appId ? appState.ruleDraft : null;
  const mode = draft?.mode ?? game.mode;
  const targetPath = draft?.targetPath ?? game.targetPath ?? '';
  const pathInput = document.getElementById('rule-target-path-input');
  if (pathInput.value !== targetPath) pathInput.value = targetPath;

  const pathStatus = document.getElementById('rule-path-status');
  if (pathStatus) {
    if (targetPath !== game.targetPath || mode !== game.mode) {
      pathStatus.className = 'text-xs font-mono text-sky-300';
      pathStatus.textContent = 'Not saved yet';
    } else if (game.targetPathExists) {
      pathStatus.className = 'text-xs font-mono text-emerald-400';
      pathStatus.textContent = 'Folder exists';
    } else {
      pathStatus.className = 'text-xs font-mono text-amber-300';
      pathStatus.textContent = 'Will be created on deploy';
    }
  }

  document.querySelectorAll('.rule-card').forEach((card) => {
    const isMatch = card.dataset.ruleMode === mode;
    card.setAttribute('aria-pressed', String(isMatch));
    // The mode name and icon light up with the card, not just its border
    for (const el of card.firstElementChild.children) {
      el.classList.toggle('text-sky-300', isMatch);
      el.classList.toggle('text-slate-400', !isMatch);
      el.classList.remove('text-sky-400');
    }
    card.className = isMatch
      ? 'rule-card text-left p-4 rounded-xl border border-sky-400 bg-card transition space-y-1.5'
      : 'rule-card text-left p-4 rounded-xl border border-stroke bg-base/60 hover:bg-card transition space-y-1.5';
  });
}

export function renderConsole() {
  document.getElementById('console-count-badge').textContent = appState.logs.length;
  const stream = document.getElementById('console-log-stream');
  stream.innerHTML = appState.logs
    .map((l) => {
      const color =
        {
          DAEMON: 'text-slate-400',
          SCAN: 'text-indigo-400',
          API: 'text-sky-400',
          DIFF: 'text-amber-300',
          STEAMCMD: 'text-emerald-400',
          READY: 'text-emerald-400',
        }[l.tag] || 'text-sky-300';
      return `<div><span class="text-slate-500">[${escapeHtml(l.time)}]</span> <span class="${color} font-semibold">[${escapeHtml(l.tag)}]</span> <span>${escapeHtml(l.text)}</span></div>`;
    })
    .join('');
  stream.scrollTop = stream.scrollHeight;
}

export function renderManifestJson() {
  const output = document.getElementById('manifest-json-output');
  if (!output) return;
  if (appState.manifestRaw) {
    output.textContent = JSON.stringify(appState.manifestRaw, null, 2);
  }
}

const FOCUS_KEYS = [
  'data-select-game', 'data-toggle-mod-enabled', 'data-update-mod', 'data-open-steam-mod',
  'data-open-folder', 'data-unsub-mod', 'data-toggle-sub', 'data-open-mod-detail',
  'data-facet-include', 'data-facet-exclude',
];

/** Redrawing a list throws away the focused button. Find its replacement so Tab keeps its place. */
function keepingFocus(draw) {
  const el = document.activeElement;
  const key = el && FOCUS_KEYS.find((k) => el.hasAttribute(k));
  const selector = key && `[${key}="${CSS.escape(el.getAttribute(key))}"]`;
  draw();
  if (selector && !document.contains(el)) {
    document.querySelector(selector)?.focus({ preventScroll: true });
  }
}

export function renderAll() {
  keepingFocus(() => {
    renderDaemonStatus();
    renderSidebar();
    renderHeader();
    if (activeGame()) {
      renderInstalledTab();
      renderBrowseTab();
      renderRulesTab();
    }
    renderConsole();
    refreshIcons();
  });
}
