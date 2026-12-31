/**
 * DOM rendering module faithfully matching mockup/index.html design & structure.
 */

import { appState, activeGame } from './state.js';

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

export function showToast(msg) {
  const box = document.getElementById('toast-box');
  const textEl = document.getElementById('toast-text');
  if (!box || !textEl) return;
  textEl.textContent = msg;
  box.classList.remove('translate-y-6', 'opacity-0');
  clearTimeout(window.__toastTimer);
  window.__toastTimer = setTimeout(() => {
    box.classList.add('translate-y-6', 'opacity-0');
  }, 2800);
}

export function refreshIcons() {
  if (window.lucide && typeof window.lucide.createIcons === 'function') {
    window.lucide.createIcons();
  }
}

export function buildCardArtwork(item) {
  if (item.preview_url) {
    const safeUrl = escapeHtml(item.preview_url);
    const safeTag = escapeHtml((item.tag || 'MOD').toUpperCase());
    const safeId = escapeHtml(item.workshopId);
    return `
      <div class="relative w-full h-28 bg-base overflow-hidden">
        <img src="${safeUrl}" alt="" loading="lazy" class="w-full h-full object-cover opacity-90" />
        <div class="absolute inset-0 bg-gradient-to-t from-base/80 via-transparent to-black/30"></div>
        <span class="absolute top-2.5 left-2.5 px-2 py-0.5 rounded bg-base/80 border border-white/10 font-mono text-[9px] font-semibold text-sky-300">${safeTag}</span>
        <span class="absolute bottom-2 right-2.5 font-mono text-[9px] text-white/60">ID ${safeId}</span>
      </div>
    `;
  }

  const h1 = Number(item.hue || 195);
  const h2 = (h1 + 42) % 360;
  const safeId = escapeHtml(item.workshopId);
  const safeTag = escapeHtml((item.tag || 'MOD').toUpperCase());
  return `
    <svg viewBox="0 0 360 120" class="w-full h-28 block" xmlns="http://www.w3.org/2000/svg">
      <defs>
        <linearGradient id="bg_${safeId}" x1="0%" y1="0%" x2="100%" y2="100%">
          <stop offset="0%" stop-color="hsl(${h1}, 48%, 17%)" />
          <stop offset="100%" stop-color="hsl(${h2}, 55%, 10%)" />
        </linearGradient>
        <pattern id="grid_${safeId}" width="24" height="24" patternUnits="userSpaceOnUse">
          <path d="M 24 0 L 0 0 0 24" fill="none" stroke="rgba(255,255,255,0.045)" stroke-width="1" />
        </pattern>
      </defs>
      <rect width="360" height="120" fill="url(#bg_${safeId})" />
      <rect width="360" height="120" fill="url(#grid_${safeId})" />
      <circle cx="300" cy="24" r="56" fill="hsl(${h1}, 75%, 56%)" fill-opacity="0.14" />
      <polygon points="40,120 110,45 180,120" fill="hsl(${h2}, 70%, 50%)" fill-opacity="0.09" />
      <rect x="14" y="14" width="96" height="20" rx="5" fill="rgba(11,14,20,0.72)" stroke="rgba(255,255,255,0.12)" />
      <text x="62" y="27" text-anchor="middle" fill="hsl(${h1}, 85%, 76%)" font-family="JetBrains Mono, monospace" font-size="9" font-weight="600">${safeTag}</text>
      <text x="346" y="106" text-anchor="end" fill="rgba(255,255,255,0.32)" font-family="JetBrains Mono, monospace" font-size="9">ID ${safeId}</text>
    </svg>
  `;
}

