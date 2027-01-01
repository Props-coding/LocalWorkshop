"""Embedded / Secondary pywebview child window controller & Steam Workshop Userscript bridge."""

from __future__ import annotations

import json
import threading
from typing import Any, List, Optional

import httpx

from backend.storage import StateStore


def build_userscript_js(api_base_url: str, app_id: str, subscribed_ids: List[str]) -> str:
    """
    Generate the JavaScript userscript injected via `evaluate_js` on Steam Community Workshop pages.
    Intercepts `+ Subscribe` and collection `Subscribe to all` buttons, prevents Steam login prompts,
    sends POST to `http://127.0.0.1:<port>/api/workshop/subscribe`, and updates buttons to `✓ Subscribed (Local)`.
    """
    sub_json = json.dumps([str(x) for x in subscribed_ids])
    api_json = json.dumps(api_base_url.rstrip("/"))
    app_json = json.dumps(str(app_id))

    return f"""
(function() {{
  const LW_API = {api_json};
  const LW_DEFAULT_APP_ID = {app_json};
  const lwSubscribed = new Set({sub_json});

  if (window.__LW_USERSCRIPT_ACTIVE__) {{
    if (typeof window.__lwSyncBadges === 'function') window.__lwSyncBadges();
    return;
  }}
  window.__LW_USERSCRIPT_ACTIVE__ = true;

  // 1. Floating LocalWorkshop Status Banner inside Steam Workshop
  const banner = document.createElement('div');
  banner.id = 'lw-userscript-banner';
  banner.style.cssText = [
    'position:fixed', 'bottom:16px', 'right:16px', 'z-index:2147483647',
    'background:rgba(11,14,20,0.95)', 'border:1px solid rgba(56,189,248,0.45)',
    'color:#e2e8f0', 'padding:10px 14px', 'border-radius:10px',
    'font-family:Inter,system-ui,sans-serif', 'font-size:12px',
    'box-shadow:0 12px 30px rgba(0,0,0,0.55)', 'display:flex',
    'align-items:center', 'gap:10px', 'backdrop-filter:blur(8px)'
  ].join(';');
  banner.innerHTML = '<span style="width:8px;height:8px;border-radius:9999px;background:#38bdf8;display:inline-block;"></span>' +
    '<span id="lw-banner-text"><b>LocalWorkshop Bridge Active</b> &mdash; Click any Subscribe button to download locally</span>';
  document.body.appendChild(banner);

  function setBannerStatus(html, accentColor) {{
    const el = document.getElementById('lw-banner-text');
    if (el) el.innerHTML = html;
    if (accentColor) banner.style.borderColor = accentColor;
  }}

  function detectPageAppId() {{
    const appMatch = location.pathname.match(/\\/app\\/(\\d+)/);
    if (appMatch) return appMatch[1];
    const appLink = document.querySelector('a[href*="steamcommunity.com/app/"]');
    if (appLink) {{
      const m = appLink.href.match(/\\/app\\/(\\d+)/);
      if (m) return m[1];
    }}
    return LW_DEFAULT_APP_ID || '';
  }}

  function detectCurrentDetailId() {{
    const q = new URLSearchParams(location.search).get('id');
    if (q && /^\\d+$/.test(q)) return q;
    if (typeof window.publishedfileid !== 'undefined' && /^\\d+$/.test(String(window.publishedfileid))) {{
      return String(window.publishedfileid);
    }}
    const hiddenInput = document.querySelector('input[name="id"]');
    if (hiddenInput && /^\\d+$/.test(hiddenInput.value)) return hiddenInput.value;
    return null;
  }}

  function markButtonSubscribed(btn) {{
    if (!btn) return;
    btn.dataset.lwSubscribed = '1';
    btn.style.background = '#0ea5e9';
    btn.style.backgroundImage = 'none';
    btn.style.color = '#082f49';
    btn.style.fontWeight = '700';
    btn.style.borderRadius = '4px';
    btn.style.padding = btn.classList.contains('workshop_item_link') ? '2px 6px' : '6px 12px';

    const labelNode = btn.querySelector('#SubscribeItemOptionAdd, .subscribeText, span:not(.subscribeIcon)');
    if (labelNode) {{
      labelNode.textContent = '✓ Subscribed (Local)';
      labelNode.style.color = '#082f49';
    }} else {{
      btn.textContent = '✓ Subscribed (Local)';
    }}
  }}

  async function postLocalSubscribe(workshopId, appId, btn) {{
    if (!workshopId) return;
    const cleanId = String(workshopId).trim();
    const resolvedApp = String(appId || detectPageAppId() || '');

    if (btn) {{
      const labelNode = btn.querySelector('#SubscribeItemOptionAdd, .subscribeText, span:not(.subscribeIcon)');
      if (labelNode) labelNode.textContent = 'Queueing SteamCMD...';
      else btn.textContent = 'Queueing...';
    }}
    setBannerStatus('<b>LocalWorkshop:</b> Queueing Workshop ID <code>' + cleanId + '</code> via SteamCMD...', 'rgba(56,189,248,0.85)');

    let ok = false;
    try {{
      const resp = await fetch(LW_API + '/api/workshop/subscribe', {{
        method: 'POST',
        headers: {{ 'Content-Type': 'application/json' }},
        body: JSON.stringify({{ workshop_id: cleanId, app_id: resolvedApp || null, background: true }})
      }});
      ok = resp.ok;
    }} catch (fetchErr) {{
      // Fallback to pywebview native Python JS bridge if Steam CSP blocks direct localhost fetch
      if (window.pywebview && window.pywebview.api && window.pywebview.api.subscribe_workshop_item) {{
        const res = await window.pywebview.api.subscribe_workshop_item(cleanId, resolvedApp);
        ok = !!(res && res.ok);
      }}
    }}

    if (ok) {{
      lwSubscribed.add(cleanId);
      markButtonSubscribed(btn);
      window.__lwSyncBadges();
      setBannerStatus('<b>✓ Subscribed (Local):</b> Item <code>' + cleanId + '</code> queued in LocalWorkshop!', 'rgba(52,211,153,0.85)');
    }} else {{
      setBannerStatus('<b>LocalWorkshop Error:</b> Could not queue item <code>' + cleanId + '</code>.', 'rgba(248,113,113,0.85)');
    }}
  }}

  function extractIdFromElement(el) {{
    if (!el) return null;
    // Check inline onclick handler arguments: SubscribeInlineItem( '12345', '108600' ) or SubscribeCollectionItem( '12345', ... )
    const onclickRaw = el.getAttribute('onclick') || (el.parentElement && el.parentElement.getAttribute('onclick')) || '';
    const fnMatch = onclickRaw.match(/Subscribe(?:Inline|Collection)?Item\\s*\\(\\s*['"]?(\\d{5,15})['"]?/i);
    if (fnMatch) return fnMatch[1];

    // Check id="SubscribeItemBtn12345"
    const idAttr = el.id || '';
    const idMatch = idAttr.match(/SubscribeItemBtn(\\d{5,15})/i);
    if (idMatch) return idMatch[1];

    // Check enclosing .workshopItem or .collectionItem card
    const card = el.closest('.workshopItem, .collectionItem, [data-publishedfileid]');
    if (card) {{
      if (card.dataset && card.dataset.publishedfileid) return card.dataset.publishedfileid;
      if (card.id && /^sharedfile_(\\d+)$/.test(card.id)) return card.id.replace('sharedfile_', '');
      const link = card.querySelector('a[href*="filedetails/?id="], a[href*="sharedfiles/filedetails/?id="]');
      if (link) {{
        const m = link.href.match(/[?&]id=(\\d{5,15})/);
        if (m) return m[1];
      }}
    }}

    // Check main item detail button #SubscribeItemBtn
    if (el.id === 'SubscribeItemBtn' || el.closest('#SubscribeItemBtn')) {{
      return detectCurrentDetailId();
    }}
    return null;
  }}

  function collectAllCollectionIds() {{
    const ids = [];
    document.querySelectorAll('.collectionItem').forEach(row => {{
      const m = (row.id || '').match(/(\\d{5,15})/);
      if (m && !ids.includes(m[1])) {{
        ids.push(m[1]);
        return;
      }}
      const link = row.querySelector('a[href*="id="]');
      if (link) {{
        const lm = link.href.match(/[?&]id=(\\d{5,15})/);
        if (lm && !ids.includes(lm[1])) ids.push(lm[1]);
      }}
    }});
    return ids;
  }}

  // 2. Override Steam global JS functions so inline javascript:SubscribeItem() calls never trigger login modal
  window.SubscribeItem = function(itemId, appId) {{
    const id = itemId || detectCurrentDetailId();
    const btn = document.getElementById('SubscribeItemBtn');
    postLocalSubscribe(id, appId, btn);
    return false;
  }};

  window.SubscribeInlineItem = function(itemId, appId) {{
    postLocalSubscribe(itemId, appId, null);
    return false;
  }};

  window.SubscribeCollectionItem = function(itemId, appId) {{
    const btn = document.getElementById('SubscribeItemBtn' + itemId);
    postLocalSubscribe(itemId, appId, btn);
    return false;
  }};

  window.SubscribeCollection = async function() {{
    const ids = collectAllCollectionIds();
    const appId = detectPageAppId();
    for (const wid of ids) {{
      const rowBtn = document.getElementById('SubscribeItemBtn' + wid);
      await postLocalSubscribe(wid, appId, rowBtn);
    }}
    return false;
  }};

  // 3. Capture-phase click interceptor for all Steam Workshop subscribe & collection buttons
  document.addEventListener('click', function(ev) {{
    const subBtn = ev.target.closest(
      '#SubscribeItemBtn, a.general_btn.subscribe, span.subscribe, .workshop_item_link.subscribe, [onclick*="Subscribe"]'
    );
    if (!subBtn) return;

    const onclickAttr = subBtn.getAttribute('onclick') || '';
    const textContent = (subBtn.textContent || '').toLowerCase();

    // Collection "Subscribe to all" button
    if (onclickAttr.includes('SubscribeCollection(') || textContent.includes('subscribe to all')) {{
      ev.preventDefault();
      ev.stopPropagation();
      ev.stopImmediatePropagation();
      const ids = collectAllCollectionIds();
      if (ids.length > 0) {{
        markButtonSubscribed(subBtn);
        window.SubscribeCollection();
      }}
      return false;
    }}

    const wid = extractIdFromElement(subBtn);
    if (wid) {{
      ev.preventDefault();
      ev.stopPropagation();
      ev.stopImmediatePropagation();
      postLocalSubscribe(wid, detectPageAppId(), subBtn);
      return false;
    }}
  }}, true);

  // 4. Highlight already-subscribed items on page load
  window.__lwSyncBadges = function() {{
    const detailId = detectCurrentDetailId();
    if (detailId && lwSubscribed.has(detailId)) {{
      markButtonSubscribed(document.getElementById('SubscribeItemBtn'));
    }}
    lwSubscribed.forEach(id => {{
      const colBtn = document.getElementById('SubscribeItemBtn' + id);
      if (colBtn) markButtonSubscribed(colBtn);
      const card = document.querySelector('[data-publishedfileid="' + id + '"], #sharedfile_' + id);
      if (card) {{
        const inlineSub = card.querySelector('.subscribe, a.general_btn.subscribe');
        if (inlineSub) markButtonSubscribed(inlineSub);
      }}
    }});
  }};

  window.__lwSyncBadges();
}})();
""".strip()


