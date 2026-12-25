// Test builds only: connecting to a T3 Code that the e2e harness names with T3_ORIGIN, through its pairing link and its
// approval page. The shipped app runs and signs in to its own engine (engine.rs) and never asks for either.
use crate::app::{CollabCore, Connection, NOT_RUNNING, answer};
use crate::t3::{self, SignIn, T3Status};
use crate::ui::*;
use crate::webview::{self, Probe};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::TestSupportExt;
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const LINK_EXPIRED: &str = "That link has expired or was already used. Create a new one in T3 Code.";
const NO_AUTO_LINK: &str = "Could not create a link automatically. Paste one from T3 Code.";

/// A pairing code from the T3 Code command on this machine (`~/.t3/bin/t3`, or COLLABCORE_T3_CLI).
fn create_link(origin: &str) -> Option<String> {
    let cli = std::env::var_os("COLLABCORE_T3_CLI").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".t3/bin/t3"));
    t3::create_pairing(std::process::Command::new(cli), origin).map(|(code, _)| code)
}

/// The pairing code from a link T3 Code made (`…/pair#token=CODE`), or the code on its own.
fn pairing_code(text: &str) -> Option<String> {
    let code = match text.split_once("token=") {
        Some((_, rest)) => rest.split(['&', '#']).next().unwrap_or_default(),
        None => text,
    };
    (!code.is_empty() && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')).then(|| code.to_string())
}

impl CollabCore {
    /// Ends any connect attempt in progress and starts a new one.
    fn new_attempt(&mut self) -> Arc<AtomicBool> {
        self.connect_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.connect_cancel = cancel.clone();
        cancel
    }

    /// Connect, Reconnect: when the web view is still signed in to T3 Code this goes straight to T3 Code's approval
    /// page; otherwise the connect screen asks for a link.
    pub fn connect_by_hand(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.connection.connecting() {
            return;
        }
        let cancel = self.new_attempt();
        // The session page is enough for the probe: loading T3 Code's app here is slower, and its own routing (to a
        // new draft) can land after, and replace, the approval page.
        if let Err(e) = self.prewarm_web_view(window, cx) {
            return self.toast(format!("Couldn't show T3 Code here: {e}"), cx);
        }
        // When returning with an existing client registration, start OAuth discovery + loopback bind in parallel
        // with the web view's session probe so approval opens as soon as sign-in is confirmed.
        let prefetched = self.t3.has_connected_before().then(|| {
            let t3 = self.t3.clone();
            cx.background_executor().spawn(async move { t3.begin_sign_in() })
        });
        self.connection = Connection::Pairing;
        cx.notify();
        self.await_sign_in(cancel, 0., false, prefetched, cx);
    }

    /// Opens a `/pair` URL for `code` in the existing web view and waits for sign-in to complete.
    fn open_pair_code(&mut self, code: &str, cancel: Arc<AtomicBool>, cx: &mut Context<Self>) {
        let origin = self.t3.origin();
        let since = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.);
        // The query makes this a new page load even when the view is already on /pair (a change to the #fragment alone
        // would not reload, and T3 Code reads the token when the page loads).
        if let Some(view) = self.thread_view.as_mut() {
            view.open(&format!("{origin}/pair?attempt={since}#token={code}"), &format!("{origin}/pair#token=(hidden)"));
            self.connection = Connection::Pairing;
            self.await_sign_in(cancel, since, true, None, cx);
        }
    }

    /// The connect screen's Connect: takes the whole link or just its code and opens it in the web view, which signs
    /// the web view in to T3 Code.
    pub fn submit_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.connection, Connection::NeedsLink { .. }) {
            return;
        }
        let text = self.inputs.t3_link.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.inputs.t3_link.update(cx, |s, cx| s.set_value("", window, cx));
        let Some(code) = pairing_code(&text) else {
            self.connection = Connection::NeedsLink { error: Some(LINK_EXPIRED.into()) };
            return cx.notify();
        };
        let cancel = self.new_attempt();
        if let Err(e) = self.web_view(window, cx) {
            return self.toast(format!("Couldn't show T3 Code here: {e}"), cx);
        }
        self.open_pair_code(&code, cancel, cx);
        cx.notify();
    }

    /// The web view is not signed in: asks T3 Code's own command for a pairing link and opens it, as a pasted one would
    /// be. When that fails the connect screen asks for a pasted link instead.
    fn pair_automatically(&mut self, cancel: Arc<AtomicBool>, cx: &mut Context<Self>) {
        let origin = self.t3.origin();
        let created = cx.background_executor().spawn(async move { create_link(&origin) });
        cx.spawn(async move |this, cx| {
            let code = created.await;
            this.update(cx, |s, cx| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                match code {
                    Some(code) if s.thread_view.is_some() => s.open_pair_code(&code, cancel, cx),
                    _ => s.connection = Connection::NeedsLink { error: Some(NO_AUTO_LINK.into()) },
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks T3 Code's page in the web view whether it is signed in, until it is (then approval follows), it shows an
    /// error (a used or expired link), or time runs out. Only pages that started loading after `since` count.
    fn await_sign_in(&mut self, cancel: Arc<AtomicBool>, since: f64, pasted: bool, prefetched: Option<Task<Result<(String, SignIn), String>>>, cx: &mut Context<Self>) {
        let origin = self.t3.origin();
        let t3 = self.t3.clone();
        cx.spawn(async move |this, cx| {
            let deadline = Instant::now() + Duration::from_secs(12);
            let mut first = true;
            let mut pair_doc: Option<f64> = None;
            let outcome: Result<(), Option<String>> = loop {
                if !std::mem::take(&mut first) {
                    cx.background_executor().timer(Duration::from_millis(20)).await;
                }
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(pending) = this.update(cx, |s, _| s.thread_view.as_ref().filter(|v| v.on_t3()).map(|v| v.probe())) else { return };
                let probe = match pending {
                    Some(p) => answer(p, cx).await.and_then(|text| serde_json::from_str::<Probe>(&text).ok()),
                    None => None,
                };
                if let Some(p) = probe.filter(|p| p.origin == origin && p.since >= since) {
                    let on_pair = p.path.starts_with("/pair") || p.nav_path.starts_with("/pair");
                    if on_pair {
                        pair_doc.get_or_insert(p.since);
                    }
                    // After /pair exchanges the token, T3 Code replaces history with "/" and calls
                    // window.location.reload(). Wait until that reload has committed a non-/pair document so it
                    // cannot cancel /connect-agent.
                    let settled = !on_pair && (!pasted || pair_doc.is_none_or(|t| p.since > t));
                    if p.signed_in && settled {
                        break Ok(());
                    }
                    if !pasted && !p.signed_in {
                        break Err(None);
                    }
                    if p.path.starts_with("/pair") && !p.alert.trim().is_empty() {
                        break Err(Some(LINK_EXPIRED.into()));
                    }
                }
                if Instant::now() > deadline {
                    let reachable = cx.background_executor().spawn({
                        let t3 = t3.clone();
                        async move { t3.reachable() }
                    });
                    break Err(Some(if !reachable.await { NOT_RUNNING.into() } else if pasted { LINK_EXPIRED.into() } else { "T3 Code didn't answer. Try again.".into() }));
                }
            };
            this.update(cx, |s, cx| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                match outcome {
                    Ok(()) => s.begin_approval(cancel, prefetched, cx),
                    Err(None) => s.pair_automatically(cancel, cx),
                    Err(error) => s.connection = Connection::NeedsLink { error },
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Opens T3 Code's approval page in the web view. The user picks what CollabCore may do and approves there; T3 Code
    /// then redirects to the loopback address, where the sign-in picks up the code and trades it for a token.
    fn begin_approval(&mut self, cancel: Arc<AtomicBool>, prefetched: Option<Task<Result<(String, SignIn), String>>>, cx: &mut Context<Self>) {
        self.connection = Connection::AwaitingApproval;
        let t3 = self.t3.clone();
        let begin = prefetched.unwrap_or_else(|| {
            let t3 = t3.clone();
            cx.background_executor().spawn(async move { t3.begin_sign_in() })
        });
        cx.spawn(async move |this, cx| {
            let sign_in = match begin.await {
                Ok((url, sign_in)) => {
                    let redirect = sign_in.redirect().to_string();
                    let opened = this.update(cx, |s, _| {
                        if cancel.load(Ordering::Relaxed) {
                            return false;
                        }
                        webview::allow_redirect(Some(&redirect));
                        if let Some(view) = s.thread_view.as_mut() {
                            view.open(&url, &url);
                        }
                        true
                    });
                    if !matches!(opened, Ok(true)) {
                        return;
                    }
                    sign_in
                }
                Err(e) => {
                    this.update(cx, |s, cx| {
                        if !cancel.load(Ordering::Relaxed) {
                            s.connection = s.from_status(T3Status::Offline(e));
                            cx.notify();
                        }
                    })
                    .ok();
                    return;
                }
            };
            let result = cx
                .background_executor()
                .spawn({
                    let cancel = cancel.clone();
                    async move { t3.finish_sign_in(sign_in, &cancel).map(|_| t3.connect()) }
                })
                .await;
            this.update(cx, |s, cx| {
                webview::allow_redirect(None);
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                s.connection = match result {
                    Ok(status) => s.from_status(status),
                    Err(e) if e == "access_denied" => {
                        s.toast("CollabCore wasn't approved. Connect again when you're ready.", cx);
                        Connection::Disconnected
                    }
                    Err(e) => Connection::Failed { reason: format!("Couldn't connect T3 Code: {e}") },
                };
                s.ensure_watching();
                let _ = s.poll_wake.unbounded_send(());
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Cancel on the connect screen or the rail: stops the attempt and leaves the web view's approval page.
    pub fn cancel_connect(&mut self, cx: &mut Context<Self>) {
        self.connect_cancel.store(true, Ordering::Relaxed);
        webview::allow_redirect(None);
        if let Some(view) = self.thread_view.as_mut() {
            view.open("about:blank", "about:blank");
        }
        self.connection = Connection::Checking;
        cx.notify();
    }

    /// Try again after T3 Code was unreachable.
    pub fn retry_t3(&mut self, cx: &mut Context<Self>) {
        self.connection = Connection::Checking;
        cx.notify();
        let t3 = self.t3.clone();
        let task = cx.background_executor().spawn(async move { t3.connect() });
        cx.spawn(async move |this, cx| {
            let status = task.await;
            this.update(cx, |s, cx| {
                if s.connection == Connection::Checking {
                    s.connection = s.from_status(status);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The connect screen: a link from T3 Code signs CollabCore's web view in, then T3 Code's own approval page asks
    /// what CollabCore may do. Covers everything under the title bar.
    pub fn render_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scrim = div().id("connect").occlude().absolute().top(px(HEADER_H)).left_0().right_0().bottom_0().bg(c(GROUND)).flex().flex_col();
        let cancel = button("connect-cancel", "Cancel", Kind::Secondary, false, cx.listener(|s, _, _, cx| s.cancel_connect(cx)));
        if self.connection == Connection::AwaitingApproval {
            let view = match self.web_view(window, cx) {
                Ok(view) => view.native.clone().into_any_element(),
                Err(e) => div().p(px(24.)).text_color(c(MUTED)).child(format!("Couldn't show the thread here: {e}")).into_any_element(),
            };
            return scrim
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .px(px(20.))
                        .py(px(12.))
                        .border_b_1()
                        .border_color(c(LINE))
                        .child(div().id("connect-title").text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child("Choose what CollabCore may do, then approve.").test_support())
                        .child(cancel),
                )
                .child(div().id("connect-view").flex_1().min_h_0().child(view).test_support());
        }
        let pairing = self.connection == Connection::Pairing;
        let error = match &self.connection {
            Connection::NeedsLink { error } => error.clone(),
            _ => None,
        };
        let empty = blank(&self.inputs.t3_link, cx);
        scrim.items_center().justify_center().child(dots(1., point(0., 0.))).child(
            modal_card("Connect your T3 Code", 460., 24., 14., 20.)
                .child(div().text_color(c(MUTED)).child("In T3 Code, open Settings → Sharing & access → Authorized clients → Create link. Then paste the link here."))
                .child(text_input("in-t3-link", &self.inputs.t3_link))
                .when_some(error, |d, e| d.child(div().id("connect-error").text_color(c(TEXT)).child(e).test_support()))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(button("t3-link-connect", if pairing { "Connecting…" } else { "Connect" }, Kind::Primary, empty || pairing, cx.listener(|s, _, window, cx| s.submit_link(window, cx))))
                        .child(cancel),
                ),
        )
    }
}
