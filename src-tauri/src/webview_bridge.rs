use crate::models::numeric_id;
use crate::storage::StateStore;
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, RwLock};
use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

const WORKSHOP_WINDOW: &str = "workshop-browser";

/// Steam's Content Security Policy blocks its pages from calling a local server, so the Subscribe
/// button "navigates" here instead. The window reads the address and cancels the trip. `.invalid`
/// is reserved and can never be a real site, so nothing leaves the PC even if that went wrong.
const BRIDGE_HOST: &str = "localworkshop.invalid";

/// The `(workshop_id, app_id)` in a bridge address, or `None` for every ordinary page.
pub fn parse_bridge_url(url: &url::Url) -> Option<(String, Option<String>)> {
    if url.host_str() != Some(BRIDGE_HOST) {
        return None;
    }
    let value = |key: &str| {
        url.query_pairs()
            .find(|(k, _)| k == key)
            .and_then(|(_, v)| numeric_id(&v))
    };
    Some((value("id")?, value("app")))
}

/// The Workshop window is for Steam's community pages only.
pub fn is_steam_community(url: &url::Url) -> bool {
    url.scheme() == "https"
        && url
            .host_str()
            .is_some_and(|h| h == "steamcommunity.com" || h.ends_with(".steamcommunity.com"))
}

fn js_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string())
}

