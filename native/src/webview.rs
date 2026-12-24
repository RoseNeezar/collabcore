// T3 Code's own web UI inside CollabCore: one WKWebView that signs in to T3 Code, shows its approval page, and then
// shows your threads. Rendered through GPUI's NativeView.
use block2::{Block, RcBlock};
use gpui_kit::*;
use objc2::encode::{Encode, Encoding};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, ClassBuilder, Sel};
use objc2::{class, msg_send, sel};
#[cfg(feature = "automation")]
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::ffi::{CStr, CString, c_char};
use std::path::Path;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

#[link(name = "WebKit", kind = "framework")]
unsafe extern "C" {}

/// Where T3 Code's pages live; a page that navigates anywhere else goes to the system browser instead.
static ORIGIN: Mutex<String> = Mutex::new(String::new());

/// The loopback address the sign-in in progress redirects to; the web view may load it instead of handing it to the browser.
static REDIRECT: Mutex<Option<String>> = Mutex::new(None);

/// Active when signing in to an external context source: lets the web view follow HTTPS OAuth redirects and the auth origin.
static OAUTH_MODE: AtomicBool = AtomicBool::new(false);
static OAUTH_ORIGIN: Mutex<Option<String>> = Mutex::new(None);

/// Runs before T3 Code's scripts so its thread sidebar starts closed and the panel shows the thread itself.
const CLOSE_SIDEBAR: &CStr = c"try { localStorage.setItem('chat_thread_sidebar_open', 'false') } catch (e) {}";

/// Asks T3 Code, from inside the page, whether this web view is signed in with a session that may approve agents.
const SESSION_PROBE: &str = "try {
  const r = await fetch('/api/auth/session', { cache: 'no-store' });
  const s = r.ok ? await r.json() : {};
  const scopes = s.scopes || [];
  const alert = document.querySelector('[role=\"alert\"]');
  const nav = performance.getEntriesByType('navigation')[0];
  const navPath = nav && nav.name ? new URL(nav.name).pathname : location.pathname;
  return JSON.stringify({ origin: location.origin, path: location.pathname, navPath, since: performance.timeOrigin,
    signedIn: !!s.authenticated && scopes.includes('access:write') && scopes.includes('orchestration:read'),
    alert: alert ? alert.innerText : '' });
} catch (e) { return JSON.stringify({ origin: location.origin, path: location.pathname, navPath: location.pathname, since: performance.timeOrigin, signedIn: false, alert: '' }); }";

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CgPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CgSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CgRect {
    origin: CgPoint,
    size: CgSize,
}

// SAFETY: the layouts match CoreGraphics' CGPoint, CGSize and CGRect on 64-bit macOS.
unsafe impl Encode for CgPoint {
    const ENCODING: Encoding = Encoding::Struct("CGPoint", &[Encoding::Double, Encoding::Double]);
}
unsafe impl Encode for CgSize {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[Encoding::Double, Encoding::Double]);
}
unsafe impl Encode for CgRect {
    const ENCODING: Encoding = Encoding::Struct("CGRect", &[CgPoint::ENCODING, CgSize::ENCODING]);
}

/// What T3 Code's page says about this web view's sign-in.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Probe {
    pub origin: String,
    pub path: String,
    #[serde(default)]
    pub nav_path: String,
    /// When the page's document started loading (ms since the epoch).
    pub since: f64,
    pub signed_in: bool,
    pub alert: String,
}

/// A JavaScript result that arrives later, on the main thread.
pub type Pending = Arc<Mutex<Option<String>>>;

pub struct ThreadView {
    pub native: NativeView,
    web: Retained<AnyObject>,
    _delegate: Retained<AnyObject>,
    url: Option<String>,
}

