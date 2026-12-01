use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub path: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub reviewed: usize,
    #[serde(default)]
    pub kept: usize,
    #[serde(default)]
    pub last_opened_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectFolder {
    pub path: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub folders: Vec<ProjectFolder>,
    #[serde(default)]
    pub created_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LibraryStore {
    #[serde(default)]
    pub history: Vec<HistoryEntry>,
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default)]
    pub tutorial_completed: bool,
}

fn library_file(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("获取应用数据目录失败: {}", e))?;
    fs::create_dir_all(&dir).map_err(|e| format!("创建数据目录失败: {}", e))?;
    Ok(dir.join("library.json"))
}

pub fn load_library_sync(app: &AppHandle) -> Result<LibraryStore, String> {
    let path = library_file(app)?;
    if !path.exists() {
        return Ok(LibraryStore::default());
    }
    let text = fs::read_to_string(&path).map_err(|e| format!("读取项目库失败: {}", e))?;
    Ok(serde_json::from_str::<LibraryStore>(&text).unwrap_or_default())
}

pub fn save_library_sync(app: &AppHandle, store: &LibraryStore) -> Result<(), String> {
    let path = library_file(app)?;
    let json = serde_json::to_string_pretty(store).map_err(|e| e.to_string())?;
    fs::write(&path, json).map_err(|e| format!("保存项目库失败: {}", e))
}