class WorkshopPyWebViewBridgeAPI:
    """JS API exposed to the secondary pywebview window (`window.pywebview.api`)."""

    def __init__(self, api_base_url_getter: Any) -> None:
        self._get_api_base = api_base_url_getter

    def subscribe_workshop_item(self, workshop_id: str, app_id: str = "") -> dict:
        base = self._get_api_base()
        try:
            with httpx.Client(timeout=10.0) as client:
                resp = client.post(
                    f"{base}/api/workshop/subscribe",
                    json={
                        "workshop_id": str(workshop_id),
                        "app_id": str(app_id) if app_id else None,
                        "background": True,
                    },
                )
                return {"ok": resp.status_code < 400, "status": resp.status_code}
        except Exception as exc:
            return {"ok": False, "error": str(exc)}


class WebViewController:
    """Manages the secondary Steam Community Workshop pywebview window and userscript injection."""

    def __init__(self, store: StateStore) -> None:
        self.store = store
        self._lock = threading.Lock()
        self.api_base_url: str = "http://127.0.0.1:48920"
        self.webview_module: Any = None
        self.main_window: Any = None
        self.child_window: Any = None
        self.current_app_id: str = "108600"
        self.current_url: str = ""

    def attach_runtime(self, webview_module: Any, api_base_url: str) -> None:
        self.webview_module = webview_module
        self.api_base_url = api_base_url.rstrip("/")

    def attach_main_window(self, window: Any) -> None:
        self.main_window = window

    def pick_folder(self, title: str = "Select Game Folder") -> Optional[str]:
        """Open a native OS folder picker via pywebview (with tkinter fallback)."""
        if self.webview_module is not None and self.main_window is not None:
            try:
                folder_dialog = getattr(self.webview_module, "FOLDER_DIALOG", None)
                if folder_dialog is None and hasattr(self.webview_module, "FileDialog"):
                    folder_dialog = self.webview_module.FileDialog.FOLDER
                result = self.main_window.create_file_dialog(folder_dialog)
                if result and isinstance(result, (list, tuple)) and len(result) > 0:
                    return str(result[0])
                return None
            except Exception as exc:
                self.store.logs.push("DAEMON", f"pywebview folder dialog fallback: {exc}")

        try:
            import tkinter as tk
            from tkinter import filedialog

            root = tk.Tk()
            root.withdraw()
            root.attributes("-topmost", True)
            chosen = filedialog.askdirectory(title=title)
            root.destroy()
            return str(chosen) if chosen else None
        except Exception as exc:
            self.store.logs.push("DAEMON", f"Native folder picker unavailable: {exc}")
            return None

    def get_subscribed_ids(self, app_id: Optional[str] = None) -> List[str]:
        if app_id and app_id in self.store.manifest.games:
            return [m.publishedfileid for m in self.store.manifest.games[app_id].subscribed_items]
        all_ids: List[str] = []
        for g in self.store.manifest.games.values():
            for m in g.subscribed_items:
                all_ids.append(m.publishedfileid)
        return all_ids

    def _inject_on_loaded(self) -> None:
        win = self.child_window
        if win is None:
            return
        try:
            current = getattr(win, "get_current_url", lambda: self.current_url)() or self.current_url
            self.current_url = current
            sub_ids = self.get_subscribed_ids()
            js_code = build_userscript_js(self.api_base_url, self.current_app_id, sub_ids)
            win.evaluate_js(js_code)
            self.store.logs.push(
                "DAEMON",
                f"Injected LocalWorkshop Userscript bridge into WebView ({current})",
            )
        except Exception as exc:
            self.store.logs.push("DAEMON", f"WebView userscript injection note: {exc}")

    def _on_closed(self) -> None:
        with self._lock:
            self.child_window = None

    def open_workshop_window(self, app_id: str, url: Optional[str] = None) -> dict:
        """Open or navigate the secondary pywebview Steam Workshop window."""
        clean_app = str(app_id or "108600").strip()
        target_url = (url or "").strip() or f"https://steamcommunity.com/app/{clean_app}/workshop/"
        self.current_app_id = clean_app
        self.current_url = target_url

        if self.webview_module is None:
            return {
                "opened": False,
                "mode": "headless_or_browser",
                "url": target_url,
                "message": "pywebview GUI loop is not active (running in standalone server mode). Launch via `python run.py` to open the native Edge WebView2 Workshop window.",
            }

        with self._lock:
            if self.child_window is not None:
                try:
                    self.child_window.load_url(target_url)
                    if hasattr(self.child_window, "show"):
                        self.child_window.show()
                    if hasattr(self.child_window, "restore"):
                        self.child_window.restore()
                    self.store.logs.push("DAEMON", f"Navigated Workshop WebView -> {target_url}")
                    return {"opened": True, "reused": True, "url": target_url}
                except Exception:
                    self.child_window = None

            bridge_api = WorkshopPyWebViewBridgeAPI(lambda: self.api_base_url)
            win = self.webview_module.create_window(
                title=f"LocalWorkshop — Steam Workshop Browser (AppID {clean_app})",
                url=target_url,
                width=1180,
                height=820,
                background_color="#1b2838",
                js_api=bridge_api,
            )
            win.events.loaded += self._inject_on_loaded
            win.events.closed += self._on_closed
            self.child_window = win
            self.store.logs.push(
                "DAEMON",
                f"Opened secondary Edge WebView2 Workshop browser -> {target_url}",
            )
            return {"opened": True, "reused": False, "url": target_url}