impl ThreadView {
    /// The web view keeps its cookies in a store of its own for `data_dir`, so a sign-in survives restarts and each
    /// data dir (the real app, each e2e run) has its own.
    pub fn new(data_dir: &Path, window: &mut Window, cx: &mut App) -> anyhow::Result<Self> {
        let path = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
        let digest = Sha256::digest(path.to_string_lossy().as_bytes());
        let store_id = uuid::Builder::from_random_bytes(digest[..16].try_into()?).into_uuid().hyphenated().to_string();
        let store_id = CString::new(store_id)?;
        // SAFETY: WebKit is linked above, the classes and selectors are WebKit's, Foundation's and AppKit's, and GPUI
        // renders on the main thread.
        unsafe {
            let configuration: Retained<AnyObject> = msg_send![class!(WKWebViewConfiguration), new];
            let uuid: Allocated<AnyObject> = msg_send![class!(NSUUID), alloc];
            let uuid: Option<Retained<AnyObject>> = msg_send![uuid, initWithUUIDString: &*ns_string(&store_id)];
            let uuid = uuid.ok_or_else(|| anyhow::anyhow!("bad web data store id"))?;
            let store: Retained<AnyObject> = msg_send![class!(WKWebsiteDataStore), dataStoreForIdentifier: &*uuid];
            let _: () = msg_send![&*configuration, setWebsiteDataStore: &*store];
            let controller: Retained<AnyObject> = msg_send![&*configuration, userContentController];
            const AT_DOCUMENT_START: isize = 0;
            let script: Allocated<AnyObject> = msg_send![class!(WKUserScript), alloc];
            let script: Retained<AnyObject> = msg_send![script, initWithSource: &*ns_string(CLOSE_SIDEBAR), injectionTime: AT_DOCUMENT_START, forMainFrameOnly: true];
            let _: () = msg_send![&*controller, addUserScript: &*script];
            let web: Allocated<AnyObject> = msg_send![class!(WKWebView), alloc];
            let web: Retained<AnyObject> = msg_send![web, initWithFrame: CgRect::default(), configuration: &*configuration];
            let draws_background: Retained<AnyObject> = msg_send![class!(NSNumber), numberWithBool: false];
            let _: () = msg_send![&*web, setValue: &*draws_background, forKey: &*ns_string(c"drawsBackground")];
            // A test window sits behind other windows, where WebKit pauses its page; tests need it live.
            #[cfg(feature = "automation")]
            if std::env::var_os("COLLABCORE_AUTOMATION").is_some() {
                let detect = sel!(_setWindowOcclusionDetectionEnabled:);
                let known: bool = msg_send![&*web, respondsToSelector: detect];
                if known {
                    let _: () = msg_send![&*web, _setWindowOcclusionDetectionEnabled: false];
                }
            }
            // WebKit holds its delegates weakly, so this struct keeps the delegate alive.
            let delegate = link_delegate();
            let _: () = msg_send![&*web, setNavigationDelegate: &*delegate];
            let _: () = msg_send![&*web, setUIDelegate: &*delegate];
            let native = NativeView::new(NonNull::from(&*web).cast(), window, cx)?;
            Ok(Self { native, web, _delegate: delegate, url: None })
        }
    }

    /// Shows `url`, reusing the one web view: switching cards navigates instead of making another view.
    pub fn load(&mut self, url: &str) {
        if self.url.as_deref() == Some(url) {
            return;
        }
        if self.navigate(url) {
            eprintln!("webview load {url}");
            self.url = Some(url.to_string());
        }
    }

    /// Opens a page that is not a thread (T3 Code's home, a pairing link, the approval page); the next `load` navigates
    /// again. `shown` is what the log says, so a pairing link's #token= stays out of it.
    pub fn open(&mut self, url: &str, shown: &str) {
        self.url = None;
        if self.navigate(url) {
            eprintln!("webview open {shown}");
        }
    }

    /// True while the page is on T3 Code (so a probe can ask it about the sign-in).
    pub fn on_t3(&self) -> bool {
        self.current_url().is_some_and(|u| inside_t3(&u))
    }

    /// True while T3 Code shows its pairing page: this web view is signed out.
    pub fn on_pair_page(&self) -> bool {
        self.current_url().unwrap_or_default().strip_prefix(ORIGIN.lock().unwrap().as_str()).is_some_and(|rest| rest.starts_with("/pair"))
    }

