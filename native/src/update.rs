//! Self-update. At launch and every 6 hours the app asks GitHub for the latest release; when it is newer, the rail
//! shows "Restart to update", which swaps the running .app bundle for the new one and relaunches it.
use crate::app::CollabCore;
use crate::ui::{Kind, TEXT, button, c};
use gpui_kit::TestSupportExt;
use gpui_kit::*;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const LATEST_URL: &str = "https://api.github.com/repos/RoseNeezar/collabcore/releases/latest";
const ASSET: &str = "CollabCore-arm64.zip";

/// The version this binary was built as: bundle.sh passes COLLABCORE_VERSION, plain cargo builds use Cargo.toml.
pub fn own_version() -> &'static str {
    option_env!("COLLABCORE_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}

#[derive(Clone)]
pub struct Update {
    pub version: String,
    url: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// The .app bundle this binary runs from, if any.
fn running_app() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let app = exe.parent()?.parent()?.parent()?;
    (app.extension()? == "app").then(|| app.to_path_buf())
}

/// Where to look for releases. Tests point COLLABCORE_UPDATE_URL at a fake; otherwise only a shipped .app checks.
fn check_url() -> Option<String> {
    if let Ok(url) = std::env::var("COLLABCORE_UPDATE_URL") {
        return Some(url);
    }
    (!cfg!(feature = "automation") && running_app().is_some()).then(|| LATEST_URL.into())
}

fn parse(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.trim_start_matches('v').split('.').map(|p| p.parse().ok());
    Some((it.next()??, it.next()??, it.next()??))
}

/// A GET with a generic User-Agent and nothing that identifies the user.
fn get(url: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
    let res = crate::t3::http().get(url).header("User-Agent", "CollabCore-updater").call().map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("{url}: HTTP {}", res.status()));
    }
    Ok(res)
}

fn latest(url: &str) -> Result<Option<Update>, String> {
    let rel: Release = get(url)?.body_mut().read_json().map_err(|e| e.to_string())?;
    let newer = parse(&rel.tag_name).zip(parse(own_version())).is_some_and(|(new, own)| new > own);
    let asset = rel.assets.into_iter().find(|a| a.name == ASSET);
    Ok(asset.filter(|_| newer).map(|a| Update { version: rel.tag_name.trim_start_matches('v').into(), url: a.browser_download_url }))
}

/// Downloads the update next to the running bundle, checks it, and swaps it in. Returns the bundle path.
fn install(u: &Update) -> Result<PathBuf, String> {
    let app = running_app().ok_or("Can't update: CollabCore is not running from an app bundle")?;
    let dir = app.parent().ok_or("Can't update: no folder")?;
    let stage = dir.join(format!(".CollabCore-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir(&stage).map_err(|e| format!("Can't update: {} is not writable ({e})", dir.display()))?;
    let res = swap(u, &app, &stage);
    let _ = std::fs::remove_dir_all(&stage);
    res.map(|()| app)
}

fn swap(u: &Update, app: &Path, stage: &Path) -> Result<(), String> {
    let zip = stage.join(ASSET);
    let mut file = std::fs::File::create(&zip).map_err(|e| e.to_string())?;
    std::io::copy(&mut get(&u.url)?.body_mut().as_reader(), &mut file).map_err(|e| format!("Download failed: {e}"))?;
    let out = stage.join("x");
    let ok = Command::new("/usr/bin/ditto").args(["-x", "-k"]).arg(&zip).arg(&out).status().is_ok_and(|s| s.success());
    let new = out.join("CollabCore.app");
    if !ok || !new.is_dir() {
        return Err("The update could not be unpacked".into());
    }
    let plist = new.join("Contents/Info.plist");
    let got = Command::new("/usr/libexec/PlistBuddy").args(["-c", "Print :CFBundleShortVersionString"]).arg(&plist).output().map_err(|e| e.to_string())?;
    let got = String::from_utf8_lossy(&got.stdout).trim().to_string();
    if got != u.version {
        return Err(format!("The update is version {got}, expected {}", u.version));
    }
    let _ = Command::new("/usr/bin/xattr").args(["-dr", "com.apple.quarantine"]).arg(&new).status();
    let old = stage.join("old.app");
    std::fs::rename(app, &old).map_err(|e| format!("Can't replace {}: {e}", app.display()))?;
    if let Err(e) = std::fs::rename(&new, app) {
        let _ = std::fs::rename(&old, app);
        return Err(format!("Can't replace {}: {e}", app.display()));
    }
    Ok(())
}

fn relaunch(app: &Path) -> Result<(), String> {
    let mut cmd = Command::new("/usr/bin/open");
    cmd.arg("-n");
    // Carries a custom data folder or room (and a test's whole setup) over to the new process.
    for (k, v) in std::env::vars().filter(|(k, _)| k.starts_with("COLLABCORE_") || k == "T3_ORIGIN") {
        cmd.arg("--env").arg(format!("{k}={v}"));
    }
    // e2e runs share the machine with a person at work: the relaunch stays in the background.
    if std::env::var_os("COLLABCORE_AUTOMATION").is_some() {
        cmd.arg("-g");
    }
    let ok = cmd.arg(app).status().is_ok_and(|s| s.success());
    ok.then_some(()).ok_or_else(|| "Updated, but could not restart. Open CollabCore again.".into())
}

impl CollabCore {
    pub fn start_update_checks(&mut self, cx: &mut Context<Self>) {
        let Some(url) = check_url() else { return };
        cx.spawn(async move |this, cx| {
            loop {
                let u = url.clone();
                let res = cx.background_executor().spawn(async move { latest(&u) }).await;
                if let Err(e) = &res {
                    eprintln!("update check: {e}");
                }
                let alive = this.update(cx, |s, cx| {
                    if let Ok(Some(u)) = res {
                        s.update = Some(u);
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(6 * 60 * 60)).await;
            }
        })
        .detach();
    }

    pub fn restart_to_update(&mut self, cx: &mut Context<Self>) {
        let Some(u) = self.update.clone().filter(|_| !self.update_busy) else { return };
        self.update_busy = true;
        cx.notify();
        let task = cx.background_executor().spawn(async move { install(&u).and_then(|app| relaunch(&app)) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |s, cx| match res {
                Ok(()) => cx.quit(),
                Err(e) => {
                    s.update_busy = false;
                    s.toast(e, cx);
                }
            });
        })
        .detach();
    }

    /// The header control, on every screen, while a newer release is waiting.
    pub fn render_update_control(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let u = self.update.as_ref()?;
        let label = if self.update_busy { "Updating…" } else { "Restart to update" };
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().id("update-line").text_size(px(12.)).text_color(c(TEXT)).child(format!("Update available (v{})", u.version)).test_support())
                .child(button("update-restart", label, Kind::Secondary, self.update_busy, cx.listener(|s, _, _, cx| s.restart_to_update(cx))))
                .into_any_element(),
        )
    }
}

/// The small running-version tag beside the header title.
pub fn version_label() -> impl IntoElement {
    div().id("app-version").ml(px(6.)).text_size(px(11.)).font_weight(FontWeight::NORMAL).child(format!("v{}", own_version())).test_support()
}
