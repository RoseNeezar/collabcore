// The data dir holds the same files, in the same shapes, as the TS client's .data dir.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub fn data_dir() -> PathBuf {
    let dir = std::env::var_os("COLLABCORE_DATA").map(PathBuf::from).unwrap_or_else(|| {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        home.join("Library/Application Support/CollabCore")
    });
    let _ = fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir);
    dir
}

pub(crate) fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("state");
    let tmp = path.with_file_name(format!("{name}.tmp.{}", std::process::id()));
    let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    fs::rename(&tmp, path)?;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    Ok(())
}

/// This install's member secret (32 random bytes, base64url), made on first use and kept in `member-secret` (0600).
/// The room binds the member id to it on first join. It is never logged.
pub fn member_secret(dir: &Path) -> String {
    let path = dir.join("member-secret");
    let ok = |s: &str| s.len() == 43 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if let Ok(s) = fs::read_to_string(&path) {
        if ok(s.trim()) {
            return s.trim().to_string();
        }
    }
    let s = crate::sharing::generate_board_key();
    let _ = write_bytes_atomic(&path, s.as_bytes());
    s
}

fn preserve_corrupt(dir: &Path, name: &str, bytes: &[u8]) {
    let corrupt = dir.join(format!("{name}.corrupt"));
    let _ = write_bytes_atomic(&corrupt, bytes);
}

pub fn read<T: DeserializeOwned + Default>(dir: &Path, name: &str) -> T {
    let path = dir.join(name);
    if let Ok(bytes) = fs::read(&path) {
        if let Ok(v) = serde_json::from_slice(&bytes) {
            return v;
        }
        preserve_corrupt(dir, name, &bytes);
    }
    let bak = dir.join(format!("{name}.bak"));
    if let Ok(bytes) = fs::read(&bak) {
        if let Ok(v) = serde_json::from_slice(&bytes) {
            return v;
        }
    }
    T::default()
}

/// Reads `rooms.json` with recovery from `.bak`, lossy entry parsing, and partial/truncated JSON scanning
/// so a corrupt or half-written file never bricks the app or loses the other saved boards.
pub fn read_rooms(dir: &Path) -> Rooms {
    let path = dir.join("rooms.json");
    let raw = match fs::read(&path) {
        Ok(b) => b,
        Err(_) => {
            if let Ok(bak) = fs::read(dir.join("rooms.json.bak")) {
                if let Ok(r) = serde_json::from_slice::<Rooms>(&bak) {
                    return r;
                }
            }
            return Rooms::default();
        }
    };
    if let Ok(r) = serde_json::from_slice::<Rooms>(&raw) {
        return r;
    }
    preserve_corrupt(dir, "rooms.json", &raw);
    if let Ok(bak) = fs::read(dir.join("rooms.json.bak")) {
        if let Ok(r) = serde_json::from_slice::<Rooms>(&bak) {
            let _ = write(dir, "rooms.json", &r);
            return r;
        }
    }
    // Try lossy object recovery (valid JSON where one board entry is malformed).
    if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&raw) {
        let current = val.get("current").and_then(|v| v.as_str()).map(String::from);
        let rooms: Vec<SavedRoom> = val
            .get("rooms")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| serde_json::from_value::<SavedRoom>(item.clone()).ok())
                    .filter(|r| !r.id.is_empty() && !r.secret.is_empty() && !r.service.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        if !rooms.is_empty() {
            let recovered = Rooms { current, rooms };
            let _ = write(dir, "rooms.json", &recovered);
            return recovered;
        }
    }
    // Last resort for half-written / truncated JSON: scan for complete `{...}` SavedRoom objects inside the text.
    if let Ok(text) = std::str::from_utf8(&raw) {
        let rooms = salvage_saved_rooms(text);
        if !rooms.is_empty() {
            let current = extract_json_string_field(text, "current").filter(|c| rooms.iter().any(|r| &r.id == c));
            let recovered = Rooms { current, rooms };
            let _ = write(dir, "rooms.json", &recovered);
            return recovered;
        }
    }
    Rooms::default()
}

fn extract_json_string_field(text: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let start = text.find(&needle)? + needle.len();
    let rest = text[start..].trim_start().strip_prefix(':')?.trim_start();
    if !rest.starts_with('"') {
        return None;
    }
    let mut escaped = false;
    for (idx, ch) in rest.char_indices().skip(1) {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            return serde_json::from_str::<String>(&rest[..=idx]).ok();
        }
    }
    None
}

