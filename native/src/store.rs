// The data dir holds the same files, in the same shapes, as the TS client's .data dir.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::fs;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::io::Write;
use std::path::{Path, PathBuf};

pub fn data_dir() -> PathBuf {
    let dir = std::env::var_os("COLLABCORE_DATA").map(PathBuf::from).unwrap_or_else(|| {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        home.join("Library/Application Support/CollabCore")
    });
    let _ = fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir);
    dir
}

pub fn read<T: DeserializeOwned + Default>(dir: &Path, name: &str) -> T {
    fs::read(dir.join(name)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn write<T: Serialize>(dir: &Path, name: &str, value: &T) -> std::io::Result<()> {
    let path = dir.join(name);
    let tmp = dir.join(format!("{name}.tmp"));
    let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    f.write_all(serde_json::to_string_pretty(value)?.as_bytes())?;
    fs::rename(tmp, path)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SavedRoom {
    pub id: String,
    pub secret: String,
    pub name: String,
    pub service: String,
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

/// T3 Code sign-in state, same shape as the TS client's auth.json.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct AuthState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verifier: Option<String>,
}
