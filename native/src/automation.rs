// Env-gated e2e hook (feature "automation" + COLLABCORE_AUTOMATION=1): reads commands from stdin and drives the
// real window with gpui-kit's pointer/keyboard simulation, then answers one `@@ <json>` line per command.
use crate::app::CollabCore;
use crate::webview::PresentFlush;
use futures::StreamExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::*;
use serde_json::{Value, json};
use std::io::Write;

pub fn start(window: AnyWindowHandle, app: Entity<CollabCore>, cx: &mut App) {
    // An app relaunched by the updater (`open -n`) has /dev/null for stdin: it runs on without the protocol.
    use std::os::unix::fs::MetadataExt;
    let rdev = |p| std::fs::metadata(p).map(|m| m.rdev()).ok();
    if rdev("/dev/stdin").is_some_and(|d| Some(d) == rdev("/dev/null")) {
        return;
    }
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines() {
            let Ok(line) = line else { break };
            if tx.unbounded_send(line).is_err() {
                break;
            }
        }
    });
    cx.spawn(async move |cx| {
        while let Some(line) = rx.next().await {
            let trimmed = line.trim();
            let reply = match trimmed.strip_prefix("web-find ") {
                _ if trimmed == "web-text" => web_text(&app, cx).await,
                Some(text) => web_find(text, &app, cx).await,
                None => {
                    let (reply, flush) = cx.update(|cx| run(trimmed, window, &app, cx));
                    if let Some(flush) = flush {
                        flush.flush();
                    }
                    reply
                }
            };
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "@@ {reply}");
            let _ = out.flush();
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// Where the web view's first button, radio or label whose text starts with `text` sits, relative to the web view
/// (CSS pixels, which are points here), scrolled into view first. `web-click` does the clicking.
async fn web_find(text: &str, app: &Entity<CollabCore>, cx: &mut AsyncApp) -> Value {
    let script = format!(
        "const want = {};
         const el = [...document.querySelectorAll('button, [role=radio], label')].find((e) => e.innerText.trim().startsWith(want));
         if (!el) return '';
         el.scrollIntoView({{ block: 'center' }});
         const r = el.getBoundingClientRect();
         const checked = el.matches('[aria-checked=true]') || !!el.querySelector('[aria-checked=true]');
         return JSON.stringify({{ rect: [r.x, r.y, r.width, r.height], disabled: !!el.disabled || el.getAttribute('aria-disabled') === 'true', checked }});",
        Value::String(text.to_string())
    );
    let Some(pending) = cx.update(|cx| app.read(cx).thread_view.as_ref().map(|v| v.eval(&script))) else { return json!({"ok": false, "error": "no web view"}) };
    for _ in 0..100 {
        if let Some(found) = pending.lock().unwrap().take() {
            return match serde_json::from_str::<Value>(&found) {
                Ok(v) => json!({"ok": true, "rect": v["rect"], "disabled": v["disabled"], "checked": v["checked"]}),
                Err(_) => json!({"ok": false, "error": format!("nothing reading {text}")}),
            };
        }
        cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
    }
    json!({"ok": false, "error": "the page didn't answer"})
}

/// The text the page in the web view shows.
async fn web_text(app: &Entity<CollabCore>, cx: &mut AsyncApp) -> Value {
    let Some(pending) = cx.update(|cx| app.read(cx).thread_view.as_ref().map(|v| v.eval("return document.body.innerText + (document.hidden ? '\\n[hidden]' : '')"))) else { return json!({"ok": false, "error": "no web view"}) };
    let text = crate::app::answer(pending, cx).await;
    json!({"ok": text.is_some(), "text": text})
}

fn id(name: &str) -> ElementId {
    ElementId::Name(name.to_string().into())
}

fn run(line: &str, window: AnyWindowHandle, app: &Entity<CollabCore>, cx: &mut App) -> (Value, Option<PresentFlush>) {
    let (cmd, arg) = line.split_once(' ').unwrap_or((line, ""));
    let result = window.update(cx, |_, window, cx| -> Value {
        match cmd {
            "state" => app.read(cx).automation_state(cx),
            "click" | "bounds" => {
                window.render_frame(cx);
                let Some(el) = window.try_find(id(arg)) else { return json!({"ok": false, "error": format!("no element {arg}")}) };
                let b = el.bounds();
                if cmd == "click" {
                    window.click(id(arg), cx);
                }
                json!({"ok": true, "bounds": [f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height)]})
            }
            "input" => {
                window.input(arg, cx);
                json!({"ok": true})
            }
            // key <keystroke>: one key press through the window's key bindings, e.g. "key cmd-v".
            "key" => match Keystroke::parse(Box::leak(arg.trim().to_string().into_boxed_str())) {
                Ok(ks) => json!({"ok": true, "handled": window.dispatch_keystroke(ks, cx)}),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            },
            // clipboard <text>: what Cmd+V reads while COLLABCORE_NO_CLIPBOARD keeps the real clipboard out of tests.
            "clipboard" => {
                let text = arg.to_string();
                app.update(cx, |s, _| s.paste.test_clipboard = Some(text));
                json!({"ok": true})
            }
            "drag" => {
                let n: Vec<f32> = arg.split_whitespace().filter_map(|v| v.parse().ok()).collect();
                if n.len() != 4 {
                    return json!({"ok": false, "error": "drag x1 y1 x2 y2"});
                }
                window.drag(point(px(n[0]), px(n[1])), point(px(n[2]), px(n[3])), cx);
                json!({"ok": true})
            }
            "scroll" => {
                let n: Vec<f32> = arg.split_whitespace().filter_map(|v| v.parse().ok()).collect();
                if n.len() != 4 {
                    return json!({"ok": false, "error": "scroll x y dx dy"});
                }
                let event = ScrollEvent { position: point(px(n[0]), px(n[1])), delta: ScrollDelta::Pixels(point(px(n[2]), px(n[3]))), ..Default::default() };
                window.dispatch_event(event.to_platform_input(), cx);
                json!({"ok": true})
            }
            // right-click x y: a press of the right button, e.g. on a node of the tree.
            "right-click" => {
                let n: Vec<f32> = arg.split_whitespace().filter_map(|v| v.parse().ok()).collect();
                if n.len() != 2 {
                    return json!({"ok": false, "error": "right-click x y"});
                }
                window.dispatch_event(MouseDownEvent { button: MouseButton::Right, position: point(px(n[0]), px(n[1])), click_count: 1, ..Default::default() }.to_platform_input(), cx);
                json!({"ok": true})
            }
            "resize" => {
                let n: Vec<f32> = arg.split_whitespace().filter_map(|v| v.parse().ok()).collect();
                if n.len() != 2 {
                    return json!({"ok": false, "error": "resize width height"});
                }
                window.resize(size(px(n[0]), px(n[1])));
                json!({"ok": true})
            }
            // picture <path>: the window as a PNG, without the web view. It also works on a locked Mac.
            "picture" => {
                window.render_frame(cx);
                match window.render_to_image().map(|img| img.save(arg.trim())) {
                    Ok(Ok(())) => json!({"ok": true}),
                    other => json!({"ok": false, "error": format!("{other:?}")}),
                }
            }
            // reveal <node id>: brings a node of the tree into view, as opening its panel does.
            "reveal" => {
                let id = arg.trim().to_string();
                app.update(cx, |s, cx| {
                    s.tree.reveal = Some(id);
                    cx.notify();
                });
                json!({"ok": true})
            }
            "web-click" => {
                let n: Vec<f64> = arg.split_whitespace().filter_map(|v| v.parse().ok()).collect();
                let Some(view) = app.read(cx).thread_view.as_ref().filter(|_| n.len() == 2) else { return json!({"ok": false, "error": "web-click x y (needs the web view)"}) };
                view.click_at(n[0], n[1]);
                json!({"ok": true})
            }
            "add-file" => {
                let path = std::path::PathBuf::from(arg.trim());
                let card_id = app.read(cx).selected.clone();
                let Some(card_id) = card_id else {
                    return json!({"ok": false, "error": "add-file needs a selected thread"});
                };
                match app.update(cx, |s, cx| s.add_context_file_from_path(&card_id, &path, cx)) {
                    Ok(id) => json!({"ok": true, "id": id}),
                    Err(error) => json!({"ok": false, "error": error}),
                }
            }
            // folder <path>: the same as choosing that code folder in the native picker, which can't be driven.
            "folder" => {
                let path = std::path::PathBuf::from(arg.trim());
                app.update(cx, |s, cx| s.use_project_folder(path, cx));
                json!({"ok": true})
            }
            // add-screen <path>: the same as dropping a screen image on the tree.
            "add-screen" => {
                let path = std::path::PathBuf::from(arg.trim());
                match app.update(cx, |s, cx| s.add_screen_image(path, None, cx)) {
                    Ok(key) => json!({"ok": true, "id": key}),
                    Err(error) => json!({"ok": false, "error": error}),
                }
            }
            // add-email <path>: the same as dropping an email thread file on the tree.
            "add-email" => {
                let path = std::path::PathBuf::from(arg.trim());
                match app.update(cx, |s, cx| s.add_email_file(path, cx)) {
                    Ok(id) => json!({"ok": true, "id": id}),
                    Err(error) => json!({"ok": false, "error": error}),
                }
            }
            _ => json!({"ok": false, "error": format!("unknown command {cmd}")}),
        }
    });
    let flush = matches!(cmd, "bounds" | "click")
        .then(|| app.read(cx).thread_view.as_ref().map(|v| v.present_flush()))
        .flatten();
    (result.unwrap_or_else(|e| json!({"ok": false, "error": e.to_string()})), flush)
}
