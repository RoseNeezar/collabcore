//! The coding engine CollabCore ships (our fork of T3 Code): found in the bundle, started on its own port with its
//! own data folder, signed in without a click, and reused by the next launch.
use crate::app::{CollabCore, Connection, answer};
use crate::board::{Board, ThreadCard};
use crate::store;
use crate::t3::{self, Bridge, Model, Project, T3, T3Error, T3Status};
use crate::webview::{self, Probe};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MISSING: &str = "The coding engine is missing from this copy of CollabCore. Install CollabCore again.";
const BROKEN: &str = "The coding engine can't run on this Mac. Install CollabCore again.";
const NO_SIGN_IN: &str = "CollabCore couldn't sign in to its coding engine.";
const SAVED: &str = "engine.json";
const PROJECTS: &str = "board-projects.json";
/// Claude reads pages in the person's own Chrome from the first thread on.
const SEED: &str = r#"{"providerInstances":{"claudeAgent":{"driver":"claudeAgent","enabled":true,"config":{"launchArgs":"--chrome"}}}}"#;
/// An engine that makes no progress for this long is stuck. The first start can take a while: it reads the PATH from
/// the login shell and builds its database.
const START_LIMIT: Duration = Duration::from_secs(120);
/// This many starts in `CRASH_WINDOW` and the app stops trying by itself.
const MAX_STARTS: usize = 4;
const CRASH_WINDOW: Duration = Duration::from_secs(600);
const CATALOG_AGE: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq)]
pub enum EngineState {
    Starting,
    Ready,
    Failed(String),
}

/// Whether the web view is signed in to the engine.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WebSignIn {
    Busy,
    Done,
    Failed,
}

/// The engine's command and its data folder.
#[derive(Clone)]
pub struct Cli {
    bin: PathBuf,
    home: PathBuf,
}

/// What the app keeps about its engine, next to `EngineState`.
pub struct EngineRun {
    /// None in e2e runs that bring their own T3 Code (T3_ORIGIN).
    pub cli: Option<Cli>,
    /// The engine's environment id: a card's thread lives in this engine when it carries the same id.
    pub env: Option<String>,
    pub web: WebSignIn,
    /// Board id -> its project in this engine. The folder is on this machine, so the record is too.
    pub projects: BTreeMap<String, String>,
    /// The card whose launch waits for a code folder.
    pub launch_next: Option<String>,
    window: Option<AnyWindowHandle>,
    pid: Option<i32>,
    catalog_at: Option<Instant>,
    watch: Option<Task<()>>,
}

/// Where the last engine of this data folder runs.
#[derive(Default, Serialize, Deserialize)]
struct Saved {
    port: u16,
    pid: i32,
}

enum Health {
    /// Nothing listens.
    Down,
    /// It listens but doesn't answer in time.
    Slow,
    /// It answers that it is still starting.
    Starting,
    Up { env: String, version: String },
}

struct Running {
    origin: String,
    env: String,
    pid: i32,
    /// Another version than this app ships. It stays while threads run in it.
    outdated: bool,
}

unsafe extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
}

impl EngineRun {
    pub fn new(own: bool, data_dir: &Path) -> EngineRun {
        let bin = || {
            let beside = std::env::current_exe().ok().and_then(|e| Some(e.canonicalize().ok()?.parent()?.join("../Resources/engine/collabcore-engine")));
            std::env::var_os("COLLABCORE_ENGINE").map(PathBuf::from).or(beside).unwrap_or_default()
        };
        let home = data_dir.join("engine");
        EngineRun {
            env: fs::read_to_string(home.join("userdata/environment-id")).ok().filter(|_| own).map(|s| s.trim().to_string()),
            cli: own.then(|| Cli { bin: bin(), home }),
            web: WebSignIn::Busy,
            projects: store::read(data_dir, PROJECTS),
            launch_next: None,
            window: None,
            pid: None,
            catalog_at: None,
            watch: None,
        }
    }