export function renderDaemonStatus() {
  const versionBadge = document.getElementById('daemon-version-badge');
  if (versionBadge) {
    versionBadge.textContent = `v${appState.version} Local Daemon`;
  }

  const steamcmdEl = document.getElementById('status-steamcmd');
  if (steamcmdEl) {
    if (appState.steamcmdBootstrapping) {
      steamcmdEl.className = 'text-sky-300 flex items-center gap-1.5';
      steamcmdEl.innerHTML = `<span class="w-1.5 h-1.5 rounded-full bg-sky-400 animate-pulse"></span>Bootstrapping...`;
    } else if (appState.steamcmdReady) {
      steamcmdEl.className = 'text-emerald-400 flex items-center gap-1.5';
      steamcmdEl.innerHTML = `<span class="w-1.5 h-1.5 rounded-full bg-emerald-400"></span>Ready (Anonymous)`;
    } else {
      steamcmdEl.className = 'text-amber-300 flex items-center gap-1.5 cursor-pointer hover:underline';
      steamcmdEl.innerHTML = `<span class="w-1.5 h-1.5 rounded-full bg-amber-400"></span>Auto-Download`;
    }
  }

  const webapiEl = document.getElementById('status-webapi');
  const browseBadge = document.getElementById('tab-browse-badge');
  if (webapiEl) {
    if (appState.apiKeyConfigured) {
      webapiEl.className = 'text-emerald-400 flex items-center gap-1.5';
      webapiEl.innerHTML = `<span class="w-1.5 h-1.5 rounded-full bg-emerald-400"></span>Online (API Key)`;
      if (browseBadge) browseBadge.textContent = 'QueryFiles API';
    } else {
      webapiEl.className = 'text-emerald-400 flex items-center gap-1.5';
      webapiEl.innerHTML = `<span class="w-1.5 h-1.5 rounded-full bg-emerald-400"></span>Online`;
      if (browseBadge) browseBadge.textContent = 'Live API';
    }
  }
}