fn salvage_saved_rooms(text: &str) -> Vec<SavedRoom> {
    let mut out = Vec::new();
    let Some(arr_pos) = text.find("\"rooms\"") else { return out };
    let Some(bracket_rel) = text[arr_pos..].find('[') else { return out };
    let slice = &text[arr_pos + bracket_rel + 1..];
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escaped = false;
    let mut obj_start: Option<usize> = None;
    for (idx, ch) in slice.char_indices() {
        if in_str {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => {
                if depth == 0 {
                    obj_start = Some(idx);
                }
                depth += 1;
            }
            '}' => {
                if depth > 0 {
                    depth -= 1;
                    if depth == 0 {
                        if let Some(start) = obj_start.take() {
                            if let Ok(r) = serde_json::from_str::<SavedRoom>(&slice[start..=idx]) {
                                if !r.id.is_empty() && !r.secret.is_empty() && !r.service.is_empty() {
                                    out.push(r);
                                }
                            }
                        }
                    }
                }
            }
            ']' if depth == 0 => break,
            _ => {}
        }
    }
    out
}

pub fn write<T: Serialize>(dir: &Path, name: &str, value: &T) -> std::io::Result<()> {
    let path = dir.join(name);
    let data = serde_json::to_string_pretty(value)?;
    // Keep a valid backup of the previous file before replacing it.
    if let Ok(prev) = fs::read(&path) {
        if serde_json::from_slice::<serde_json::Value>(&prev).is_ok() {
            let _ = write_bytes_atomic(&dir.join(format!("{name}.bak")), &prev);
        }
    }
    write_bytes_atomic(&path, data.as_bytes())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SavedRoom {
    pub id: String,
    pub secret: String,
    pub name: String,
    pub service: String,
    /// Per-board 256-bit encryption key (base64url) for Stored mode, kept only in the invite fragment and local rooms.json (0o600).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sharing_key: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Rooms {
    pub current: Option<String>,
    pub rooms: Vec<SavedRoom>,
}

impl Rooms {
    pub fn current(&self) -> Option<SavedRoom> {
        let id = self.current.as_ref()?;
        self.rooms.iter().find(|r| &r.id == id).cloned()
    }
}

/// User preferences saved in settings.json (0o600).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    /// None = default hosted room (or COLLABCORE_ROOM_URL env var); Some(url) = user's own room service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_room_url: Option<String>,
}

/// Verified account info returned by the room service on sign-in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountInfo {
    pub id: String,
    pub login: String,
    pub name: String,
    #[serde(default)]
    pub tier: String,
}

/// Signed-in session for one room service origin, stored in account.json (0o600).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomSession {
    pub token: String,
    #[serde(default)]
    pub expires_at: u64,
    pub account: AccountInfo,
}

/// Per-service room sign-in sessions keyed by normalized service origin (e.g. "https://...").
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RoomAccountStore {
    #[serde(default)]
    pub sessions: std::collections::BTreeMap<String, RoomSession>,
}

/// T3 Code sign-in state, same shape as the TS client's auth.json.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AuthState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<serde_json::Value>,
}

/// Private OAuth state for an external context source MCP server (stored in context-auth.json, 0o600).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SourceAuthState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_proxy_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_proxy_source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<serde_json::Value>,
}

impl SourceAuthState {
    pub fn access_token(&self) -> Option<&str> {
        self.tokens.as_ref()?.get("access_token")?.as_str().filter(|s| !s.is_empty())
    }

    pub fn refresh_token(&self) -> Option<&str> {
        self.tokens.as_ref()?.get("refresh_token")?.as_str().filter(|s| !s.is_empty())
    }
}

/// Private map of context source key ("notion", "github", ...) -> OAuth state (never sent to the room).
pub type ContextAuthMap = std::collections::BTreeMap<String, SourceAuthState>;

/// Private map of context item id -> local copied file path (never sent to the room).
pub type LocalFiles = std::collections::BTreeMap<String, String>;

/// Private map of context item id -> SHA-256 hex of content fetched from a teammate (never sent to the room).
pub type FetchedHashes = std::collections::BTreeMap<String, String>;

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn safe_item_id(item_id: &str) -> String {
    let s: String = item_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if s.is_empty() { "item".into() } else { s }
}

