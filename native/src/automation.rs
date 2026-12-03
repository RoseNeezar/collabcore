// Env-gated e2e hook (feature "automation" + COLLABCORE_AUTOMATION=1): reads commands from stdin and drives the
// real window with gpui-kit's pointer/keyboard simulation, then answers one `@@ <json>` line per command.
use crate::app::CollabCore;
use futures::StreamExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::*;
use serde_json::{Value, json};
use std::io::Write;

pub fn start(window: AnyWindowHandle, app: Entity<CollabCore>, cx: &mut App) {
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
            let reply = cx.update(|cx| run(line.trim(), window, &app, cx));
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "@@ {reply}");
            let _ = out.flush();
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

fn id(name: &str) -> ElementId {
    ElementId::Name(name.to_string().into())
}

fn run(line: &str, window: AnyWindowHandle, app: &Entity<CollabCore>, cx: &mut App) -> Value {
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
            "press" => {
                window.press(arg, cx);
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
                    return json!({"ok": false, "error": "scroll x y dx dy [cmd]"});
                }
                let modifiers = Modifiers { platform: arg.ends_with(" cmd"), ..Default::default() };
                let event = ScrollEvent { position: point(px(n[0]), px(n[1])), delta: ScrollDelta::Pixels(point(px(n[2]), px(n[3]))), modifiers, ..Default::default() };
                window.dispatch_event(event.to_platform_input(), cx);
                json!({"ok": true})
            }
            "quit" => {
                cx.quit();
                json!({"ok": true})
            }
            _ => json!({"ok": false, "error": format!("unknown command {cmd}")}),
        }
    });
    result.unwrap_or_else(|e| json!({"ok": false, "error": e.to_string()}))
}
