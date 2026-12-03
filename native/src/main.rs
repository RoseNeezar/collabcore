mod app;
#[cfg(feature = "automation")]
mod automation;
mod board;
mod room;
mod store;
mod t3;
mod ui;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;

fn main() {
    let env = |k: &str, default: &str| std::env::var(k).unwrap_or(default.into()).trim_end_matches('/').to_string();
    let cfg = app::Config {
        data_dir: store::data_dir(),
        room_url: env("COLLABCORE_ROOM_URL", "http://127.0.0.1:8787"),
        t3_origin: env("T3_ORIGIN", "http://127.0.0.1:3773"),
    };
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        Theme::update(cx, |t| {
            t.background = ui::c(0x1c1d21);
            t.foreground = ui::c(0xececf0);
            t.border = ui::c(0x34353c);
            t.input = ui::c(0x34353c);
            t.ring = ui::c(0xa5a3ff);
            t.caret = ui::c(0xececf0);
            t.muted_foreground = ui::c(0x9a9ca6);
            t.popover = ui::c(0x1c1d21);
            t.font_size = px(14.);
        });
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions { title: Some("CollabCore".into()), ..Default::default() }),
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
