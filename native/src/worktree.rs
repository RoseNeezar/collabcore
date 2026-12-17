// Files a branch changed, read with plain local git, and files an open pull request changes, read from its repo.
// Every command has a timeout. The only write is `pr_files`' fetch, which adds objects and no ref.
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(5);
/// ls-remote and fetch talk to the PR's host.
const NET_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_FILES: usize = 300;
const MAX_PATH: usize = 300;

/// "host/owner/repo#N" -> the head and base commits a PR's files were last diffed at, and those files.
/// An unchanged PR costs one ls-remote: no cat-file, fetch or diff.
static PR_FILES: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, (String, String, Vec<String>)>>> =
    std::sync::LazyLock::new(Default::default);

/// Runs one read-only git command in `dir`. None on error, non-zero exit or timeout.
fn git(dir: &Path, args: &[&str]) -> Option<String> {
    git_for(dir, args, TIMEOUT)
}

fn git_for(dir: &Path, args: &[&str], timeout: Duration) -> Option<String> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let end = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let s = reader.join().ok()?;
                return status.success().then_some(s);
            }
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// The default branch to diff against: origin's HEAD, else a local main or master.
fn default_branch(dir: &Path) -> Option<String> {
    if let Some(r) = git(dir, &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"]) {
        return Some(r.trim().to_string());
    }
    ["main", "master"].into_iter().find(|b| git(dir, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{b}")]).is_some()).map(String::from)
}

/// What HEAD points at, read from the file (no git command), so a branch switch is seen between git runs.
pub fn head_of(dir: &Path) -> Option<String> {
    let dot = dir.join(".git");
    let gitdir = if dot.is_dir() {
        dot
    } else {
        let text = std::fs::read_to_string(&dot).ok()?;
        let p = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
        if p.is_absolute() { p } else { dir.join(p) }
    };
    std::fs::read_to_string(gitdir.join("HEAD")).ok().map(|s| s.trim().to_string())
}

/// Files changed against the merge-base with the default branch, plus uncommitted and untracked ones.
/// On the default branch itself only the working tree counts. None when `dir` is not a git work tree.
pub fn changed_files(dir: &Path) -> Option<Vec<String>> {
    let head = git(dir, &["rev-parse", "--abbrev-ref", "HEAD"])?.trim().to_string();
    let base_branch = default_branch(dir);
    let on_default = base_branch.as_deref().is_none_or(|b| b == head || b.ends_with(&format!("/{head}")));
    let base = match (&base_branch, on_default) {
        (Some(b), false) => git(dir, &["merge-base", "HEAD", b]).map(|s| s.trim().to_string()).unwrap_or_else(|| "HEAD".into()),
        _ => "HEAD".into(),
    };
    let mut files = BTreeSet::new();
    let diff = git(dir, &["diff", "--name-only", &base])?;
    let untracked = git(dir, &["ls-files", "--others", "--exclude-standard"])?;
    for line in diff.lines().chain(untracked.lines()) {
        let f = line.trim();
        if !f.is_empty() && f.chars().count() <= MAX_PATH {
            files.insert(f.to_string());
        }
    }
    Some(files.into_iter().take(MAX_FILES).collect())
}

/// Files an open pull request changes, diffed base...head. `url` is its web address (https://host/owner/repo/pull/N).
/// Reads both tips with ls-remote from the remote of `dir` that points at that repo (else its https address), fetches
/// them only when they are missing here (objects only: no ref, no FETCH_HEAD), then diffs. None on any failure.
pub fn pr_files(dir: &Path, url: &str, base_branch: Option<&str>) -> Option<Vec<String>> {
    let rest = url.strip_prefix("https://")?;
    let parts: Vec<&str> = rest.trim_end_matches('/').split('/').collect();
    let [host, owner, repo, "pull", number] = parts.as_slice() else { return None };
    number.parse::<u64>().ok()?;
    let want = format!("{host}/{owner}/{repo}");
    let remotes = git(dir, &["remote", "-v"])?;
    let source = remotes
        .lines()
        .find_map(|l| {
            let mut w = l.split_whitespace();
            let (name, remote) = (w.next()?, w.next()?);
            remote.trim_end_matches('/').trim_end_matches(".git").replace(':', "/").ends_with(&want).then(|| name.to_string())
        })
        .unwrap_or_else(|| format!("https://{want}.git"));
    let head_ref = format!("refs/pull/{number}/head");
    let base_ref = base_branch.map_or("HEAD".to_string(), |b| format!("refs/heads/{b}"));
    let listed = git_for(dir, &["ls-remote", &source, &head_ref, &base_ref], NET_TIMEOUT)?;
    let oid = |r: &str| listed.lines().find_map(|l| l.split_once('\t').filter(|(_, name)| *name == r).map(|(o, _)| o.to_string()));
    let (head, base) = (oid(&head_ref)?, oid(&base_ref)?);
    let key = format!("{want}#{number}");
    if let Some((h, b, files)) = PR_FILES.lock().ok()?.get(&key)
        && *h == head
        && *b == base
    {
        return Some(files.clone());
    }
    let have = |o: &str| git(dir, &["cat-file", "-e", &format!("{o}^{{commit}}")]).is_some();
    if !have(&head) || !have(&base) {
        git_for(dir, &["fetch", "--quiet", "--no-write-fetch-head", "--no-tags", "--no-recurse-submodules", &source, &head_ref, &base_ref], NET_TIMEOUT)?;
    }
    let diff = git(dir, &["diff", "--name-only", &format!("{base}...{head}")])?;
    let files: Vec<String> = diff.lines().map(str::trim).filter(|f| !f.is_empty() && f.chars().count() <= MAX_PATH).take(MAX_FILES).map(String::from).collect();
    PR_FILES.lock().ok()?.insert(key, (head, base, files.clone()));
    Some(files)
}
