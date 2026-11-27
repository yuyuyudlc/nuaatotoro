use std::fs;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::auth::token_login::StudentProfile;
use crate::sunrun::device::CustomDeviceConfig;
use crate::sunrun::models::PendingRunJob;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    pub profile: Option<StudentProfile>,
    pub device_id: String,
    pub custom_device: CustomDeviceConfig,
}

#[derive(Clone)]
pub struct AppStorage {
    dir: PathBuf,
}

impl AppStorage {
    pub fn default_dir() -> PathBuf {
        ProjectDirs::from("com", "yuyuyudlc", "nuaatotoro")
            .map(|dirs| dirs.data_local_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from(".nuaatotoro"))
    }

    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn state_path(&self) -> PathBuf {
        self.dir.join("state.json")
    }

    pub fn pending_runs_path(&self) -> PathBuf {
        self.dir.join("pending_runs.json")
    }

    fn ensure_dir(&self) -> std::io::Result<()> {
        fs::create_dir_all(&self.dir)
    }

    pub fn load_state(&self) -> AppState {
        read_json(&self.state_path()).unwrap_or_default()
    }

    pub fn save_state(&self, state: &AppState) -> std::io::Result<()> {
        self.ensure_dir()?;
        write_json_atomic(&self.state_path(), state)
    }

    pub fn load_pending_runs(&self) -> Vec<PendingRunJob> {
        read_json(&self.pending_runs_path()).unwrap_or_default()
    }

    pub fn save_pending_runs(&self, jobs: &[PendingRunJob]) -> std::io::Result<()> {
        self.ensure_dir()?;
        write_json_atomic(&self.pending_runs_path(), jobs)
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_json_atomic<T: Serialize + ?Sized>(path: &Path, value: &T) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    let content = serde_json::to_string_pretty(value)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    fs::write(&tmp, content)?;
    fs::rename(&tmp, path)?;
    Ok(())
}