    /// Projects and models are read again now and then: agents finish their own checks after the engine is up, and a
    /// person can sign in to one later.
    pub fn catalog_due(&mut self, empty: bool) -> bool {
        let due = empty || (self.cli.is_some() && self.catalog_at.is_none_or(|t| t.elapsed() > CATALOG_AGE));
        if due {
            self.catalog_at = Some(Instant::now());
        }
        due
    }
}

impl Cli {
    /// The engine's command with only the variables a Mac app starts with: when CollabCore runs from a terminal, or
    /// from inside T3 Code or Claude Code, their settings must not reach the engine or its agents.
    fn command(&self) -> Command {
        let mut c = Command::new(&self.bin);
        c.env_clear();
        for k in ["HOME", "PATH", "USER", "LOGNAME", "SHELL", "LANG", "TMPDIR", "SSH_AUTH_SOCK", "__CF_USER_TEXT_ENCODING"] {
            if let Some(v) = std::env::var_os(k) {
                c.env(k, v);
            }
        }
        c.env("T3CODE_HOME", &self.home).current_dir(&self.home);
        c
    }

    /// A short-lived pairing code and the link that signs a web page in.
    pub fn pairing(&self, origin: &str) -> Option<(String, String)> {
        t3::create_pairing(self.command(), origin)
    }

    /// "0.1.17-cc.1" from "collabcore-engine v0.1.17-cc.1".
    fn version(&self) -> Option<String> {
        let out = self.command().arg("--version").stdin(Stdio::null()).stderr(Stdio::null()).output().ok().filter(|o| o.status.success())?;
        let text = String::from_utf8(out.stdout).ok()?;
        text.split_whitespace().last().map(|v| v.trim_start_matches('v').to_string())
    }

