mod app;
#[cfg(feature = "automation")]
mod automation;
mod board;
mod context_adapter;
mod mcp;
mod room;
mod sharing;
mod store;
mod t3;
mod ui;
mod webview;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;

fn main() {
    let env = |k: &str, default: &str| std::env::var(k).unwrap_or(default.into()).trim_end_matches('/').to_string();
    let cfg = app::Config {
        data_dir: store::data_dir(),
        room_url: env("COLLABCORE_ROOM_URL", "https://collabcore-room.rforlyffe.workers.dev"),
        t3_origin: env("T3_ORIGIN", "http://127.0.0.1:3773"),
    };
    gpui_kit::application().run(move |cx| {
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
            ..Default::default()
        };
        let (_window, _view) = gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| app::CollabCore::new(cfg, window, cx))).expect("open window");
        #[cfg(feature = "automation")]
        if std::env::var_os("COLLABCORE_AUTOMATION").is_some() {
            automation::start(_window, _view, cx);
        }
        cx.activate(true);
    });
}