    /// Asks the page about its sign-in; see `Probe`.
    pub fn probe(&self) -> Pending {
        self.eval(SESSION_PROBE)
    }

    /// Runs `body` as an async function in the page and keeps the string it returns ("" on an error).
    pub fn eval(&self, body: &str) -> Pending {
        let slot: Pending = Arc::default();
        let Ok(body) = CString::new(body) else {
            *slot.lock().unwrap() = Some(String::new());
            return slot;
        };
        let done = slot.clone();
        let block = RcBlock::new(move |result: *mut AnyObject, _error: *mut AnyObject| {
            // SAFETY: WebKit passes nil or the value the function returned, which is a string here.
            let text = unsafe {
                let is_string: bool = !result.is_null() && msg_send![result, isKindOfClass: class!(NSString)];
                if is_string { string(result) } else { String::new() }
            };
            *done.lock().unwrap() = Some(text);
        });
        // SAFETY: main thread, live WKWebView; a nil frame means the main frame.
        unsafe {
            let arguments: Retained<AnyObject> = msg_send![class!(NSDictionary), dictionary];
            let world: *mut AnyObject = msg_send![class!(WKContentWorld), pageWorld];
            let _: () = msg_send![&*self.web, callAsyncJavaScript: &*ns_string(&body), arguments: &*arguments, inFrame: std::ptr::null_mut::<AnyObject>(), inContentWorld: world, completionHandler: &*block];
        }
        slot
    }

    fn navigate(&self, url: &str) -> bool {
        let Ok(text) = CString::new(url) else { return false };
        // SAFETY: main thread, live WKWebView, and NSURL/NSURLRequest are Foundation classes.
        unsafe {
            let Some(ns_url): Option<Retained<AnyObject>> = msg_send![class!(NSURL), URLWithString: &*ns_string(&text)] else { return false };
            let request: Retained<AnyObject> = msg_send![class!(NSURLRequest), requestWithURL: &*ns_url];
            let _: *mut AnyObject = msg_send![&*self.web, loadRequest: &*request];
        }
        true
    }

    fn current_url(&self) -> Option<String> {
        // SAFETY: main thread and a live WKWebView.
        unsafe {
            let url: *mut AnyObject = msg_send![&*self.web, URL];
            if url.is_null() { None } else { Some(string(msg_send![url, absoluteString])) }
        }
    }

    /// Returns a handle to flush GPUI's macOS layer presentation after `cx.update` releases its `App` borrow.
    #[cfg(feature = "automation")]
    pub fn present_flush(&self) -> PresentFlush {
        PresentFlush(self.web.clone())
    }

    /// What the e2e reads: the URL asked for, the URL the page is on, and whether AppKit is showing the view.
    #[cfg(feature = "automation")]
    pub fn state(&self) -> Value {
        // SAFETY: main thread and a live WKWebView.
        let shown = unsafe {
            let in_window: *mut AnyObject = msg_send![&*self.web, window];
            let hidden: bool = msg_send![&*self.web, isHiddenOrHasHiddenAncestor];
            !in_window.is_null() && !hidden
        };
        let current = self.current_url().map(|u| u.split('#').next().unwrap_or_default().to_string());
        json!({ "requested": self.url, "current": current, "shown": shown })
    }