pub fn build_userscript_js(app_id: &str, subscribed_ids: &[String]) -> String {
    let sub_json = serde_json::to_string(subscribed_ids).unwrap_or_else(|_| "[]".to_string());
    let bridge_json = js_string(&format!("https://{}/subscribe", BRIDGE_HOST));
    let app_json = serde_json::to_string(app_id).unwrap_or_else(|_| "\"\"".to_string());

    format!(
        r#"(function() {{
  if (!/(^|\.)steamcommunity\.com$/.test(location.hostname)) return;
  const LW_BRIDGE = {bridge_json};
  const LW_DEFAULT_APP_ID = {app_json};
  const lwSubscribed = new Set({sub_json});

  function initBridge() {{
    if (window.__LW_USERSCRIPT_ACTIVE__) {{
      if (typeof window.__lwSyncBadges === 'function') window.__lwSyncBadges();
      return;
    }}
    window.__LW_USERSCRIPT_ACTIVE__ = true;

    const banner = document.createElement('div');
    banner.id = 'lw-userscript-banner';
    banner.style.cssText = 'position:fixed;bottom:16px;right:16px;z-index:2147483647;background:rgba(11,14,20,0.95);border:1px solid rgba(56,189,248,0.45);color:#e2e8f0;padding:10px 14px;border-radius:10px;font-family:Inter,system-ui,sans-serif;font-size:12px;box-shadow:0 12px 30px rgba(0,0,0,0.55);display:flex;align-items:center;gap:10px;backdrop-filter:blur(8px)';
    const dot = document.createElement('span');
    dot.style.cssText = 'width:8px;height:8px;border-radius:9999px;background:#38bdf8;flex:none';
    const bannerText = document.createElement('span');
    banner.append(dot, bannerText);
    document.body.appendChild(banner);

    function setBannerStatus(text, color) {{
      bannerText.textContent = text;
      dot.style.background = color;
    }}
    setBannerStatus('LocalWorkshop is on. Subscribe downloads to this PC.', '#38bdf8');

    function detectPageAppId() {{
      const appMatch = location.pathname.match(/\/app\/(\d+)/);
      if (appMatch) return appMatch[1];
      const appLink = document.querySelector('a[href*="steamcommunity.com/app/"]');
      if (appLink) {{
        const m = appLink.href.match(/\/app\/(\d+)/);
        if (m) return m[1];
      }}
      return LW_DEFAULT_APP_ID || '';
    }}

    function detectCurrentDetailId() {{
      const q = new URLSearchParams(location.search).get('id');
      if (q && /^\d+$/.test(q)) return q;
      if (typeof window.publishedfileid !== 'undefined' && /^\d+$/.test(String(window.publishedfileid))) return String(window.publishedfileid);
      const hiddenInput = document.querySelector('input[name="id"]');
      if (hiddenInput && /^\d+$/.test(hiddenInput.value)) return hiddenInput.value;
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
      const labelNode = btn.querySelector('#SubscribeItemOptionAdd, .subscribeText, span:not(.subscribeIcon)');
      if (labelNode) {{ labelNode.textContent = 'Subscribed (Local)'; labelNode.style.color = '#082f49'; }}
      else {{ btn.textContent = 'Subscribed (Local)'; }}
    }}

    function setButtonLabel(btn, text) {{
      if (!btn) return;
      const label = btn.querySelector('#SubscribeItemOptionAdd, .subscribeText, span:not(.subscribeIcon)');
      (label || btn).textContent = text;
    }}

    // One request at a time: starting a second navigation would cancel the first.
    const queue = [];
    const waiting = new Map();
    let sending = false;
    function sendNext() {{
      if (sending || queue.length === 0) return;
      sending = true;
      const next = queue.shift();
      location.href = LW_BRIDGE + '?id=' + next.id + (next.app ? '&app=' + next.app : '');
      setTimeout(function() {{ sending = false; sendNext(); }}, 300);
    }}

    function requestSubscribe(workshopId, appId, btn) {{
      const id = String(workshopId || '').trim();
      if (!/^\d+$/.test(id) || waiting.has(id)) return;
      const app = String(appId || detectPageAppId() || '').replace(/\D/g, '');
      const before = btn ? btn.innerHTML : null;
      setButtonLabel(btn, 'Sending…');
      setBannerStatus('Sending to LocalWorkshop…', '#38bdf8');
      const timer = setTimeout(function() {{ window.__lwAck(id, false, 'LocalWorkshop did not answer.'); }}, 25000);
      waiting.set(id, {{ btn: btn, before: before, timer: timer }});
      queue.push({{ id: id, app: app }});
      sendNext();
    }}

    // LocalWorkshop calls this once it knows whether Steam has the item.
    window.__lwAck = function(id, ok, text) {{
      const req = waiting.get(id);
      if (!req) return;
      waiting.delete(id);
      clearTimeout(req.timer);
      if (ok) {{
        lwSubscribed.add(id);
        markButtonSubscribed(req.btn);
        window.__lwSyncBadges();
        setBannerStatus('Downloading in LocalWorkshop: ' + text, '#34d399');
      }} else {{
        if (req.btn && req.before !== null) req.btn.innerHTML = req.before;
        setBannerStatus('Not subscribed. ' + text, '#f87171');
      }}
    }};
    window.__lwSetSubscribed = function(ids) {{
      ids.forEach(function(id) {{ lwSubscribed.add(id); }});
      window.__lwSyncBadges();
    }};

    function extractIdFromElement(el) {{
      if (!el) return null;
      const onclickRaw = el.getAttribute('onclick') || (el.parentElement && el.parentElement.getAttribute('onclick')) || '';
      const fnMatch = onclickRaw.match(/Subscribe(?:Inline|Collection)?Item\s*\(\s*['"]?(\d{{5,15}})['"]?/i);
      if (fnMatch) return fnMatch[1];
      const idMatch = (el.id || '').match(/SubscribeItemBtn(\d{{5,15}})/i);
      if (idMatch) return idMatch[1];
      const card = el.closest('.workshopItem, .collectionItem, [data-publishedfileid]');
      if (card) {{
        if (card.dataset && card.dataset.publishedfileid) return card.dataset.publishedfileid;
        if (card.id && /^sharedfile_(\d+)$/.test(card.id)) return card.id.replace('sharedfile_', '');
        const link = card.querySelector('a[href*="filedetails/?id="]');
        if (link) {{ const m = link.href.match(/[?&]id=(\d{{5,15}})/); if (m) return m[1]; }}
      }}
      if (el.id === 'SubscribeItemBtn' || el.closest('#SubscribeItemBtn')) return detectCurrentDetailId();
      return null;
    }}

    window.SubscribeItem = function(itemId, appId) {{ requestSubscribe(itemId || detectCurrentDetailId(), appId, document.getElementById('SubscribeItemBtn')); return false; }};
    window.SubscribeInlineItem = function(itemId, appId) {{ requestSubscribe(itemId, appId, null); return false; }};
    window.SubscribeCollectionItem = function(itemId, appId) {{ requestSubscribe(itemId, appId, document.getElementById('SubscribeItemBtn' + itemId)); return false; }};
    // A collection goes over as one ID. LocalWorkshop asks Steam for everything inside it.
    window.SubscribeCollection = function() {{ requestSubscribe(detectCurrentDetailId(), null, null); return false; }};

    document.addEventListener('click', function(ev) {{
      const subBtn = ev.target.closest('#SubscribeItemBtn, a.general_btn.subscribe, span.subscribe, .workshop_item_link.subscribe, [onclick*="Subscribe"]');
      if (!subBtn) return;
      const onclickAttr = subBtn.getAttribute('onclick') || '';
      const textContent = (subBtn.textContent || '').toLowerCase();
      if (onclickAttr.includes('SubscribeCollection(') || textContent.includes('subscribe to all')) {{
        ev.preventDefault(); ev.stopPropagation(); ev.stopImmediatePropagation();
        requestSubscribe(detectCurrentDetailId(), null, subBtn);
        return false;
      }}
      const wid = extractIdFromElement(subBtn);
      if (wid) {{
        ev.preventDefault(); ev.stopPropagation(); ev.stopImmediatePropagation();
        const appInCall = onclickAttr.match(/,\s*['"]?(\d+)/);
        requestSubscribe(wid, appInCall ? appInCall[1] : null, subBtn);
        return false;
      }}
    }}, true);

    window.__lwSyncBadges = function() {{
      const detailId = detectCurrentDetailId();
      if (detailId && lwSubscribed.has(detailId)) markButtonSubscribed(document.getElementById('SubscribeItemBtn'));
      lwSubscribed.forEach(id => {{
        const colBtn = document.getElementById('SubscribeItemBtn' + id);
        if (colBtn) markButtonSubscribed(colBtn);
      }});
    }};
    window.__lwSyncBadges();
  }}

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', initBridge);
  else initBridge();
}})();"#
    )
}

/// Runs when Subscribe is pressed on a Steam page: workshop ID, then the page's guess at the game.
pub type SubscribeHandler = Arc<dyn Fn(String, Option<String>) + Send + Sync>;

pub struct WebViewController {
    pub store: Arc<StateStore>,
    on_subscribe: RwLock<Option<SubscribeHandler>>,
    pub api_base_url: RwLock<String>,
    app_handle: RwLock<Option<AppHandle>>,
}

impl WebViewController {
    pub fn new(store: Arc<StateStore>) -> Arc<Self> {
        Arc::new(Self {
            store,
            on_subscribe: RwLock::new(None),
            api_base_url: RwLock::new("http://127.0.0.1:48920".to_string()),
            app_handle: RwLock::new(None),
        })
    }

    pub fn attach_runtime(&self, handle: AppHandle, api_base_url: String) {
        if let Ok(mut u) = self.api_base_url.write() {
            *u = api_base_url.trim_end_matches('/').to_string();
        }
        if let Ok(mut h) = self.app_handle.write() {
            *h = Some(handle);
        }
    }

    pub fn set_subscribe_handler(&self, handler: SubscribeHandler) {
        if let Ok(mut slot) = self.on_subscribe.write() {
            *slot = Some(handler);
        }
    }

    /// Tell the Steam page how its Subscribe click went.
    pub fn answer_workshop_page(&self, workshop_id: &str, result: &Result<String, String>) {
        let handle = self.app_handle.read().ok().and_then(|h| h.clone());
        let Some(window) = handle.and_then(|h| h.get_webview_window(WORKSHOP_WINDOW)) else {
            return;
        };
        let (ok, text) = match result {
            Ok(title) => (true, title),
            Err(reason) => (false, reason),
        };
        let _ = window.eval(format!(
            "window.__lwAck && window.__lwAck({}, {}, {})",
            js_string(workshop_id),
            ok,
            js_string(text)
        ));
    }

    pub fn set_api_base_url(&self, api_base_url: String) {
        if let Ok(mut u) = self.api_base_url.write() {
            *u = api_base_url.trim_end_matches('/').to_string();
        }
    }

    pub fn is_webview_supported(&self) -> bool {
        self.app_handle
            .read()
            .map(|h| h.is_some())
            .unwrap_or(false)
    }

    pub fn get_api_base_url(&self) -> String {
        self.api_base_url
            .read()
            .map(|u| u.clone())
            .unwrap_or_else(|_| "http://127.0.0.1:48920".to_string())
    }

    pub fn get_subscribed_ids(&self) -> Vec<String> {
        self.store
            .manifest
            .read()
            .map(|m| {
                m.games
                    .values()
                    .flat_map(|g| g.subscribed_items.iter().map(|i| i.publishedfileid.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn open_workshop_window(self: &Arc<Self>, app_id: &str, url_opt: Option<&str>) -> Value {
        let home = match numeric_id(app_id) {
            Some(id) => format!("https://steamcommunity.com/app/{}/workshop/", id),
            None => "https://steamcommunity.com/workshop/".to_string(),
        };
        let wanted = url_opt.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&home);
        let url = match url::Url::parse(wanted) {
            Ok(u) if is_steam_community(&u) => u,
            _ => {
                return json!({ "opened": false, "url": wanted, "message": "That isn't a Steam Workshop address." });
            }
        };

        let Some(handle) = self.app_handle.read().ok().and_then(|h| h.clone()) else {
            return json!({
                "opened": false,
                "url": url.as_str(),
                "message": "The Workshop window needs the desktop app."
            });
        };

        if let Some(existing) = handle.get_webview_window(WORKSHOP_WINDOW) {
            let _ = existing.navigate(url.clone());
            let _ = existing.show();
            let _ = existing.set_focus();
            return json!({ "opened": true, "reused": true, "url": url.as_str() });
        }

        let script = build_userscript_js(app_id, &self.get_subscribed_ids());
        let on_click = Arc::clone(self);
        let on_load = Arc::clone(self);
        let built = WebviewWindowBuilder::new(
            &handle,
            WORKSHOP_WINDOW,
            WebviewUrl::External(url.clone()),
        )
        .title("Steam Workshop — LocalWorkshop")
        .inner_size(1180.0, 820.0)
        .initialization_script(&script)
        .on_navigation(move |target| {
            if target.host_str() != Some(BRIDGE_HOST) {
                return true;
            }
            if let Some((id, app)) = parse_bridge_url(target) {
                let handler = on_click.on_subscribe.read().ok().and_then(|h| h.clone());
                if let Some(handler) = handler {
                    handler(id, app);
                }
            }
            false
        })
        // The script above only knows what was subscribed when the window opened.
        .on_page_load(move |window, payload| {
            if matches!(payload.event(), PageLoadEvent::Finished) {
                let ids = serde_json::to_string(&on_load.get_subscribed_ids()).unwrap_or_default();
                let _ = window.eval(format!(
                    "window.__lwSetSubscribed && window.__lwSetSubscribed({})",
                    ids
                ));
            }
        })
        .build();

        match built {
            Ok(_) => {
                self.store
                    .logs
                    .push("DAEMON", format!("Opened Steam Workshop: {}", url));
                json!({ "opened": true, "reused": false, "url": url.as_str() })
            }
            Err(e) => {
                json!({ "opened": false, "url": url.as_str(), "message": format!("Could not open the Workshop window: {}", e) })
            }
        }
    }

    pub fn pick_folder(&self) -> Option<String> {
        rfd::FileDialog::new()
            .set_title("Select Game Folder")
            .pick_folder()
            .map(|p| p.to_string_lossy().to_string())
    }
}

pub fn open_folder_in_os(path: &Path) -> bool {
    #[cfg(target_os = "windows")]
    {
        Command::new("explorer").arg(path).spawn().is_ok()
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(path).spawn().is_ok()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(path).spawn().is_ok()
    }
}
