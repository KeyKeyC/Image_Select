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
    #[serde(default)]
    pub last_item_id: Option<String>,
    #[serde(default)]
    pub last_item_name: Option<String>,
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
    #[serde(default)]
    pub last_item_id: Option<String>,
    #[serde(default)]
    pub last_item_name: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IngestPrefs {
    #[serde(default)]
    pub target_dir: String,
    #[serde(default)]
    pub backup_dir: String,
    #[serde(default)]
    pub enable_backup: bool,
    #[serde(default)]
    pub layout: String,
    #[serde(default = "default_true")]
    pub incremental_skip: bool,
    #[serde(default)]
    pub verify_after_copy: bool,
    #[serde(default = "default_true")]
    pub open_after_ingest: bool,
    #[serde(default)]
    pub rename_template: String,
    #[serde(default)]
    pub creator: String,
    #[serde(default)]
    pub rights: String,
    #[serde(default)]
    pub headline: String,
}

impl Default for IngestPrefs {
    fn default() -> Self {
        Self {
            target_dir: String::new(),
            backup_dir: String::new(),
            enable_backup: false,
            layout: "date_project".to_string(),
            incremental_skip: true,
            verify_after_copy: false,
            open_after_ingest: true,
            rename_template: "keep_original".to_string(),
            creator: String::new(),
            rights: String::new(),
            headline: String::new(),
        }
    }
}

fn default_ai_max_dim() -> u32 {
    1024
}

fn default_ai_max_batch() -> usize {
    24
}

fn default_ai_apply_mode() -> String {
    "suggest_only".to_string()
}

fn default_ai_protocol() -> String {
    "openai_compat".to_string()
}

fn default_ai_preset() -> String {
    "siliconflow".to_string()
}

fn default_ai_base_url() -> String {
    "https://api.siliconflow.cn/v1".to_string()
}

fn default_ai_model() -> String {
    "Qwen/Qwen2.5-VL-7B-Instruct".to_string()
}

fn default_ai_video_mode() -> String {
    "auto".to_string()
}
fn default_ai_video_frame_count() -> usize {
    4
}
fn default_ai_video_max_dim() -> u32 {
    480
}
fn default_ai_gemini_media_resolution() -> String {
    "low".to_string()
}
fn default_ai_tag_count() -> usize {
    5
}
fn default_ai_tag_scope_mode() -> String {
    "free".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_ai_protocol")]
    pub protocol: String, // "openai_compat" | "gemini" | "ollama"
    #[serde(default = "default_ai_preset")]
    pub provider_preset: String,
    #[serde(default = "default_ai_base_url")]
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_ai_model")]
    pub model: String,
    #[serde(default = "default_ai_max_dim")]
    pub max_image_dim: u32,
    #[serde(default = "default_ai_max_batch")]
    pub max_batch_count: usize,
    #[serde(default = "default_ai_apply_mode")]
    pub apply_mode: String, // "suggest_only" | "auto_apply"
    #[serde(default)]
    pub custom_prompt: String,
    #[serde(default = "default_ai_video_mode")]
    pub video_mode: String, // "auto" | "keyframes" | "gemini_native"
    #[serde(default = "default_ai_video_frame_count")]
    pub video_frame_count: usize,
    #[serde(default = "default_ai_video_max_dim")]
    pub video_max_dim: u32, // 360 | 480 | 720
    #[serde(default = "default_ai_gemini_media_resolution")]
    pub gemini_media_resolution: String, // "low" | "medium" | "high"
    #[serde(default = "default_ai_tag_count")]
    pub tag_count: usize, // 1..=15
    #[serde(default = "default_ai_tag_scope_mode")]
    pub tag_scope_mode: String, // "free" | "prefer_list" | "strict_list"
    #[serde(default)]
    pub tag_scope_text: String,
    #[serde(default)]
    pub tag_scope_source: String,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            protocol: default_ai_protocol(),
            provider_preset: default_ai_preset(),
            base_url: default_ai_base_url(),
            api_key: String::new(),
            model: default_ai_model(),
            max_image_dim: default_ai_max_dim(),
            max_batch_count: default_ai_max_batch(),
            apply_mode: default_ai_apply_mode(),
            custom_prompt: String::new(),
            video_mode: default_ai_video_mode(),
            video_frame_count: default_ai_video_frame_count(),
            video_max_dim: default_ai_video_max_dim(),
            gemini_media_resolution: default_ai_gemini_media_resolution(),
            tag_count: default_ai_tag_count(),
            tag_scope_mode: default_ai_tag_scope_mode(),
            tag_scope_text: String::new(),
            tag_scope_source: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LibraryStore {
    #[serde(default)]
    pub history: Vec<HistoryEntry>,
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default)]
    pub tutorial_completed: bool,
    #[serde(default)]
    pub ingest_prefs: IngestPrefs,
    #[serde(default)]
    pub ai_config: AiConfig,
}

pub fn app_data_dir_fallback() -> Result<PathBuf, String> {
    if let Ok(custom) = std::env::var("IMAGE_SELECT_DATA_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            fs::create_dir_all(&p).map_err(|e| format!("创建数据目录失败: {}", e))?;
            return Ok(p);
        }
    }
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| "无法定位 APPDATA 目录".to_string())?;
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Library").join("Application Support"))
        .ok_or_else(|| "无法定位 Application Support 目录".to_string())?;
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")))
        .ok_or_else(|| "无法定位数据目录".to_string())?;

    let dir = base.join("com.imageselect.desktop");
    fs::create_dir_all(&dir).map_err(|e| format!("创建数据目录失败: {}", e))?;
    Ok(dir)
}

fn library_file(app: &AppHandle) -> Result<PathBuf, String> {
    if let Ok(custom) = std::env::var("IMAGE_SELECT_DATA_DIR") {
        if !custom.trim().is_empty() {
            return app_data_dir_fallback().map(|d| d.join("library.json"));
        }
    }
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("获取应用数据目录失败: {}", e))?;
    fs::create_dir_all(&dir).map_err(|e| format!("创建数据目录失败: {}", e))?;
    Ok(dir.join("library.json"))
}

fn load_library_from_path(path: &PathBuf) -> Result<LibraryStore, String> {
    if !path.exists() {
        return Ok(LibraryStore::default());
    }
    let text = fs::read_to_string(path).map_err(|e| format!("读取项目库失败: {}", e))?;
    Ok(serde_json::from_str::<LibraryStore>(&text).unwrap_or_default())
}

fn save_library_to_path(path: &PathBuf, store: &LibraryStore) -> Result<(), String> {
    let json = serde_json::to_string_pretty(store).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| format!("保存项目库失败: {}", e))
}

pub fn load_library_sync(app: &AppHandle) -> Result<LibraryStore, String> {
    let path = library_file(app)?;
    load_library_from_path(&path)
}

pub fn save_library_sync(app: &AppHandle, store: &LibraryStore) -> Result<(), String> {
    let path = library_file(app)?;
    save_library_to_path(&path, store)
}

pub fn load_library_standalone() -> Result<LibraryStore, String> {
    let path = app_data_dir_fallback()?.join("library.json");
    load_library_from_path(&path)
}

#[allow(dead_code)]
pub fn save_library_standalone(store: &LibraryStore) -> Result<(), String> {
    let path = app_data_dir_fallback()?.join("library.json");
    save_library_to_path(&path, store)
}