    /// A real left click at (x, y) in window coordinates (top-left origin): AppKit mouse events handed to the web view,
    /// which passes them to the page the way it does a person's click. Going through the window instead would only
    /// bring a background window forward.
    #[cfg(feature = "automation")]
    pub fn click_at(&self, x: f64, y: f64) {
        // SAFETY: main thread, live WKWebView in a window; NSEvent and NSProcessInfo are AppKit and Foundation classes.
        unsafe {
            let window: *mut AnyObject = msg_send![&*self.web, window];
            if window.is_null() {
                return;
            }
            let content: *mut AnyObject = msg_send![window, contentView];
            let frame: CgRect = msg_send![content, frame];
            let at = CgPoint { x, y: frame.size.height - y };
            let number: isize = msg_send![window, windowNumber];
            let info: *mut AnyObject = msg_send![class!(NSProcessInfo), processInfo];
            for kind in [1usize, 2] {
                let now: f64 = msg_send![info, systemUptime];
                let event: *mut AnyObject = msg_send![class!(NSEvent), mouseEventWithType: kind, location: at, modifierFlags: 0usize, timestamp: now, windowNumber: number, context: std::ptr::null_mut::<AnyObject>(), eventNumber: 0isize, clickCount: 1isize, pressure: 1.0f32];
                if event.is_null() {
                    continue;
                }
                if kind == 1 {
                    let _: () = msg_send![&*self.web, mouseDown: event];
                } else {
                    let _: () = msg_send![&*self.web, mouseUp: event];
                }
            }
        }
    }
}

/// Forces GPUI's macOS `displayLayer:` -> `Window::present()` -> `native_views::apply_layout` even when another
/// window covers this one, so automation sees the web view unhidden without raising the window.
#[cfg(feature = "automation")]
pub struct PresentFlush(Retained<AnyObject>);

#[cfg(feature = "automation")]
impl PresentFlush {
    pub fn flush(self) {
        // SAFETY: main thread, live WKWebView. Must be called outside any gpui App/Window borrow.
        unsafe {
            let window: *mut AnyObject = msg_send![&*self.0, window];
            if window.is_null() {
                return;
            }
            let content: *mut AnyObject = msg_send![window, contentView];
            if content.is_null() {
                return;
            }
            let Some(gpui_view_cls) = AnyClass::get(c"GPUIView") else {
                return;
            };
            let subviews: *mut AnyObject = msg_send![content, subviews];
            if subviews.is_null() {
                return;
            }
            let count: usize = msg_send![subviews, count];
            for i in 0..count {
                let subview: *mut AnyObject = msg_send![subviews, objectAtIndex: i];
                let is_gpui: bool = !subview.is_null() && msg_send![subview, isKindOfClass: gpui_view_cls];
                if is_gpui {
                    let layer: *mut AnyObject = msg_send![subview, layer];
                    if !layer.is_null() {
                        let _: () = msg_send![layer, display];
                    }
                    break;
                }
            }
        }
    }
}

pub fn set_origin(origin: &str) {
    *ORIGIN.lock().unwrap() = origin.to_string();
}

/// Lets the web view follow T3 Code's redirect to `redirect` (the sign-in's loopback address), or stops letting it.
pub fn allow_redirect(redirect: Option<&str>) {
    *REDIRECT.lock().unwrap() = redirect.map(String::from);
}

/// Enables or disables external OAuth sign-in mode so third-party sign-in redirects stay inside the app's WKWebView.
pub fn set_oauth_mode(active: bool, origin: Option<&str>) {
    OAUTH_MODE.store(active, Ordering::Relaxed);
    *OAUTH_ORIGIN.lock().unwrap() = if active { origin.map(String::from) } else { None };
}

fn allowed_redirect(url: &str) -> bool {
    REDIRECT.lock().unwrap().as_deref().is_some_and(|r| url.starts_with(r))
}