    /// Asks a port whether this data folder's engine is there.
    fn health(&self, port: u16) -> Health {
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        if let Err(e) = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(3)) {
            return if e.kind() == std::io::ErrorKind::TimedOut { Health::Slow } else { Health::Down };
        }
        let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(Duration::from_secs(5))).build().into();
        let Ok(mut res) = agent.get(&format!("http://127.0.0.1:{port}/.well-known/t3/environment")).call() else { return Health::Slow };
        let v: Value = res.body_mut().read_json().unwrap_or_default();
        if v["status"] == "starting" {
            return Health::Starting;
        }
        let own = fs::read_to_string(self.home.join("userdata/environment-id")).unwrap_or_default();
        match (v["environmentId"].as_str(), v["serverVersion"].as_str()) {
            (Some(env), Some(version)) if env == own.trim() => Health::Up { env: env.into(), version: version.into() },
            // Another program took the port.
            _ => Health::Down,
        }
    }

    /// Waits until the engine answers; None when its process ends or it makes no progress.
    fn wait_up(&self, port: u16, pid: i32) -> Option<(String, String)> {
        let mut deadline = Instant::now() + START_LIMIT;
        while Instant::now() < deadline {
            match self.health(port) {
                Health::Up { env, version } => return Some((env, version)),
                Health::Starting => deadline = Instant::now() + START_LIMIT,
                Health::Down | Health::Slow => {}
            }
            if !is_engine(pid, port) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        None
    }

    /// The running engine of this data folder: the one that is there already, else a new one. A file lock makes a
    /// second window or launch wait here and then find the first one's engine.
    fn ensure(&self, t3: &T3) -> Result<Running, String> {
        if !self.bin.is_file() {
            return Err(MISSING.into());
        }
        let io = |e: std::io::Error| format!("The coding engine's folder can't be written: {e}");
        let settings = self.home.join("userdata/settings.json");
        fs::create_dir_all(self.home.join("userdata")).map_err(io)?;
        if !settings.exists() {
            store::write_bytes_atomic(&settings, SEED.as_bytes()).map_err(io)?;
        }
        let lock = fs::File::create(self.home.join("start.lock")).map_err(io)?;
        lock.lock().map_err(io)?;
        let wanted = self.version().ok_or(BROKEN)?;
        let mut saved: Saved = store::read(&self.home, SAVED);
        if is_engine(saved.pid, saved.port) {
            if let Some((env, version)) = self.wait_up(saved.port, saved.pid) {
                let origin = format!("http://127.0.0.1:{}", saved.port);
                t3.set_origin(&origin);
                let outdated = version != wanted;
                if !outdated || (t3.connect() == T3Status::Connected && threads_running(t3)) {
                    return Ok(Running { origin, env, pid: saved.pid, outdated });
                }
            }
            stop(saved.pid, saved.port);
        }
        let free = |port: u16| std::net::TcpListener::bind(("127.0.0.1", port)).and_then(|l| l.local_addr()).map(|a| a.port());
        saved.port = free(saved.port).or_else(|_| free(0)).map_err(|e| format!("The coding engine found no free port: {e}"))?;
        saved.pid = self.spawn(saved.port)?;
        store::write(&self.home, SAVED, &saved).map_err(io)?;
        let Some((env, _)) = self.wait_up(saved.port, saved.pid) else {
            stop(saved.pid, saved.port);
            return Err(self.stopped());
        };
        let origin = format!("http://127.0.0.1:{}", saved.port);
        t3.set_origin(&origin);
        Ok(Running { origin, env, pid: saved.pid, outdated: false })
    }

    /// Its own process group, so it outlives the window. `serve` prints a pairing link and token on stdout, which
    /// therefore goes nowhere; warnings and errors come on stderr.
    fn spawn(&self, port: u16) -> Result<i32, String> {
        let path = self.log();
        let big = fs::metadata(&path).is_ok_and(|m| m.len() > 5_000_000);
        let log = fs::OpenOptions::new().create(true).write(true).append(!big).truncate(big).open(&path).map_err(|e| format!("The coding engine's log can't be written: {e}"))?;
        let mut child = self
            .command()
            .args(["serve", "--host", "127.0.0.1", "--port", &port.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .process_group(0)
            .spawn()
            .map_err(|_| BROKEN)?;
        let pid = child.id() as i32;
        // Reaps it when it ends while this app still runs.
        std::thread::spawn(move || child.wait());
        Ok(pid)
    }

    /// Ends this data folder's engine after its files were replaced; the next launch starts the new one.
    pub fn stop_running(&self) {
        let saved: Saved = store::read(&self.home, SAVED);
        stop(saved.pid, saved.port);
    }

    fn log(&self) -> PathBuf {
        self.home.join("engine.log")
    }

    fn stopped(&self) -> String {
        format!("The coding engine keeps stopping. Its log is at {}", self.log().display())
    }
}

/// True while `pid` is a live engine on `port`, not another program that got the same number later.
fn is_engine(pid: i32, port: u16) -> bool {
    pid > 1
        && Command::new("/bin/ps")
            .args(["-ww", "-o", "command=", "-p", &pid.to_string()])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim().ends_with(&format!(" serve --host 127.0.0.1 --port {port}")))
}

/// Ends the engine and everything it started.
fn stop(pid: i32, port: u16) {
    // SAFETY: plain signals to the process group of an engine this app started.
    let signal = |s| is_engine(pid, port) && unsafe { kill(-pid, s) } == 0;
    signal(15);
    for _ in 0..50 {
        if !is_engine(pid, port) {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    signal(9);
}

/// True when a thread works or waits for an answer, or when the engine doesn't say.
fn threads_running(t3: &T3) -> bool {
    Bridge::default().list(t3).map_or(true, |l| l.iter().any(|t| t3::run_of(&t.status) != crate::board::Run::Idle))
}

/// Gives every thread of the engine this app's board server. Nothing to do when it is known already: the server keeps
/// its port and token, and writing the setting again could disturb running threads.
fn register_pull(t3: &T3, url: &str, token: &str) -> Result<(), T3Error> {
    if t3::load_mcp_servers(t3)?.iter().any(|s| s.name == "collabcore" && s.url.as_deref() == Some(url)) {
        return Ok(());
    }
    let server = json!({ "url": url, "headers": { "Authorization": format!("Bearer {token}") } });
    t3.call("t3_mcp_server_update", json!({ "name": "collabcore", "server": server })).map(|_| ())
}

/// The model for a thread nobody picked one for, with its effort. A thread with a screen or APIs has a clear spec: the
/// middle model at high effort. The main thread and unclear work: the strongest model at medium effort. Always the
/// newest version of a tier in the catalog.
pub fn auto_model(card: &ThreadCard, board: &Board, catalog: &[Model]) -> Option<(Model, Option<Value>)> {
    let tier = |instance: &str, word: &str| t3::newest(catalog.iter().filter(|m| m.instance_id == instance && m.model.contains(word)));
    let instance = &catalog.iter().find(|m| m.model.contains("opus") || m.model.contains("sonnet")).or(catalog.first())?.instance_id;
    let strongest = tier(instance, "opus")
        .or_else(|| t3::newest(catalog.iter().filter(|m| &m.instance_id == instance && !t3::is_small(m))))
        .or_else(|| tier(instance, ""))?;
    let clear = !card.scope.endpoints.is_empty() || !crate::screens::regions_for(board, card).is_empty();
    let (model, effort) = if clear { (tier(instance, "sonnet").unwrap_or(strongest), "high") } else { (strongest, "medium") };
    Some((model.clone(), model.effort_option(effort)))
}

/// Waits until the page in the web view, loaded after `since`, is signed in. False when it says it is not (unless a
/// pairing link was just opened), shows an error, or takes too long.
async fn page_signed_in(this: &WeakEntity<CollabCore>, cx: &mut AsyncApp, origin: &str, since: f64, pairing: bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        let Ok(pending) = this.update(cx, |s, _| s.thread_view.as_ref().filter(|v| v.on_t3()).map(|v| v.probe())) else { return false };
        let probe = match pending {
            Some(p) => answer(p, cx).await.and_then(|text| serde_json::from_str::<Probe>(&text).ok()),
            None => None,
        };
        if let Some(p) = probe.filter(|p| p.origin == origin && p.since >= since) {
            // The pairing page trades its token and then loads the app: only that later page counts.
            let on_pair = p.path.starts_with("/pair") || p.nav_path.starts_with("/pair");
            if p.signed_in && !on_pair {
                return true;
            }
            if !pairing || (on_pair && !p.alert.trim().is_empty()) {
                return false;
            }
        }
        cx.background_executor().timer(Duration::from_millis(50)).await;
    }
    false
}

impl CollabCore {
    /// Called once at launch.
    pub fn start_engine(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.run.cli.is_none() {
            self.engine = EngineState::Ready;
            return;
        }
        self.run.window = Some(window.window_handle());
        self.watch_engine(cx);
    }

    /// **Try again** after `EngineState::Failed`.
    pub fn retry_engine(&mut self, cx: &mut Context<Self>) {
        if matches!(self.engine, EngineState::Failed(_)) {
            self.watch_engine(cx);
        }
    }

    /// Starts or finds the engine, then keeps it running until the app closes.
    fn watch_engine(&mut self, cx: &mut Context<Self>) {
        let Some(cli) = self.run.cli.clone() else { return };
        let t3 = self.t3.clone();
        self.run.watch = Some(cx.spawn(async move |this, cx| {
            let mut starts: Vec<Instant> = vec![];
            let failed = loop {
                let alive = this.update(cx, |s, cx| {
                    s.engine = EngineState::Starting;
                    s.connection = Connection::Checking;
                    cx.notify();
                    s.maps.pull.as_ref().map(|p| (p.url(), p.token.clone()))
                });
                let Ok(pull) = alive else { return };
                starts.retain(|t| t.elapsed() < CRASH_WINDOW);
                if starts.len() >= MAX_STARTS {
                    break cli.stopped();
                }
                starts.push(Instant::now());
                let started = cx.background_executor().spawn({
                    let (cli, t3) = (cli.clone(), t3.clone());
                    async move {
                        let run = cli.ensure(&t3)?;
                        match t3.connect() {
                            T3Status::Connected => {}
                            T3Status::NeedsAuth => return Err(NO_SIGN_IN.to_string()),
                            T3Status::Offline(e) => {
                                eprintln!("engine sign-in: {e}");
                                return Err(NO_SIGN_IN.to_string());
                            }
                        }
                        let registered = pull.is_some_and(|(url, token)| match register_pull(&t3, &url, &token) {
                            Ok(()) => true,
                            Err(e) => {
                                eprintln!("engine: the board server is not registered: {e}");
                                false
                            }
                        });
                        Ok((run, registered))
                    }
                });
                let (run, registered) = match started.await {
                    Ok(r) => r,
                    Err(e) => {
                        if starts.len() < MAX_STARTS && e != MISSING && e != BROKEN {
                            eprintln!("engine: {e}");
                            cx.background_executor().timer(Duration::from_secs(1)).await;
                            continue;
                        }
                        break e;
                    }
                };
                let port: u16 = run.origin.rsplit(':').next().and_then(|p| p.parse().ok()).unwrap_or(0);
                let ready = this.update(cx, |s, cx| {
                    webview::set_origin(&run.origin);
                    s.run.env = Some(run.env.clone());
                    s.run.pid = Some(run.pid);
                    s.run.catalog_at = None;
                    s.maps.registered = registered;
                    s.engine = EngineState::Ready;
                    s.connection = s.from_status(T3Status::Connected);
                    s.ensure_watching();
                    s.sign_web_in(cx);
                    let _ = s.poll_wake.unbounded_send(());
                    cx.notify();
                });
                if ready.is_err() {
                    return;
                }
                let (mut quiet, mut idle_check) = (0, Instant::now());
                loop {
                    cx.background_executor().timer(Duration::from_secs(3)).await;
                    let check_idle = run.outdated && idle_check.elapsed() > Duration::from_secs(30);
                    if check_idle {
                        idle_check = Instant::now();
                    }
                    let (cli, t3) = (cli.clone(), t3.clone());
                    let pid = run.pid;
                    let (up, idle) = cx
                        .background_executor()
                        .spawn(async move { (matches!(cli.health(port), Health::Up { .. }), check_idle && !threads_running(&t3)) })
                        .await;
                    quiet = if up { 0 } else { quiet + 1 };
                    let gone = quiet > 0 && !cx.background_executor().spawn(async move { is_engine(pid, port) }).await;
                    if this.upgrade().is_none() {
                        return;
                    }
                    // A new version waits until no thread runs in the old one.
                    if idle {
                        starts.clear();
                    }
                    // Ten checks without an answer (each waits up to 5 s) and it hangs: start a new one.
                    if idle || (quiet >= 10 && !gone) {
                        cx.background_executor().spawn(async move { stop(pid, port) }).await;
                    } else if !gone {
                        continue;
                    }
                    break;
                }
            };
            this.update(cx, |s, cx| {
                s.connection = Connection::Failed { reason: failed.clone() };
                s.engine = EngineState::Failed(failed);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Signs the web view in to the engine, so a thread page opens without asking for anything.
    pub fn sign_web_in(&mut self, cx: &mut Context<Self>) {
        let (Some(cli), Some(window)) = (self.run.cli.clone(), self.run.window) else { return };
        let origin = self.t3.origin();
        self.run.web = WebSignIn::Busy;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut done = false;
            for _ in 0..3 {
                let shown = window.update(cx, |_, window, cx| this.update(cx, |s, cx| s.prewarm_web_view(window, cx).is_ok()));
                if !matches!(shown, Ok(Ok(true))) {
                    break;
                }
                done = page_signed_in(&this, cx, &origin, 0., false).await;
                if done {
                    break;
                }
                let (c, o) = (cli.clone(), origin.clone());
                let Some((_, link)) = cx.background_executor().spawn(async move { c.pairing(&o) }).await else { continue };
                let since = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0., |d| d.as_millis() as f64);
                let opened = this.update(cx, |s, _| s.thread_view.as_mut().map(|v| v.open(&link, &format!("{origin}/pair#token=(hidden)"))));
                if opened.is_err() {
                    return;
                }
                done = page_signed_in(&this, cx, &origin, since, true).await;
                if done {
                    break;
                }
            }
            this.update(cx, |s, cx| {
                s.run.web = if done { WebSignIn::Done } else { WebSignIn::Failed };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// True when the web view can show a thread. A page that lost its sign-in starts a new one.
    pub fn web_signed_in(&mut self, cx: &mut Context<Self>) -> bool {
        if self.run.web == WebSignIn::Done && self.thread_view.as_ref().is_some_and(|v| v.on_pair_page()) {
            self.sign_web_in(cx);
        }
        self.run.cli.is_none() || self.run.web == WebSignIn::Done
    }

    /// False for a card whose thread lives in the person's own T3 Code (made before CollabCore had an engine): its
    /// link opens there.
    pub fn is_engine_thread(&self, card: &ThreadCard) -> bool {
        self.run.cli.is_none() || card.t3.as_ref().is_some_and(|t| Some(&t.environment_id) == self.run.env.as_ref())
    }

    /// Asks which folder on this Mac holds the board's code, then goes on with a launch that waits for it.
    pub fn choose_project_folder(&mut self, cx: &mut Context<Self>) {
        // Automation answers with its `folder` command: the native picker can't be driven.
        #[cfg(feature = "automation")]
        if std::env::var_os("COLLABCORE_AUTOMATION").is_some() {
            return cx.notify();
        }
        let picked = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Use this code folder".into()) });
        cx.spawn(async move |this, cx| {
            let path = picked.await.ok().and_then(|r| r.ok()).flatten().and_then(|p| p.into_iter().next());
            this.update(cx, |s, cx| match path {
                Some(path) => s.use_project_folder(path, cx),
                None => s.run.launch_next = None,
            })
            .ok();
        })
        .detach();
    }

    /// Makes `path` the board's code folder on this machine.
    pub fn use_project_folder(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(board) = self.room.as_ref().map(|r| r.id.clone()) else { return };
        let t3 = self.t3.clone();
        let task = cx.background_executor().spawn(async move {
            // macOS may ask the person about this folder first. The wait is here, because a call to the engine ends after 30 s.
            let path = path.canonicalize().and_then(|p| fs::read_dir(&p).map(|_| p)).map_err(|e| T3Error::Failed(format!("{}: {e}", path.display())))?;
            let root = path.to_string_lossy().into_owned();
            let name = path.file_name().map_or(root.clone(), |n| n.to_string_lossy().into_owned());
            // The engine refuses a folder it knows already.
            let known = t3.call("t3_project_list", json!({ "limit": 100 }))?;
            let known = known["projects"].as_array().into_iter().flatten().find(|p| p["workspaceRoot"] == root.as_str() && p["archivedAt"].is_null()).cloned();
            let project = match known {
                Some(p) => p,
                None => t3.call("t3_project_create", json!({ "workspaceRoot": root, "title": name }))?,
            };
            let id = project["id"].as_str().ok_or(T3Error::Failed("The coding engine didn't add the folder".into()))?;
            Ok::<_, T3Error>(Project { id: id.into(), name: project["title"].as_str().unwrap_or(&name).into() })
        });
        cx.spawn(async move |this, cx| {
            let project = task.await;
            this.update(cx, |s, cx| {
                let next = s.run.launch_next.take();
                match project {
                    Ok(p) => {
                        s.run.projects.insert(board, p.id.clone());
                        if let Err(e) = store::write(&s.cfg.data_dir, PROJECTS, &s.run.projects) {
                            s.toast(e.to_string(), cx);
                        }
                        if !s.projects.iter().any(|x| x.id == p.id) {
                            s.projects.push(p);
                        }
                        if let Some(id) = next {
                            s.launch_card(id, cx);
                        }
                    }
                    Err(e) => s.toast(format!("Couldn't use that folder: {e}"), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn engine_json(&self) -> Value {
        json!({
            "state": match &self.engine { EngineState::Starting => "starting", EngineState::Ready => "ready", EngineState::Failed(_) => "failed" },
            "reason": match &self.engine { EngineState::Failed(r) => Some(r), _ => None },
            "own": self.run.cli.is_some(), "pid": self.run.pid, "origin": self.t3.origin(), "env": self.run.env,
            "web": format!("{:?}", self.run.web), "folderAsked": self.run.launch_next.is_some(), "registered": self.maps.registered,
        })
    }
}
