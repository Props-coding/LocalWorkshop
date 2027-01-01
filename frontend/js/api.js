/**
 * REST API client for LocalWorkshop backend endpoints.
 */

async function request(path, options = {}) {
  const headers = { ...(options.headers || {}) };
  if (options.body && !headers['Content-Type']) {
    headers['Content-Type'] = 'application/json';
  }

  const resp = await fetch(path, { ...options, headers });
  const text = await resp.text();
  let data = null;
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = text;
    }
  }

  if (!resp.ok) {
    const detail = (data && (data.detail || data.message)) || `HTTP ${resp.status}`;
    throw new Error(detail);
  }
  return data;
}

export const api = {
  getHealth: () => request('/api/health'),
  getState: () => request('/api/state'),
  getManifest: () => request('/api/manifest'),
  getConfig: () => request('/api/config'),
  updateConfig: (payload) =>
    request('/api/config', { method: 'PUT', body: JSON.stringify(payload) }),

  bootstrapSteamCmd: () =>
    request('/api/steamcmd/bootstrap', { method: 'POST' }),

  scanGames: () => request('/api/scan'),
  searchGames: (q) =>
    request(`/api/games/search?q=${encodeURIComponent(q)}`),
  pickFolder: () =>
    request('/api/system/pick-folder', { method: 'POST' }),
  addManualGame: (payload) =>
    request('/api/games/manual', { method: 'POST', body: JSON.stringify(payload) }),
  removeGame: (appId) =>
    request(`/api/games/${encodeURIComponent(appId)}`, { method: 'DELETE' }),

  resolveWorkshop: (urlOrId) =>
    request('/api/workshop/resolve', {
      method: 'POST',
      body: JSON.stringify({ url_or_id: urlOrId }),
    }),

  fetchWorkshopTags: (appId) =>
    request(`/api/workshop/tags?appid=${encodeURIComponent(appId)}`),

  browseWorkshop: ({
    appId,
    searchText = '',
    queryType = 'popular',
    requiredTags = [],
    excludedTags = [],
    page = 1,
  }) => {
    const params = new URLSearchParams({
      appid: String(appId),
      search_text: searchText,
      query_type: queryType,
      required_tags: requiredTags.join(','),
      excluded_tags: excludedTags.join(','),
      page: String(page),
    });
    return request(`/api/workshop/browse?${params.toString()}`);
  },

  subscribeWorkshop: ({ workshopId, appId = null, background = true }) =>
    request('/api/workshop/subscribe', {
      method: 'POST',
      body: JSON.stringify({
        workshop_id: String(workshopId),
        app_id: appId ? String(appId) : null,
        background,
      }),
    }),

  unsubscribeWorkshop: (workshopId, appId = null) => {
    const qs = appId ? `?app_id=${encodeURIComponent(appId)}` : '';
    return request(`/api/workshop/${encodeURIComponent(workshopId)}${qs}`, {
      method: 'DELETE',
    });
  },

  toggleWorkshopMod: (workshopId, enabled, appId = null) =>
    request(`/api/workshop/${encodeURIComponent(workshopId)}/toggle`, {
      method: 'POST',
      body: JSON.stringify({
        enabled: Boolean(enabled),
        app_id: appId ? String(appId) : null,
      }),
    }),

  checkUpdates: (appId = null) =>
    request('/api/workshop/check-updates', {
      method: 'POST',
      body: JSON.stringify({ app_id: appId ? String(appId) : null }),
    }),

  updateAll: (appId = null, background = true) =>
    request('/api/workshop/update-all', {
      method: 'POST',
      body: JSON.stringify({
        app_id: appId ? String(appId) : null,
        background,
      }),
    }),

  saveRule: (appId, payload) =>
    request(`/api/rules/${encodeURIComponent(appId)}`, {
      method: 'PUT',
      body: JSON.stringify(payload),
    }),

  deployGame: (appId) =>
    request(`/api/deploy/${encodeURIComponent(appId)}`, {
      method: 'POST',
    }),

  openFolder: (appId, workshopId = null) =>
    request('/api/open-folder', {
      method: 'POST',
      body: JSON.stringify({
        app_id: String(appId),
        workshop_id: workshopId ? String(workshopId) : null,
      }),
    }),

  openWebview: (appId, url = null) =>
    request('/api/webview/open', {
      method: 'POST',
      body: JSON.stringify({
        app_id: String(appId),
        url: url || null,
      }),
    }),

  clearLogs: () => request('/api/logs', { method: 'DELETE' }),
};
