mod app;
#[cfg(feature = "automation")]
mod automation;
mod board;
mod chrome;
#[cfg(feature = "automation")]
mod connect;
mod context_adapter;
mod context_flow;
mod email;
mod engine;
mod figma;
mod import;
mod import_ui;
mod ledger;
mod ledger_ui;
mod map_ui;
mod maps;
mod nav_ui;
mod paste;
mod skill;
mod mcp;
mod proposal_ui;
mod proposals;
mod pull_server;
mod relay;
mod room;
mod screen_ui;
mod screens;
mod sharing;
mod store;
mod t3;
mod tree;
mod tree_ui;
mod ui;
mod update;
mod webview;
mod worktree;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;

fn main() {
    let env = |k: &str, default: &str| std::env::var(k).unwrap_or(default.into()).trim_end_matches('/').to_string();
    let cfg = app::Config {
        data_dir: store::data_dir(),
        room_url: env("COLLABCORE_ROOM_URL", "https://collabcore-room.rforlyffe.workers.dev"),
        test_t3: cfg!(feature = "automation").then(|| std::env::var("T3_ORIGIN").ok()).flatten().map(|o| o.trim_end_matches('/').to_string()),
    };
    gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        Theme::update(cx, |t| {
            t.background = ui::c(0x1b1e25);
            t.foreground = ui::c(0xeceae4);
            t.border = ui::c(0x2e3340);
            t.input = ui::c(0x2e3340);
            t.ring = ui::c(0x9aa1ae);
            t.caret = ui::c(0xeceae4);
            t.muted_foreground = ui::c(0x9aa1ae);
            t.popover = ui::c(0x1b1e25);
            t.font_size = px(13.);
        });
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        // Cmd+V on the map pastes a link; a focused text field keeps its own Cmd+V (its binding is more specific).
        cx.bind_keys([KeyBinding::new("cmd-v", paste::PasteLink, None), KeyBinding::new("escape", nav_ui::GoBack, None), KeyBinding::new("cmd-[", nav_ui::GoBack, None)]);
        // e2e runs share the machine with a person at work: no Dock icon, no activation, no key window.
        #[cfg(feature = "automation")]
        let quiet = std::env::var_os("COLLABCORE_AUTOMATION").is_some();
        #[cfg(not(feature = "automation"))]
        let quiet = false;
        if quiet {
            cx.set_activation_policy(ActivationPolicy::Accessory);
        }
        // The header row is the title bar: AppKit draws only the traffic lights, and the header moves the window.
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("CollabCore".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(14.), px(12.))),
            }),
            app_owns_titlebar_drag: true,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1280.), px(820.)), cx))),
            window_min_size: Some(size(px(900.), px(560.))),
            focus: !quiet,
            ..Default::default()
        };
        let (_window, _view) = gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| app::CollabCore::new(cfg, window, cx))).expect("open window");
        let view = _view.clone();
        cx.on_action(move |_: &paste::PasteLink, cx| view.update(cx, |s, cx| s.paste_shortcut(cx)));
        let view = _view.clone();
        cx.on_action(move |_: &nav_ui::GoBack, cx| view.update(cx, |s, cx| s.go_back(cx)));
        #[cfg(feature = "automation")]
        if std::env::var_os("COLLABCORE_AUTOMATION").is_some() {
            automation::start(_window, _view, cx);
        }
        if !quiet {
            cx.activate(true);
        }
    });
}
