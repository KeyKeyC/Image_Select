use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};

static LIB_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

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

fn load_library_from_path(path: &Path) -> Result<LibraryStore, String> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LibraryStore::default());
        }
        Err(e) => return Err(format!("读取项目库失败 ({}): {}", path.display(), e)),
    };
    if text.trim().is_empty() {
        return Err(format!(
            "项目库文件为空，已阻止自动重建以免覆盖原文件: {}",
            path.display()
        ));
    }
    match serde_json::from_str::<LibraryStore>(&text) {
        Ok(store) => Ok(store),
        Err(parse_err) => {
            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let backup_name = format!("library.json.corrupt.{}.{}", std::process::id(), ts);
            let backup_path = path.with_file_name(backup_name);
            match fs::copy(path, &backup_path) {
                Ok(_) => Err(format!(
                    "项目库文件损坏，已备份至 {} ({})",
                    backup_path.display(),
                    parse_err
                )),
                Err(copy_err) => Err(format!(
                    "项目库文件损坏且创建备份失败: {} (解析错误: {})",
                    copy_err, parse_err
                )),
            }
        }
    }
}

fn save_library_to_path(path: &Path, store: &LibraryStore) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建项目库目录失败: {}", e))?;
    }
    let json = serde_json::to_string_pretty(store).map_err(|e| e.to_string())?;
    let seq = LIB_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!("library.json.tmp.{}.{}", std::process::id(), seq);
    let tmp_path = path.with_file_name(tmp_name);

    let write_res = (|| -> Result<(), String> {
        let mut f = fs::File::create(&tmp_path)
            .map_err(|e| format!("创建临时项目库文件失败: {}", e))?;
        f.write_all(json.as_bytes())
            .map_err(|e| format!("写入项目库失败: {}", e))?;
        f.flush()
            .map_err(|e| format!("刷新项目库缓冲失败: {}", e))?;
        f.sync_all()
            .map_err(|e| format!("同步项目库到磁盘失败: {}", e))?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }

    let mut last_err = None;
    for attempt in 0..6 {
        match fs::rename(&tmp_path, path) {
            Ok(()) => {
                last_err = None;
                break;
            }
            Err(e) if attempt < 5 && e.kind() == std::io::ErrorKind::PermissionDenied => {
                last_err = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(e) => {
                last_err = Some(e);
                break;
            }
        }
    }
    if let Some(e) = last_err {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("保存项目库失败: {}", e));
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_library_atomic_save_and_corrupt_backup() {
        let dir = std::env::temp_dir().join(format!("image_select_lib_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let lib_path = dir.join("library.json");

        let mut store = LibraryStore {
            tutorial_completed: true,
            ..Default::default()
        };
        store.history.push(HistoryEntry {
            path: "E:\\TestShoot".to_string(),
            note: "ok".to_string(),
            total: 10,
            reviewed: 5,
            kept: 3,
            last_opened_ms: 1234,
            last_item_id: None,
            last_item_name: None,
        });
        save_library_to_path(&lib_path, &store).unwrap();
        let loaded = load_library_from_path(&lib_path).unwrap();
        assert!(loaded.tutorial_completed);
        assert_eq!(loaded.history.len(), 1);

        // Corrupt JSON must NOT wipe to default; must back up and return Err
        fs::write(&lib_path, "{ invalid json !!!").unwrap();
        let err = load_library_from_path(&lib_path).unwrap_err();
        assert!(err.contains("corrupt") || err.contains("损坏"));
        let has_backup = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("library.json.corrupt."));
        assert!(has_backup, "corrupt backup file must be created");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn b4_missing_defaults_while_empty_or_unreadable_library_errors() {
        let dir = std::env::temp_dir().join(format!("image_select_lib_b4_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let missing = dir.join("missing.json");
        assert!(load_library_from_path(&missing).unwrap().history.is_empty());

        let empty = dir.join("empty.json");
        fs::write(&empty, "   \n  ").unwrap();
        assert!(load_library_from_path(&empty).is_err());

        let as_dir = dir.join("library_dir.json");
        fs::create_dir_all(&as_dir).unwrap();
        assert!(load_library_from_path(&as_dir).is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}