fn allowed_oauth(url: &str) -> bool {
    if !OAUTH_MODE.load(Ordering::Relaxed) {
        return false;
    }
    if url.starts_with("https://") {
        return true;
    }
    OAUTH_ORIGIN.lock().unwrap().as_deref().is_some_and(|o| {
        if url == o || url.strip_prefix(o).is_some_and(|rest| rest.starts_with(['/', '?', '#'])) {
            return true;
        }
        // When testing against a local loopback room service, also keep local OAuth hops in-app.
        let origin_local = o.starts_with("http://127.0.0.1") || o.starts_with("http://localhost");
        origin_local && (url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:"))
    })
}

fn ns_string(text: &CStr) -> Retained<AnyObject> {
    // SAFETY: `text` is valid, nul-terminated UTF-8.
    unsafe { msg_send![class!(NSString), stringWithUTF8String: text.as_ptr()] }
}

/// # Safety
/// `ns` must be nil or an NSString.
unsafe fn string(ns: *mut AnyObject) -> String {
    if ns.is_null() {
        return String::new();
    }
    let text: *const c_char = unsafe { msg_send![ns, UTF8String] };
    if text.is_null() { String::new() } else { unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned() }
}

/// # Safety
/// `action` must be a WKNavigationAction.
unsafe fn request_url(action: *mut AnyObject) -> String {
    unsafe {
        let request: *mut AnyObject = msg_send![action, request];
        let url: *mut AnyObject = msg_send![request, URL];
        if url.is_null() { String::new() } else { string(msg_send![url, absoluteString]) }
    }
}

fn inside_t3(url: &str) -> bool {
    let origin = ORIGIN.lock().unwrap();
    let origin = origin.as_str();
    url == origin || url.strip_prefix(origin).is_some_and(|rest| rest.starts_with(['/', '?', '#']))
}

fn open_in_browser(url: &str) {
    eprintln!("webview external {url}");
    let Ok(text) = CString::new(url) else { return };
    // SAFETY: main thread (WebKit calls delegates there); NSURL and NSWorkspace are Foundation and AppKit classes.
    unsafe {
        let Some(ns_url): Option<Retained<AnyObject>> = msg_send![class!(NSURL), URLWithString: &*ns_string(&text)] else { return };
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        let _: bool = msg_send![workspace, openURL: &*ns_url];
    }
}

/// Sends links that leave T3 Code (other sites, and anything that asks for a new window) to the system browser.
fn link_delegate() -> Retained<AnyObject> {
    extern "C" fn decide_policy(_: &AnyObject, _: Sel, _: *mut AnyObject, action: *mut AnyObject, decide: *mut Block<dyn Fn(isize)>) {
        const CANCEL: isize = 0;
        const ALLOW: isize = 1;
        // SAFETY: WebKit passes a live WKNavigationAction and decision block.
        unsafe {
            let frame: *mut AnyObject = msg_send![action, targetFrame];
            // A missing target frame is a new-window request; `create_web_view` handles those.
            let main_frame = !frame.is_null() && msg_send![frame, isMainFrame];
            let url = request_url(action);
            let leaves = main_frame
                && (url.starts_with("http://") || url.starts_with("https://"))
                && !inside_t3(&url)
                && !allowed_redirect(&url)
                && !allowed_oauth(&url);
            if leaves {
                open_in_browser(&url);
            }
            (*decide).call((if leaves { CANCEL } else { ALLOW },));
        }
    }

    extern "C" fn create_web_view(_: &AnyObject, _: Sel, _: *mut AnyObject, _: *mut AnyObject, action: *mut AnyObject, _: *mut AnyObject) -> *mut AnyObject {
        // SAFETY: WebKit passes a live WKNavigationAction.
        let url = unsafe { request_url(action) };
        if url.starts_with("http://") || url.starts_with("https://") {
            open_in_browser(&url);
        }
        std::ptr::null_mut()
    }

    static CLASS: OnceLock<&'static AnyClass> = OnceLock::new();
    let class = CLASS.get_or_init(|| {
        let mut builder = ClassBuilder::new(c"CollabCoreThreadLinks", class!(NSObject)).expect("the class is only registered here");
        // SAFETY: the functions match -webView:decidePolicyForNavigationAction:decisionHandler: and
        // -webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:.
        unsafe {
            builder.add_method(sel!(webView:decidePolicyForNavigationAction:decisionHandler:), decide_policy as extern "C" fn(_, _, _, _, _));
            builder.add_method(sel!(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:), create_web_view as extern "C" fn(_, _, _, _, _, _) -> _);
        }
        builder.register()
    });
    // SAFETY: the class derives from NSObject.
    unsafe {
        let delegate: Allocated<AnyObject> = msg_send![*class, alloc];
        msg_send![delegate, init]
    }
}