/// Writes fetched MCP text for a context item into `<data_dir>/context-cache/<item_id>.md` (0o600).
pub fn write_context_text(dir: &Path, item_id: &str, text: &str) -> std::io::Result<PathBuf> {
    let folder = dir.join("context-cache");
    fs::DirBuilder::new().recursive(true).mode(0o700).create(&folder)?;
    let id = safe_item_id(item_id);
    let path = folder.join(format!("{id}.md"));
    write_bytes_atomic(&path, text.as_bytes())?;
    Ok(path)
}

pub fn context_text_path(dir: &Path, item_id: &str) -> PathBuf {
    dir.join("context-cache").join(format!("{}.md", safe_item_id(item_id)))
}

/// Reads locally cached MCP text for a context item, if present on this machine.
pub fn read_context_text(dir: &Path, item_id: &str) -> Option<String> {
    fs::read_to_string(context_text_path(dir, item_id)).ok()
}

pub fn remove_context_text(dir: &Path, item_id: &str) {
    let id = safe_item_id(item_id);
    let _ = fs::remove_file(dir.join("context-cache").join(format!("{id}.md")));
}

/// Copies a local file into `<data_dir>/context-files/<item_id>/<filename>` (capped at `max_bytes`).
pub fn copy_context_file(dir: &Path, item_id: &str, src: &Path, max_bytes: u64, max_name_chars: usize) -> Result<(String, u64, PathBuf), String> {
    let meta = fs::metadata(src).map_err(|e| format!("Couldn't read file: {e}"))?;
    if !meta.is_file() {
        return Err("Pick a regular file".into());
    }
    let size = meta.len();
    if size > max_bytes {
        return Err("Files can be up to 25 MB".into());
    }
    let name = src
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "File has no valid name".to_string())?
        .to_string();
    if name.chars().count() > max_name_chars {
        return Err(format!("File name can't be longer than {max_name_chars} characters"));
    }
    let safe_name: String = name
        .chars()
        .map(|c| if c == '/' || c == '\\' || c == '\0' { '_' } else { c })
        .collect();
    let safe_name = if safe_name == "." || safe_name == ".." { "file".to_string() } else { safe_name };
    let folder = dir.join("context-files").join(safe_item_id(item_id));
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
        .map_err(|e| format!("Couldn't create context folder: {e}"))?;
    let dest = folder.join(&safe_name);
    let tmp = folder.join(format!("{safe_name}.tmp.{}", std::process::id()));
    let mut src_f = fs::File::open(src).map_err(|e| format!("Couldn't read file: {e}"))?;
    let mut dst_f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("Couldn't copy file: {e}"))?;
    std::io::copy(&mut src_f, &mut dst_f).map_err(|e| format!("Couldn't copy file: {e}"))?;
    dst_f.sync_all().map_err(|e| format!("Couldn't save file: {e}"))?;
    drop(dst_f);
    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    fs::rename(&tmp, &dest).map_err(|e| format!("Couldn't save file: {e}"))?;
    let _ = fs::set_permissions(&dest, fs::Permissions::from_mode(0o600));
    Ok((name, size, dest))
}

/// Writes verified bytes received from a teammate into `<data_dir>/context-files/<item_id>/<filename>` with mode 0o600.
pub fn write_context_file_bytes(dir: &Path, item_id: &str, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let safe_name: String = name
        .trim()
        .chars()
        .map(|c| if c == '/' || c == '\\' || c == '\0' { '_' } else { c })
        .collect();
    let safe_name = if safe_name.is_empty() || safe_name == "." || safe_name == ".." {
        "file".to_string()
    } else {
        safe_name
    };
    let folder = dir.join("context-files").join(safe_item_id(item_id));
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
        .map_err(|e| format!("Couldn't create context folder: {e}"))?;
    let dest = folder.join(&safe_name);
    write_bytes_atomic(&dest, bytes).map_err(|e| format!("Couldn't save file: {e}"))?;
    Ok(dest)
}

pub fn remove_context_file(dir: &Path, item_id: &str) {
    let folder = dir.join("context-files").join(safe_item_id(item_id));
    let _ = fs::remove_dir_all(folder);
}