export function renderSidebar() {
  const list = document.getElementById('sidebar-game-list');
  const countEl = document.getElementById('sidebar-game-count');
  countEl.textContent = appState.games.length;

  if (appState.games.length === 0) {
    list.innerHTML = `
      <div class="p-3 rounded-xl border border-dashed border-stroke text-center text-[11px] text-slate-400 space-y-1.5">
        <div>No local games registered yet.</div>
        <div class="text-slate-500">Click <span class="text-sky-300">Scan Drives</span> or <span class="text-sky-300">Register Custom Path</span> below.</div>
      </div>
    `;
    return;
  }

  list.innerHTML = appState.games
    .map((g) => {
      const selected = g.appId === appState.selectedAppId;
      const outdatedCount = (g.mods || []).filter((m) => m.status === 'outdated').length;
      return `
        <button type="button" data-select-game="${escapeHtml(g.appId)}" class="w-full text-left p-2.5 rounded-xl border transition ${
          selected
            ? 'bg-card border-sky-400/40 shadow-sm'
            : 'bg-transparent border-transparent hover:bg-card/60 hover:border-stroke'
        }">
          <div class="flex items-center justify-between gap-2">
            <span class="font-medium text-xs truncate ${selected ? 'text-slate-100' : 'text-slate-300'}">${escapeHtml(g.title)}</span>
            ${
              outdatedCount > 0
                ? `<span class="font-mono text-[10px] px-1.5 py-0.2 rounded-full bg-amber-400/15 text-amber-300 border border-amber-400/25 shrink-0">${outdatedCount} upd</span>`
                : `<span class="font-mono text-[10px] text-slate-400 shrink-0">${(g.mods || []).length}</span>`
            }
          </div>
          <div class="mt-1.5 flex items-center justify-between text-[10px] font-mono">
            <span class="px-1.5 py-0.2 rounded bg-base text-sky-300 border border-stroke">${escapeHtml(g.appId)}</span>
            <span class="text-slate-400">${escapeHtml(g.modeLabel || g.mode)}</span>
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

  document.getElementById('header-title').textContent = game.title;
  document.getElementById('header-appid').textContent = `AppID: ${game.appId}`;
  document.getElementById('header-mode-pill').textContent = `Mode: ${game.modeLabel || game.mode}`;
  document.getElementById('header-detect-path').textContent = game.detectPath;
  document.getElementById('tab-installed-badge').textContent = mods.length;

  const updateAllBtn = document.getElementById('btn-update-all');
  const updateAllLabel = document.getElementById('update-all-label');
  updateAllLabel.textContent = outdatedCount > 0 ? `Update All (${outdatedCount})` : 'Check & Update All';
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
    if (appState.installedFilter === 'uptodate') return m.status === 'uptodate';
    if (appState.installedFilter === 'outdated') return m.status === 'outdated';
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
      let badge = '';
      if (m.status === 'downloading' || appState.downloadingIds.has(m.workshopId)) {
        badge = `<span class="inline-flex items-center gap-1.5 px-2.5 py-0.5 rounded-full text-[11px] font-medium bg-sky-400/15 text-sky-300 border border-sky-400/30"><i data-lucide="loader-2" class="w-3 h-3 animate-spin"></i>Downloading...</span>`;
      } else if (m.status === 'outdated') {
        badge = `<span class="inline-flex items-center gap-1.5 px-2.5 py-0.5 rounded-full text-[11px] font-medium bg-amber-400/15 text-amber-300 border border-amber-400/30"><span class="w-1.5 h-1.5 rounded-full bg-amber-400"></span>Update Available</span>`;
      } else if (m.status === 'error') {
        badge = `<span class="inline-flex items-center gap-1.5 px-2.5 py-0.5 rounded-full text-[11px] font-medium bg-rose-500/15 text-rose-300 border border-rose-400/30"><span class="w-1.5 h-1.5 rounded-full bg-rose-400"></span>SteamCMD Error</span>`;
      } else {
        badge = `<span class="inline-flex items-center gap-1.5 px-2.5 py-0.5 rounded-full text-[11px] font-medium bg-emerald-400/15 text-emerald-300 border border-emerald-400/30"><span class="w-1.5 h-1.5 rounded-full bg-emerald-400"></span>Up to Date</span>`;
      }

      return `
        <tr class="hover:bg-card/60 transition">
          <td class="py-3 pl-4 pr-3">
            <div class="font-medium text-slate-100">${escapeHtml(m.title)}</div>
            <div class="text-[11px] text-slate-400">by ${escapeHtml(m.author)} • <span class="font-mono">${escapeHtml(m.size)}</span></div>
          </td>
          <td class="py-3 px-3 font-mono text-[11px] text-slate-300">${escapeHtml(m.workshopId)}</td>
          <td class="py-3 px-3 hidden lg:table-cell font-mono text-[11px]">
            <span class="text-slate-400">${escapeHtml(formatDate(m.localTs))}</span>
            <span class="text-slate-600 mx-1">vs</span>
            <span class="${m.status === 'outdated' ? 'text-amber-300' : 'text-emerald-400'}">${escapeHtml(formatDate(m.steamTs))}</span>
          </td>
          <td class="py-3 px-3">${badge}</td>
          <td class="py-3 pl-3 pr-4 text-right">
            <div class="inline-flex items-center gap-1.5">
              ${
                m.status === 'outdated' || m.status === 'error'
                  ? `<button type="button" data-update-mod="${escapeHtml(m.workshopId)}" class="px-2.5 py-1 rounded-md bg-amber-400/15 hover:bg-amber-400/25 text-amber-300 border border-amber-400/30 text-[11px] font-medium transition">${m.status === 'error' ? 'Retry' : 'Update Now'}</button>`
                  : ''
              }
              <button type="button" data-open-folder="${escapeHtml(m.workshopId)}" class="px-2.5 py-1 rounded-md bg-card hover:bg-hover text-slate-300 border border-stroke text-[11px] transition">Open Folder</button>
              <button type="button" data-unsub-mod="${escapeHtml(m.workshopId)}" class="px-2.5 py-1 rounded-md bg-card hover:bg-rose-500/20 text-slate-400 hover:text-rose-300 border border-stroke text-[11px] transition">Unsubscribe</button>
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
  const tags = appState.catalogTagsByApp[game.appId] || ['All'];

  const tagsContainer = document.getElementById('browse-tags-container');
  tagsContainer.innerHTML = tags
    .map((t) => {
      const active = appState.browseTag === t;
      return `<button type="button" data-browse-tag="${escapeHtml(t)}" class="px-2.5 py-1 rounded-md text-xs font-medium border transition ${
        active
          ? 'bg-sky-400/15 text-sky-300 border-sky-400/35'
          : 'bg-panel text-slate-400 hover:text-slate-200 border-stroke'
      }">${escapeHtml(t)}</button>`;
    })
    .join('');

  const grid = document.getElementById('browse-cards-grid');
  if (appState.browseLoading) {
    grid.innerHTML = `
      <div class="col-span-full bg-panel border border-stroke rounded-xl py-12 flex items-center justify-center gap-2 text-xs text-slate-400">
        <i data-lucide="loader-2" class="w-4 h-4 animate-spin text-sky-400"></i>
        <span>Querying Steam Workshop catalog for ${escapeHtml(game.title)}...</span>
      </div>
    `;
  } else if (items.length === 0) {
    grid.innerHTML = `
      <div class="col-span-full bg-panel border border-stroke rounded-xl py-12 px-6 text-center text-xs text-slate-400 space-y-2">
        <div>No Workshop items returned for this query.</div>
        <div class="text-slate-500">Tip: Configure a Steam Web API key in <span class="text-sky-300">Settings</span> for full catalog search, paste a Workshop ID above, or switch to <span class="text-sky-300">WebView + Userscript Overlay</span>.</div>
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
          btnHtml = `
            <button type="button" data-toggle-sub="${escapeHtml(item.workshopId)}" class="px-3 py-1.5 rounded-lg bg-emerald-400/15 hover:bg-rose-500/20 border border-emerald-400/35 hover:border-rose-400/40 text-emerald-300 hover:text-rose-300 text-xs font-semibold flex items-center gap-1.5 transition">
              <span>✓ Subscribed</span>
            </button>
          `;
        } else {
          btnHtml = `
            <button type="button" data-toggle-sub="${escapeHtml(item.workshopId)}" class="px-3 py-1.5 rounded-lg bg-sky-400 hover:bg-sky-300 text-slate-950 text-xs font-semibold flex items-center gap-1 transition">
              <span>+ Subscribe</span>
            </button>
          `;
        }

        return `
          <article class="bg-panel border border-stroke hover:border-sky-400/30 rounded-xl overflow-hidden flex flex-col justify-between transition">
            <div>
              <div class="border-b border-stroke">${buildCardArtwork(item)}</div>
              <div class="p-4 space-y-2">
                <div class="flex items-start justify-between gap-2">
                  <h3 class="text-sm font-semibold text-slate-100 leading-snug">${escapeHtml(item.title)}</h3>
                  <span class="font-mono text-[10px] px-1.5 py-0.5 rounded bg-card text-slate-300 border border-stroke shrink-0">${escapeHtml(item.size)}</span>
                </div>
                <div class="flex items-center justify-between text-[11px] text-slate-400">
                  <span>by <span class="text-slate-300">${escapeHtml(item.author)}</span></span>
                  <span class="font-mono text-amber-400">★ ${escapeHtml(item.rating || '4.9')}</span>
                </div>
                <p class="text-xs text-slate-400 line-clamp-2 leading-relaxed">${escapeHtml(item.desc || item.description)}</p>
              </div>
            </div>
            <div class="px-4 py-3 bg-base/40 border-t border-stroke flex items-center justify-between gap-2">
              <span class="font-mono text-[11px] text-slate-500">Upd: ${escapeHtml(formatDate(item.updated || item.time_updated))}</span>
              ${btnHtml}
            </div>
          </article>
        `;
      })
      .join('');
  }

  renderWebviewOverlay(items);
}

export function renderWebviewOverlay(items) {
  const game = activeGame();
  if (!game) return;

  const hookEndpointEl = document.getElementById('webview-api-endpoint');
  if (hookEndpointEl) {
    hookEndpointEl.textContent = appState.apiBaseUrl.replace(/^https?:\/\//, '');
  }

  const defaultWorkshopUrl = `https://steamcommunity.com/app/${game.appId}/workshop/`;
  const urlInput = document.getElementById('webview-url-input');
  if (urlInput && (!urlInput.value || urlInput.dataset.appId !== game.appId)) {
    urlInput.value = defaultWorkshopUrl;
    urlInput.dataset.appId = game.appId;
  }

  const selector = document.getElementById('webview-item-selector');
  const canvas = document.getElementById('webview-steam-canvas');

  if (!items || items.length === 0) {
    selector.innerHTML = `<option value="">Steam Workshop Home (${escapeHtml(game.appId)})</option>`;
    canvas.innerHTML = `
      <div class="max-w-3xl mx-auto space-y-4 text-center py-6">
        <div class="text-sm font-semibold text-white">Browse ${escapeHtml(game.title)} on Steam Community Workshop</div>
        <p class="text-xs text-[#8f98a0] max-w-xl mx-auto">
          Click <span class="text-sky-300 font-semibold">Open Live Steam Workshop Window</span> above to open Valve's full Workshop site in a dedicated Edge WebView2 window with LocalWorkshop's Userscript bridge automatically injected into every <code>+ Subscribe</code> and collection <code>Subscribe to all</code> button.
        </p>
      </div>
    `;
    return;
  }

  const prevVal = selector.value;
  selector.innerHTML = items
    .map((i) => `<option value="${escapeHtml(i.workshopId)}">${escapeHtml(i.title)}</option>`)
    .join('');
  if (items.some((i) => i.workshopId === prevVal)) {
    selector.value = prevVal;
  }

  const currentItem = items.find((i) => i.workshopId === selector.value) || items[0];
  const modEntry = (game.mods || []).find((m) => m.workshopId === currentItem.workshopId);
  const isSub = Boolean(modEntry);
  const isDl =
    appState.downloadingIds.has(currentItem.workshopId) ||
    (modEntry && modEntry.status === 'downloading');

  canvas.innerHTML = `
    <div class="max-w-3xl mx-auto space-y-4">
      <div class="text-xs text-[#8f98a0] flex items-center justify-between gap-2 flex-wrap">
        <div class="flex items-center gap-2">
          <span>${escapeHtml(game.title)}</span> <span>&gt;</span> <span>Workshop</span> <span>&gt;</span> <span class="text-white">${escapeHtml(currentItem.author)}'s Workshop</span>
        </div>
        <button type="button" data-open-item-webview="${escapeHtml(currentItem.workshopId)}" class="text-sky-300 hover:text-sky-200 underline font-mono text-[11px]">
          Open Item in Live WebView2 ↗
        </button>
      </div>
      <div class="bg-[#16202d] border border-[#2a475e] rounded-lg p-5 flex flex-col sm:flex-row sm:items-center justify-between gap-4">
        <div class="space-y-1">
          <h3 class="text-lg font-bold text-white">${escapeHtml(currentItem.title)}</h3>
          <p class="text-xs text-[#8f98a0]">Size: ${escapeHtml(currentItem.size)} • Updated: ${escapeHtml(formatDate(currentItem.updated || currentItem.time_updated))} • Tag: ${escapeHtml(currentItem.tag || 'Mod')}</p>
        </div>
        <button type="button" data-toggle-sub="${escapeHtml(currentItem.workshopId)}" ${isDl ? 'disabled' : ''} class="px-5 py-2.5 rounded-md font-semibold text-xs flex items-center gap-2 transition shadow-lg shrink-0 ${
          isDl
            ? 'bg-sky-500/30 text-sky-200 border border-sky-400/40'
            : isSub
            ? 'bg-sky-400 hover:bg-sky-300 text-slate-950'
            : 'bg-[#5c7e10] hover:bg-[#75a014] text-white'
        }">
          <span>${isDl ? 'Downloading via SteamCMD...' : isSub ? '✓ Subscribed (Local)' : '+ Subscribe'}</span>
        </button>
      </div>
      <div class="bg-[#101822] border border-[#2a475e]/70 rounded-lg p-4 text-xs text-[#acb2b8] space-y-2">
        <div class="font-mono text-[11px] text-sky-400">DOM Hook: Intercepts Steam SubscribeItem('${escapeHtml(currentItem.workshopId)}') &amp; SubscribeCollection() -&gt; POST ${escapeHtml(appState.apiBaseUrl)}/api/workshop/subscribe</div>
        <p class="leading-relaxed">${escapeHtml(currentItem.desc || currentItem.description)}</p>
      </div>
    </div>
  `;
}

export function renderRulesTab() {
  const game = activeGame();
  if (!game) return;

  document.getElementById('rules-game-title').textContent = game.title;
  document.getElementById('rules-cache-dir').textContent = appState.config.cache_dir || './cache';
  document.getElementById('rule-target-path-input').value = game.targetPath || '';

  document.querySelectorAll('.rule-card').forEach((card) => {
    const isMatch = card.dataset.ruleMode === game.mode;
    card.className = isMatch
      ? 'rule-card text-left p-4 rounded-xl border border-sky-400 bg-card transition space-y-1.5'
      : 'rule-card text-left p-4 rounded-xl border border-stroke bg-base/60 hover:bg-card transition space-y-1.5';
  });

  const autoBtn = document.getElementById('btn-toggle-autolaunch');
  autoBtn.className = game.autoUpdateOnLaunch
    ? 'w-10 h-5 rounded-full bg-sky-400 p-0.5 flex items-center justify-end transition'
    : 'w-10 h-5 rounded-full bg-card border border-stroke p-0.5 flex items-center justify-start transition';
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

export function renderAll() {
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
}
