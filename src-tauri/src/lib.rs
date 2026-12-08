mod ai;
mod db;
mod focus;
mod ingest;
mod library;
mod mcp;
mod media;
mod tutorial;
mod video_ai;
mod xmp;

use image::imageops::FilterType;
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Cursor;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::UNIX_EPOCH;
use tauri::async_runtime::spawn_blocking;
use tauri::Emitter;
use tokio::sync::Semaphore;
use walkdir::WalkDir;

pub(crate) const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "webp", "bmp", "tif", "tiff", "heic"];
pub(crate) const RAW_EXTS: &[&str] = &[
    "arw", "cr2", "cr3", "nef", "dng", "raf", "orf", "rw2", "pef", "srw", "3fr", "iiq",
];
pub(crate) const VIDEO_EXTS: &[&str] = &["mp4", "mov", "mkv", "avi", "webm", "m4v", "mts"];

static DECODE_SEMAPHORE: OnceLock<Arc<Semaphore>> = OnceLock::new();
static EXTRACT_CANCELLED: AtomicBool = AtomicBool::new(false);

fn decode_semaphore() -> Arc<Semaphore> {
    DECODE_SEMAPHORE
        .get_or_init(|| Arc::new(Semaphore::new(4)))
        .clone()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaItem {
    pub id: String,
    pub root_dir: String,
    pub dir_path: String,
    pub base_name: String,
    pub media_type: String, // "image" | "video"
    pub jpg_path: Option<String>,
    pub raw_path: Option<String>,
    pub video_path: Option<String>,
    pub status: String, // "pending" | "keep" | "reject"
    pub rating: u8,
    pub color_label: String,
    pub tags: Vec<String>,
    pub description: String,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub focal_length: Option<String>,
    pub date_taken: Option<String>,
    pub file_size: u64,
    pub modified_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ScopedItemChange {
    #[serde(default)]
    pub root_dir: String,
    #[serde(flatten)]
    pub change: db::ItemChange,
}

#[derive(Debug, Clone, Serialize)]
pub struct DropTarget {
    pub dir_path: String,
    pub focus_file: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExtractProgress {
    pub current: usize,
    pub total: usize,
    pub file_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractItem {
    #[serde(default)]
    pub root_dir: String,
    pub dir_path: String,
    pub jpg_path: Option<String>,
    pub raw_path: Option<String>,
    pub video_path: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CacheStats {
    pub total_bytes: u64,
    pub file_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractResult {
    pub extracted_images: usize,
    pub extracted_raws: usize,
    pub extracted_videos: usize,
    pub cancelled: bool,
    pub errors: Vec<String>,
}

pub(crate) fn is_ext_in(ext: &str, list: &[&str]) -> bool {
    list.iter().any(|&e| e.eq_ignore_ascii_case(ext))
}

fn file_meta(path: &Path) -> (u64, u64) {
    match fs::metadata(path) {
        Ok(meta) => {
            let size = meta.len();
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            (size, modified)
        }
        Err(_) => (0, 0),
    }
}

fn hash_key(text: &str) -> String {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    format!("{:x}", hasher.finish())
}

fn cache_key_for_file(path: &str) -> String {
    let (size, modified_ms) = file_meta(Path::new(path));
    hash_key(&format!("{}|{}|{}", path, size, modified_ms))
}

#[tauri::command]
async fn resolve_drop_path(path: String) -> Result<DropTarget, String> {
    spawn_blocking(move || {
        let p = Path::new(&path);
        if !p.exists() {
            return Err("拖入路径不存在".to_string());
        }
        if p.is_dir() {
            Ok(DropTarget {
                dir_path: path,
                focus_file: None,
            })
        } else {
            let parent = p
                .parent()
                .ok_or_else(|| "无法获取文件所在文件夹".to_string())?
                .to_string_lossy()
                .to_string();
            Ok(DropTarget {
                dir_path: parent,
                focus_file: Some(path),
            })
        }
    })
    .await
    .map_err(|e| format!("解析拖放路径异常: {}", e))?
}

pub(crate) fn scan_single_directory_sync(dir_path: &str, recursive: bool) -> Result<Vec<MediaItem>, String> {
    let root = Path::new(dir_path);
    if !root.exists() || !root.is_dir() {
        return Err(format!("所选路径不是有效文件夹: {}", dir_path));
    }

    let saved_map = db::load_saved_map(root).unwrap_or_default();

    let mut image_groups: std::collections::HashMap<(String, String), MediaItem> =
        std::collections::HashMap::new();
    let mut videos: Vec<MediaItem> = Vec::new();

    let walker = if recursive {
        WalkDir::new(root)
    } else {
        WalkDir::new(root).max_depth(1)
    };

    for entry in walker.into_iter().filter_map(|e| e.ok()) {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let file_name = match path.file_name().and_then(|n| n.to_str()) {
            Some(n) => n,
            None => continue,
        };
        if file_name.starts_with('.') {
            continue;
        }

        let ext = match path.extension().and_then(|e| e.to_str()) {
            Some(e) => e.to_lowercase(),
            None => continue,
        };

        let parent = path
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| dir_path.to_string());
        let stem = match path.file_stem().and_then(|s| s.to_str()) {
            Some(s) => s.to_string(),
            None => continue,
        };
        let path_str = path.to_string_lossy().to_string();
        let (size, modified_ms) = file_meta(path);

        if is_ext_in(&ext, IMAGE_EXTS) || is_ext_in(&ext, RAW_EXTS) {
            let key = (parent.clone(), stem.to_lowercase());
            let id = format!("{}|{}", parent, stem.to_lowercase());
            let saved = saved_map.get(&id);

            let item = image_groups.entry(key).or_insert_with(|| MediaItem {
                id,
                root_dir: dir_path.to_string(),
                dir_path: parent.clone(),
                base_name: stem.clone(),
                media_type: "image".to_string(),
                jpg_path: None,
                raw_path: None,
                video_path: None,
                status: saved
                    .map(|s| s.status.clone())
                    .unwrap_or_else(|| "pending".to_string()),
                rating: saved.map(|s| s.rating).unwrap_or(0),
                color_label: saved.map(|s| s.color_label.clone()).unwrap_or_default(),
                tags: saved.map(|s| s.tags.clone()).unwrap_or_default(),
                description: saved.map(|s| s.description.clone()).unwrap_or_default(),
                camera: saved.and_then(|s| s.camera.clone()),
                lens: saved.and_then(|s| s.lens.clone()),
                focal_length: saved.and_then(|s| s.focal_length.clone()),
                date_taken: saved.and_then(|s| s.date_taken.clone()),
                file_size: 0,
                modified_ms,
            });

            if is_ext_in(&ext, IMAGE_EXTS) {
                item.jpg_path = Some(path_str);
            } else {
                item.raw_path = Some(path_str);
            }
            item.file_size += size;
            if modified_ms > item.modified_ms {
                item.modified_ms = modified_ms;
            }
        } else if is_ext_in(&ext, VIDEO_EXTS) {
            let id = format!("{}|{}|{}", parent, stem.to_lowercase(), ext);
            let saved = saved_map.get(&id);
            videos.push(MediaItem {
                id,
                root_dir: dir_path.to_string(),
                dir_path: parent,
                base_name: format!("{}.{}", stem, ext),
                media_type: "video".to_string(),
                jpg_path: None,
                raw_path: None,
                video_path: Some(path_str),
                status: saved
                    .map(|s| s.status.clone())
                    .unwrap_or_else(|| "pending".to_string()),
                rating: saved.map(|s| s.rating).unwrap_or(0),
                color_label: saved.map(|s| s.color_label.clone()).unwrap_or_default(),
                tags: saved.map(|s| s.tags.clone()).unwrap_or_default(),
                description: saved.map(|s| s.description.clone()).unwrap_or_default(),
                camera: saved.and_then(|s| s.camera.clone()),
                lens: saved.and_then(|s| s.lens.clone()),
                focal_length: saved.and_then(|s| s.focal_length.clone()),
                date_taken: saved.and_then(|s| s.date_taken.clone()),
                file_size: size,
                modified_ms,
            });
        }
    }

    let mut items: Vec<MediaItem> = image_groups.into_values().collect();
    items.extend(videos);

    // Import metadata from existing XMP sidecars when DB has no record yet
    for item in &mut items {
        if item.status == "pending"
            && item.rating == 0
            && item.color_label.is_empty()
            && item.tags.is_empty()
            && item.description.is_empty()
        {
            if let Some(xmp_path) = xmp::xmp_path_for(
                item.jpg_path.as_deref(),
                item.raw_path.as_deref(),
                item.video_path.as_deref(),
            ) {
                if xmp_path.exists() {
                    if let Some(xmp_data) = xmp::read_xmp(&xmp_path) {
                        if let Some(s) = xmp_data.status {
                            item.status = s;
                        }
                        if let Some(r) = xmp_data.rating {
                            item.rating = r;
                        }
                        if let Some(c) = xmp_data.color_label {
                            item.color_label = c;
                        }
                        if !xmp_data.tags.is_empty() {
                            item.tags = xmp_data.tags;
                        }
                        if let Some(d) = xmp_data.description {
                            item.description = d;
                        }
                    }
                }
            }
        }
    }

    // Fast EXIF header indexing for sidebar camera/lens/focal/date filtering (cached in DB)
    for item in &mut items {
        if item.media_type != "image" {
            continue;
        }
        let saved = saved_map.get(&item.id);
        let has_cached_exif = saved.map_or(false, |s| {
            s.modified_ms == item.modified_ms
                && (s.camera.is_some()
                    || s.lens.is_some()
                    || s.focal_length.is_some()
                    || s.date_taken.is_some())
        });
        if !has_cached_exif {
            if let Some(src_path) = item.jpg_path.as_deref().or(item.raw_path.as_deref()) {
                let info = media::read_exif_header_fast(src_path);
                item.camera = info.camera.or(item.camera.take());
                item.lens = info.lens.or(item.lens.take());
                item.focal_length = info.focal_length.or(item.focal_length.take());
                item.date_taken = info.date_taken.or(item.date_taken.take());
            }
        }
    }

    items.sort_by(|a, b| {
        a.dir_path
            .cmp(&b.dir_path)
            .then_with(|| a.base_name.to_lowercase().cmp(&b.base_name.to_lowercase()))
    });

    // Sync scanned metadata into SQLite + FTS5 index
    let db_rows: Vec<db::ItemChange> = items
        .iter()
        .map(|i| db::ItemChange {
            id: i.id.clone(),
            dir_path: i.dir_path.clone(),
            base_name: i.base_name.clone(),
            media_type: i.media_type.clone(),
            jpg_path: i.jpg_path.clone(),
            raw_path: i.raw_path.clone(),
            video_path: i.video_path.clone(),
            status: i.status.clone(),
            rating: i.rating,
            color_label: i.color_label.clone(),
            tags: i.tags.clone(),
            description: i.description.clone(),
            camera: i.camera.clone(),
            lens: i.lens.clone(),
            focal_length: i.focal_length.clone(),
            date_taken: i.date_taken.clone(),
            modified_ms: i.modified_ms,
        })
        .collect();
    let _ = db::sync_scanned_items(root, &db_rows, &saved_map, recursive);

    Ok(items)
}

fn norm_dedup_key(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    if cfg!(target_os = "windows") {
        trimmed.to_lowercase()
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn scan_folders_sync(dir_paths: &[String], recursive: bool) -> Result<Vec<MediaItem>, String> {
    let mut seen_dirs = std::collections::HashSet::new();
    let mut seen_ids = std::collections::HashSet::new();
    let mut merged = Vec::new();

    for raw_dir in dir_paths {
        let trimmed = raw_dir.trim();
        if trimmed.is_empty() {
            continue;
        }
        let norm = norm_dedup_key(trimmed);
        if !seen_dirs.insert(norm) {
            continue;
        }
        let items = scan_single_directory_sync(trimmed, recursive)?;
        for item in items {
            let id_key = if cfg!(target_os = "windows") {
                item.id.to_lowercase()
            } else {
                item.id.clone()
            };
            if seen_ids.insert(id_key) {
                merged.push(item);
            }
        }
    }

    merged.sort_by(|a, b| {
        a.dir_path
            .cmp(&b.dir_path)
            .then_with(|| a.base_name.to_lowercase().cmp(&b.base_name.to_lowercase()))
    });

    Ok(merged)
}

#[tauri::command]
async fn scan_directory(dir_path: String, recursive: bool) -> Result<Vec<MediaItem>, String> {
    spawn_blocking(move || scan_single_directory_sync(&dir_path, recursive))
        .await
        .map_err(|e| format!("扫描任务异常: {}", e))?
}

#[tauri::command]
async fn scan_folders(dir_paths: Vec<String>, recursive: bool) -> Result<Vec<MediaItem>, String> {
    spawn_blocking(move || scan_folders_sync(&dir_paths, recursive))
        .await
        .map_err(|e| format!("扫描任务异常: {}", e))?
}

pub(crate) fn save_item_changes_sync(
    dir_path: Option<&str>,
    changes: &[ScopedItemChange],
    sync_xmp: bool,
) -> Result<(), String> {
    let mut grouped: std::collections::HashMap<String, Vec<db::ItemChange>> =
        std::collections::HashMap::new();
    for sc in changes {
        let root = if !sc.root_dir.is_empty() {
            sc.root_dir.clone()
        } else {
            dir_path
                .map(|s| s.to_string())
                .unwrap_or_else(|| sc.change.dir_path.clone())
        };
        grouped.entry(root).or_default().push(sc.change.clone());
    }

    for (root_str, group_changes) in &grouped {
        db::save_changes(Path::new(root_str), group_changes)?;
    }

    if sync_xmp {
        for sc in changes {
            let item = &sc.change;
            if let Some(xmp_path) = xmp::xmp_path_for(
                item.jpg_path.as_deref(),
                item.raw_path.as_deref(),
                item.video_path.as_deref(),
            ) {
                let has_data = item.status != "pending"
                    || item.rating > 0
                    || !item.color_label.is_empty()
                    || !item.tags.is_empty()
                    || !item.description.trim().is_empty();
                if has_data || xmp_path.exists() {
                    xmp::write_xmp(
                        &xmp_path,
                        &item.status,
                        item.rating,
                        &item.color_label,
                        &item.tags,
                        &item.description,
                    )?;
                }
            }
        }
    }
    Ok(())
}

#[tauri::command]
async fn save_item_changes(
    dir_path: Option<String>,
    changes: Vec<ScopedItemChange>,
    sync_xmp: bool,
) -> Result<(), String> {
    spawn_blocking(move || save_item_changes_sync(dir_path.as_deref(), &changes, sync_xmp))
        .await
        .map_err(|e| format!("保存更改异常: {}", e))?
}

#[tauri::command]
async fn search_fts(dir_paths: Vec<String>, query: String) -> Result<Vec<String>, String> {
    spawn_blocking(move || {
        let mut all_ids = Vec::new();
        for dp in dir_paths {
            let p = Path::new(&dp);
            if p.is_dir() {
                if let Ok(mut found) = db::search_fts(p, &query) {
                    all_ids.append(&mut found);
                }
            }
        }
        Ok(all_ids)
    })
    .await
    .map_err(|e| format!("搜索任务异常: {}", e))?
}

#[tauri::command]
async fn load_library(app: tauri::AppHandle) -> Result<library::LibraryStore, String> {
    spawn_blocking(move || library::load_library_sync(&app))
        .await
        .map_err(|e| format!("加载项目库异常: {}", e))?
}

#[tauri::command]
async fn save_library(
    app: tauri::AppHandle,
    store: library::LibraryStore,
) -> Result<(), String> {
    spawn_blocking(move || library::save_library_sync(&app, &store))
        .await
        .map_err(|e| format!("保存项目库异常: {}", e))?
}

#[tauri::command]
async fn ensure_tutorial_samples(
    app: tauri::AppHandle,
    reset_state: Option<bool>,
) -> Result<String, String> {
    spawn_blocking(move || {
        let dir_str = tutorial::ensure_tutorial_samples_sync(&app)?;
        if reset_state.unwrap_or(false) {
            let dir = Path::new(&dir_str);
            for suffix in ["", "-wal", "-shm"] {
                let db_f = dir.join(format!(".image_select.db{}", suffix));
                if db_f.exists() {
                    let _ = fs::remove_file(db_f);
                }
            }
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("xmp")).unwrap_or(false) {
                    let _ = fs::remove_file(p);
                }
            }
        }
        Ok(dir_str)
    })
    .await
    .map_err(|e| format!("生成示例图库异常: {}", e))?
}

#[tauri::command]
async fn get_raw_preview(raw_path: String) -> Result<String, String> {
    let _permit = decode_semaphore()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;

    spawn_blocking(move || ensure_raw_preview_sync(&raw_path))
        .await
        .map_err(|e| format!("RAW 预览任务异常: {}", e))?
}

pub(crate) fn ensure_raw_preview_sync(raw_path: &str) -> Result<String, String> {
    let cache_dir = std::env::temp_dir().join("image_select_cache").join("previews");
    fs::create_dir_all(&cache_dir).map_err(|e| e.to_string())?;

    let cache_file = cache_dir.join(format!("{}.jpg", cache_key_for_file(raw_path)));
    if cache_file.exists() {
        return Ok(cache_file.to_string_lossy().to_string());
    }

    let bytes = fs::read(raw_path).map_err(|e| format!("读取 RAW 失败: {}", e))?;
    if let Some(jpeg_slice) = extract_largest_embedded_jpeg(&bytes) {
        fs::write(&cache_file, jpeg_slice).map_err(|e| format!("写入预览缓存失败: {}", e))?;
        return Ok(cache_file.to_string_lossy().to_string());
    }

    // Fallback to Windows Shell thumbnail if RAW has no standard embedded JPEG stream
    media::extract_shell_thumbnail(Path::new(raw_path), &cache_file)?;
    Ok(cache_file.to_string_lossy().to_string())
}

fn ensure_video_thumb_sync(path: &str, thumb_dir: &Path, thumb_file: &Path) -> Result<String, String> {
    if thumb_file.exists() {
        return Ok(thumb_file.to_string_lossy().to_string());
    }
    fs::create_dir_all(thumb_dir).map_err(|e| e.to_string())?;
    if media::extract_shell_thumbnail(Path::new(path), thumb_file).is_ok() {
        return Ok(thumb_file.to_string_lossy().to_string());
    }
    let mut cmd = std::process::Command::new("ffmpeg");
    cmd.args([
        "-y",
        "-ss",
        "00:00:01",
        "-i",
        path,
        "-vframes",
        "1",
        "-vf",
        "scale=420:-1",
        &thumb_file.to_string_lossy(),
    ]);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(0x08000000);
    if cmd.status().map(|s| s.success()).unwrap_or(false) && thumb_file.exists() {
        return Ok(thumb_file.to_string_lossy().to_string());
    }
    Err("无法生成视频缩略图".to_string())
}

#[tauri::command]
async fn get_thumbnail(path: String, is_raw: bool, is_video: bool) -> Result<String, String> {
    let thumb_dir = std::env::temp_dir().join("image_select_cache").join("thumbs");
    let thumb_file = thumb_dir.join(format!("v2_{}.jpg", cache_key_for_file(&path)));
    if thumb_file.exists() {
        return Ok(thumb_file.to_string_lossy().to_string());
    }

    let _permit = decode_semaphore()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;

    spawn_blocking(move || {
        if thumb_file.exists() {
            return Ok(thumb_file.to_string_lossy().to_string());
        }
        fs::create_dir_all(&thumb_dir).map_err(|e| e.to_string())?;

        if is_video {
            return ensure_video_thumb_sync(&path, &thumb_dir, &thumb_file);
        }

        // Fast path: Windows Shell WIC / macOS sips subsampled decoder (~7x faster & honors EXIF orientation)
        if !is_raw {
            if media::extract_shell_thumbnail(Path::new(&path), &thumb_file).is_ok() {
                return Ok(thumb_file.to_string_lossy().to_string());
            }
            if let Ok(meta) = fs::metadata(&path) {
                if meta.len() <= 180_000 {
                    return Ok(path);
                }
            }
        }

        let source_bytes = if is_raw {
            // For RAW thumbnails, prefer a medium embedded JPEG (~80KB-1.5MB) if present for speed
            let raw_bytes = fs::read(&path).map_err(|e| e.to_string())?;
            if let Some(med) = extract_medium_embedded_jpeg(&raw_bytes) {
                med.to_vec()
            } else {
                let preview_path = ensure_raw_preview_sync(&path)?;
                fs::read(&preview_path).map_err(|e| e.to_string())?
            }
        } else {
            fs::read(&path).map_err(|e| e.to_string())?
        };

        let decoded = image::load_from_memory(&source_bytes)
            .map_err(|e| format!("解码图片失败: {}", e))?;
        let oriented = media::apply_exif_orientation(decoded, &source_bytes);

        let thumb = if oriented.width() > 420 || oriented.height() > 420 {
            oriented.resize(420, 420, FilterType::Triangle)
        } else {
            oriented
        };

        let mut out = Cursor::new(Vec::with_capacity(32_768));
        thumb
            .write_to(&mut out, image::ImageFormat::Jpeg)
            .map_err(|e| format!("编码缩略图失败: {}", e))?;

        fs::write(&thumb_file, out.into_inner()).map_err(|e| format!("写入缩略图失败: {}", e))?;
        Ok(thumb_file.to_string_lossy().to_string())
    })
    .await
    .map_err(|e| format!("缩略图任务异常: {}", e))?
}

pub(crate) fn get_media_details_sync(
    jpg_path: Option<&str>,
    raw_path: Option<&str>,
    video_path: Option<&str>,
) -> Result<media::MediaDetails, String> {
    if let Some(vid) = video_path {
        let thumb_dir = std::env::temp_dir().join("image_select_cache").join("thumbs");
        let thumb_file = thumb_dir.join(format!("v2_{}.jpg", cache_key_for_file(vid)));
        let thumb_src = if thumb_file.exists() {
            Some(thumb_file.to_string_lossy().to_string())
        } else {
            ensure_video_thumb_sync(vid, &thumb_dir, &thumb_file).ok()
        };
        let histogram = thumb_src
            .as_deref()
            .and_then(media::compute_histogram_from_path);
        return Ok(media::MediaDetails {
            exif: media::ExifInfo::default(),
            histogram,
            focus: None,
        });
    }

    let exif_src = jpg_path.or(raw_path);
    let exif = exif_src.map(media::read_exif_info).unwrap_or_default();
    let focus = focus::extract_focus_overlay(jpg_path, raw_path);

    // Compute histogram from cached thumbnail/preview for speed
    let hist_src = if let Some(jpg) = jpg_path {
        let thumb_file = std::env::temp_dir()
            .join("image_select_cache")
            .join("thumbs")
            .join(format!("v2_{}.jpg", cache_key_for_file(jpg)));
        if thumb_file.exists() {
            Some(thumb_file.to_string_lossy().to_string())
        } else {
            Some(jpg.to_string())
        }
    } else if let Some(raw) = raw_path {
        ensure_raw_preview_sync(raw).ok()
    } else {
        None
    };

    let histogram = hist_src
        .as_deref()
        .and_then(media::compute_histogram_from_path);

    Ok(media::MediaDetails {
        exif,
        histogram,
        focus,
    })
}

#[tauri::command]
async fn get_media_details(
    jpg_path: Option<String>,
    raw_path: Option<String>,
    video_path: Option<String>,
) -> Result<media::MediaDetails, String> {
    spawn_blocking(move || {
        get_media_details_sync(
            jpg_path.as_deref(),
            raw_path.as_deref(),
            video_path.as_deref(),
        )
    })
    .await
    .map_err(|e| format!("读取媒体信息异常: {}", e))?
}

/// Scans a RAW binary buffer for embedded JPEG streams (SOI FF D8 FF ... EOI FF D9).
/// When `prefer_medium` is true, prefers a medium stream (~80KB-1.5MB) ideal for thumbnails.
fn extract_embedded_jpeg(data: &[u8], prefer_medium: bool) -> Option<&[u8]> {
    let mut medium: Option<&[u8]> = None;
    let mut largest: Option<&[u8]> = None;
    let mut i = 0;
    let len = data.len();

    while i + 3 < len {
        if let Some(pos) = data[i..].windows(3).position(|w| w == [0xFF, 0xD8, 0xFF]) {
            let start = i + pos;
            if start + 3 < len && matches!(data[start + 3], 0xE0 | 0xE1 | 0xDB | 0xC0 | 0xFE) {
                if let Some(end_rel) = data[start + 4..].windows(2).position(|w| w == [0xFF, 0xD9]) {
                    let end = start + 4 + end_rel + 2;
                    let candidate = &data[start..end];
                    if candidate.len() >= 30_000 {
                        if largest.map_or(true, |b| candidate.len() > b.len()) {
                            largest = Some(candidate);
                        }
                        if prefer_medium && (80_000..=1_500_000).contains(&candidate.len()) {
                            if medium.map_or(true, |m| candidate.len() > m.len()) {
                                medium = Some(candidate);
                            }
                        }
                    }
                    i = end;
                    continue;
                } else {
                    break;
                }
            }
            i = start + 3;
        } else {
            break;
        }
    }

    if prefer_medium {
        medium.or(largest)
    } else {
        largest
    }
}

fn extract_medium_embedded_jpeg(data: &[u8]) -> Option<&[u8]> {
    extract_embedded_jpeg(data, true)
}

fn extract_largest_embedded_jpeg(data: &[u8]) -> Option<&[u8]> {
    extract_embedded_jpeg(data, false)
}

pub(crate) fn unique_dest_path(dest_dir: &Path, file_name: &std::ffi::OsStr) -> PathBuf {
    let candidate = dest_dir.join(file_name);
    if !candidate.exists() {
        return candidate;
    }

    let p = Path::new(file_name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");

    for idx in 1..10000 {
        let new_name = if ext.is_empty() {
            format!("{}_{}", stem, idx)
        } else {
            format!("{}_{}.{}", stem, idx, ext)
        };
        let next = dest_dir.join(new_name);
        if !next.exists() {
            return next;
        }
    }
    candidate
}

fn transfer_file(src: &Path, dest_dir: &Path, is_move: bool) -> Result<(), String> {
    fs::create_dir_all(dest_dir).map_err(|e| format!("创建目录失败: {}", e))?;
    let file_name = src.file_name().ok_or_else(|| "无效文件名".to_string())?;
    let dest = unique_dest_path(dest_dir, file_name);

    if is_move {
        if fs::rename(src, &dest).is_err() {
            fs::copy(src, &dest).map_err(|e| format!("复制失败: {}", e))?;
            fs::remove_file(src).map_err(|e| format!("删除原文件失败: {}", e))?;
        }
    } else {
        fs::copy(src, &dest).map_err(|e| format!("复制失败: {}", e))?;
    }
    Ok(())
}

#[tauri::command]
fn cancel_extract() {
    EXTRACT_CANCELLED.store(true, Ordering::SeqCst);
}

pub(crate) fn sanitize_folder_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "未分类".to_string()
    } else {
        trimmed.to_string()
    }
}

fn resolve_extract_dest(
    target_root: &Path,
    root_dir: &str,
    item: &ExtractItem,
    folder_layout: &str,
    type_subdir: &str,
    prefix_root_name: bool,
) -> PathBuf {
    match folder_layout {
        "by_type" => target_root.join(type_subdir),
        "by_tag" => {
            let folder = item
                .tags
                .first()
                .map(|t| sanitize_folder_name(t))
                .unwrap_or_else(|| "未打标签".to_string());
            target_root.join(folder)
        }
        "preserve_rel" => {
            let base_root = if prefix_root_name {
                let root_name = Path::new(root_dir)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(sanitize_folder_name)
                    .unwrap_or_else(|| "Folder".to_string());
                target_root.join(root_name)
            } else {
                target_root.to_path_buf()
            };
            if let Ok(rel) = Path::new(&item.dir_path).strip_prefix(Path::new(root_dir)) {
                if !rel.as_os_str().is_empty() {
                    return base_root.join(rel);
                }
            }
            base_root
        }
        _ => target_root.to_path_buf(),
    }
}

pub(crate) fn extract_kept_files_sync(
    app: Option<&tauri::AppHandle>,
    items: Vec<ExtractItem>,
    root_dir: &str,
    target_dir: &str,
    mode: &str,
    raw_option: &str,
    folder_layout: &str,
) -> Result<ExtractResult, String> {
    let target_root = Path::new(target_dir);
    fs::create_dir_all(target_root).map_err(|e| format!("无法创建目标目录: {}", e))?;

    let is_move = mode == "move";
    let total = items.len();
    let multi_root = {
        let mut roots = std::collections::HashSet::new();
        for it in &items {
            let r = if it.root_dir.is_empty() {
                root_dir
            } else {
                it.root_dir.as_str()
            };
            if !r.is_empty() {
                roots.insert(r.trim_end_matches(['/', '\\']).to_lowercase());
            }
        }
        roots.len() > 1
    };

    let mut result = ExtractResult {
        extracted_images: 0,
        extracted_raws: 0,
        extracted_videos: 0,
        cancelled: false,
        errors: Vec::new(),
    };

    for (idx, item) in items.into_iter().enumerate() {
        if EXTRACT_CANCELLED.load(Ordering::SeqCst) {
            result.cancelled = true;
            break;
        }

        let item_root = if item.root_dir.is_empty() {
            root_dir
        } else {
            item.root_dir.as_str()
        };

        let display_path = item
            .jpg_path
            .as_deref()
            .or(item.raw_path.as_deref())
            .or(item.video_path.as_deref())
            .unwrap_or("");
        let file_name = Path::new(display_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();

        if let Some(handle) = app {
            let _ = handle.emit(
                "extract-progress",
                ExtractProgress {
                    current: idx + 1,
                    total,
                    file_name,
                },
            );
        }

        if let Some(jpg) = &item.jpg_path {
            if raw_option != "raw_only" {
                let dest_dir = resolve_extract_dest(
                    target_root,
                    item_root,
                    &item,
                    folder_layout,
                    "JPG",
                    multi_root,
                );
                match transfer_file(Path::new(jpg), &dest_dir, is_move) {
                    Ok(_) => result.extracted_images += 1,
                    Err(e) => result.errors.push(format!("{}: {}", jpg, e)),
                }
            }
        }

        if let Some(raw) = &item.raw_path {
            if raw_option != "jpg_only" {
                let dest_dir = resolve_extract_dest(
                    target_root,
                    item_root,
                    &item,
                    folder_layout,
                    "RAW",
                    multi_root,
                );
                match transfer_file(Path::new(raw), &dest_dir, is_move) {
                    Ok(_) => result.extracted_raws += 1,
                    Err(e) => result.errors.push(format!("{}: {}", raw, e)),
                }
            }
        }

        if let Some(vid) = &item.video_path {
            let dest_dir = resolve_extract_dest(
                target_root,
                item_root,
                &item,
                folder_layout,
                "Video",
                multi_root,
            );
            match transfer_file(Path::new(vid), &dest_dir, is_move) {
                Ok(_) => result.extracted_videos += 1,
                Err(e) => result.errors.push(format!("{}: {}", vid, e)),
            }
        }

        if let Some(xmp_src) = xmp::xmp_path_for(
            item.jpg_path.as_deref(),
            item.raw_path.as_deref(),
            item.video_path.as_deref(),
        ) {
            if xmp_src.exists() {
                let type_sub = if item.raw_path.is_some() && raw_option != "jpg_only" {
                    "RAW"
                } else if item.jpg_path.is_some() {
                    "JPG"
                } else {
                    "Video"
                };
                let xmp_dest_dir = resolve_extract_dest(
                    target_root,
                    item_root,
                    &item,
                    folder_layout,
                    type_sub,
                    multi_root,
                );
                let _ = transfer_file(&xmp_src, &xmp_dest_dir, is_move);
            }
        }
    }

    Ok(result)
}

#[tauri::command]
async fn extract_kept_files(
    app: tauri::AppHandle,
    items: Vec<ExtractItem>,
    root_dir: String,
    target_dir: String,
    mode: String,
    raw_option: String,
    folder_layout: String,
) -> Result<ExtractResult, String> {
    EXTRACT_CANCELLED.store(false, Ordering::SeqCst);

    spawn_blocking(move || {
        extract_kept_files_sync(
            Some(&app),
            items,
            &root_dir,
            &target_dir,
            &mode,
            &raw_option,
            &folder_layout,
        )
    })
    .await
    .map_err(|e| format!("提取任务异常: {}", e))?
}

#[tauri::command]
async fn prefetch_raw_previews(paths: Vec<String>) -> Result<(), String> {
    for p in paths.into_iter().take(12) {
        let permit = match decode_semaphore().clone().acquire_owned().await {
            Ok(perm) => perm,
            Err(_) => break,
        };
        tauri::async_runtime::spawn_blocking(move || {
            let _p = permit;
            let _ = ensure_raw_preview_sync(&p);
        });
    }
    Ok(())
}

#[tauri::command]
async fn get_cache_stats() -> Result<CacheStats, String> {
    spawn_blocking(|| {
        let cache_root = std::env::temp_dir().join("image_select_cache");
        if !cache_root.exists() {
            return Ok(CacheStats {
                total_bytes: 0,
                file_count: 0,
            });
        }
        let mut total_bytes = 0u64;
        let mut file_count = 0usize;
        for entry in WalkDir::new(&cache_root).into_iter().filter_map(|e| e.ok()) {
            if entry.path().is_file() {
                if let Ok(meta) = entry.metadata() {
                    total_bytes += meta.len();
                    file_count += 1;
                }
            }
        }
        Ok(CacheStats {
            total_bytes,
            file_count,
        })
    })
    .await
    .map_err(|e| format!("读取缓存信息失败: {}", e))?
}

#[tauri::command]
async fn clear_cache() -> Result<(), String> {
    spawn_blocking(|| {
        let cache_root = std::env::temp_dir().join("image_select_cache");
        if cache_root.exists() {
            fs::remove_dir_all(&cache_root).map_err(|e| format!("清理缓存失败: {}", e))?;
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("清理缓存异常: {}", e))?
}

#[allow(dead_code)]
pub(crate) fn encode_ps_utf16le_base64(script: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bytes = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let mut out = String::with_capacity(((bytes.len() + 2) / 3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = if chunk.len() > 1 { chunk[1] as usize } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as usize } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(triple >> 18) & 0x3F] as char);
        out.push(TABLE[(triple >> 12) & 0x3F] as char);
        out.push(if chunk.len() > 1 { TABLE[(triple >> 6) & 0x3F] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[triple & 0x3F] as char } else { '=' });
    }
    out
}

#[cfg(target_os = "windows")]
fn open_win32_dialog(
    owner: Option<isize>,
    title: &str,
    pick_folders: bool,
    filters: &[(&str, &str)],
) -> Result<Option<String>, String> {
    use std::ffi::c_void;
    use windows::core::{HRESULT, PCWSTR};
    use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
        FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
    };

    unsafe {
        let hr_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let should_uninit = hr_init.is_ok();

        let res = (|| -> Result<Option<String>, String> {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)
                .map_err(|e| format!("打开系统选择器失败: {}", e))?;

            let mut flags = FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
            if pick_folders {
                flags |= FOS_PICKFOLDERS;
            } else {
                flags |= FOS_FILEMUSTEXIST;
            }
            let opts = dialog.GetOptions().unwrap_or_default();
            let _ = dialog.SetOptions(opts | flags);

            // Keep wide buffers alive through dialog.Show()
            let owned_pairs: Vec<(Vec<u16>, Vec<u16>)> = filters
                .iter()
                .map(|(n, s)| {
                    (
                        n.encode_utf16().chain(std::iter::once(0)).collect(),
                        s.encode_utf16().chain(std::iter::once(0)).collect(),
                    )
                })
                .collect();
            if !owned_pairs.is_empty() {
                let specs: Vec<COMDLG_FILTERSPEC> = owned_pairs
                    .iter()
                    .map(|(n, s)| COMDLG_FILTERSPEC {
                        pszName: PCWSTR(n.as_ptr()),
                        pszSpec: PCWSTR(s.as_ptr()),
                    })
                    .collect();
                let _ = dialog.SetFileTypes(&specs);
                let _ = dialog.SetFileTypeIndex(1);
            }

            let title_wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
            let _ = dialog.SetTitle(PCWSTR(title_wide.as_ptr()));

            let owner_hwnd = owner
                .filter(|&h| h != 0)
                .map(|h| HWND(h as *mut c_void));

            let cancelled_hr = HRESULT::from_win32(ERROR_CANCELLED.0);
            match dialog.Show(owner_hwnd) {
                Ok(()) => {
                    let item = dialog
                        .GetResult()
                        .map_err(|e| format!("获取所选路径失败: {}", e))?;
                    let pwstr = item
                        .GetDisplayName(SIGDN_FILESYSPATH)
                        .map_err(|e| format!("读取路径失败: {}", e))?;
                    let path_str = pwstr.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(pwstr.0 as *const c_void));
                    let trimmed = path_str.trim().to_string();
                    if trimmed.is_empty() {
                        Ok(None)
                    } else {
                        Ok(Some(trimmed))
                    }
                }
                Err(e) if e.code() == cancelled_hr => Ok(None),
                Err(e) => Err(format!("文件选择框异常: {}", e)),
            }
        })();

        if should_uninit {
            CoUninitialize();
        }
        res
    }
}

#[cfg(target_os = "macos")]
fn pick_scope_file_macos(title: &str) -> Result<Option<String>, String> {
    let script = "on run argv\ntry\nreturn POSIX path of (choose file with prompt (item 1 of argv) of type {\"org.openxmlformats.wordprocessingml.document\", \"public.plain-text\", \"net.daringfireball.markdown\", \"public.comma-separated-values-text\"})\non error number -128\nreturn \"\"\nend try\nend run";
    let output = std::process::Command::new("osascript")
        .args(["-e", script, title])
        .output()
        .map_err(|e| format!("打开 macOS 文件选择器失败: {}", e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("选择文件失败: {}", stderr.trim()));
    }
    let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if raw.is_empty() {
        Ok(None)
    } else {
        Ok(Some(raw))
    }
}

#[tauri::command]
async fn pick_scope_file(window: tauri::Window, title: String) -> Result<Option<String>, String> {
    #[cfg(target_os = "windows")]
    {
        let owner = window.hwnd().ok().map(|h| h.0 as isize);
        spawn_blocking(move || {
            open_win32_dialog(
                owner,
                &title,
                false,
                &[
                    ("标签范围文档 (Word / TXT / MD / CSV)", "*.docx;*.txt;*.md;*.csv"),
                    ("所有文件", "*.*"),
                ],
            )
        })
        .await
        .map_err(|e| format!("选择文件异常: {}", e))?
    }
    #[cfg(target_os = "macos")]
    {
        let _ = window;
        spawn_blocking(move || pick_scope_file_macos(&title))
            .await
            .map_err(|e| format!("选择文件异常: {}", e))?
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (window, title);
        Err("当前系统暂不支持文件选择框".to_string())
    }
}

#[cfg(target_os = "macos")]
fn pick_folder_macos(title: &str) -> Result<Option<String>, String> {
    let script = "on run argv\ntry\nreturn POSIX path of (choose folder with prompt (item 1 of argv))\non error number -128\nreturn \"\"\nend try\nend run";
    let output = std::process::Command::new("osascript")
        .args(["-e", script, title])
        .output()
        .map_err(|e| format!("打开 macOS 文件夹选择器失败: {}", e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("选择文件夹失败: {}", stderr.trim()));
    }
    let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if raw.is_empty() {
        return Ok(None);
    }
    let cleaned = if raw == "/" {
        raw
    } else {
        raw.trim_end_matches('/').to_string()
    };
    Ok(Some(cleaned))
}

#[tauri::command]
async fn pick_folder(window: tauri::Window, title: String) -> Result<Option<String>, String> {
    #[cfg(target_os = "windows")]
    {
        let owner = window.hwnd().ok().map(|h| h.0 as isize);
        spawn_blocking(move || open_win32_dialog(owner, &title, true, &[]))
            .await
            .map_err(|e| format!("选择文件夹异常: {}", e))?
    }
    #[cfg(target_os = "macos")]
    {
        let _ = window;
        spawn_blocking(move || pick_folder_macos(&title))
            .await
            .map_err(|e| format!("选择文件夹异常: {}", e))?
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (window, title);
        Err("当前系统暂不支持目录选择框".to_string())
    }
}

#[tauri::command]
async fn copy_files_to_clipboard(paths: Vec<String>) -> Result<(), String> {
    if paths.is_empty() {
        return Err("没有可复制的文件".to_string());
    }
    spawn_blocking(move || {
        #[cfg(target_os = "windows")]
        {
            let joined: Vec<String> = paths
                .into_iter()
                .filter(|p| Path::new(p).exists())
                .map(|p| format!("'{}'", p.replace('\'', "''")))
                .collect();
            if joined.is_empty() {
                return Err("目标文件不存在".to_string());
            }
            let script = format!(
                "Add-Type -AssemblyName System.Windows.Forms; $c = New-Object System.Collections.Specialized.StringCollection; @({}) | ForEach-Object {{ [void]$c.Add($_) }}; [System.Windows.Forms.Clipboard]::SetFileDropList($c)",
                joined.join(",")
            );
            let encoded = encode_ps_utf16le_base64(&script);
            let mut cmd = std::process::Command::new("powershell");
            cmd.args(["-NoProfile", "-STA", "-EncodedCommand", &encoded]);
            cmd.creation_flags(0x08000000);
            let status = cmd
                .status()
                .map_err(|e| format!("调用剪贴板失败: {}", e))?;
            if status.success() {
                Ok(())
            } else {
                Err("写入剪贴板失败".to_string())
            }
        }
        #[cfg(target_os = "macos")]
        {
            let valid: Vec<String> = paths
                .into_iter()
                .filter(|p| Path::new(p).exists())
                .collect();
            if valid.is_empty() {
                return Err("目标文件不存在".to_string());
            }
            let jxa = "ObjC.import('AppKit'); function run(argv) { const arr = $.NSMutableArray.alloc.init; for (let i = 0; i < argv.length; i++) { arr.addObject($.NSURL.fileURLWithPath($(argv[i]))); } const pb = $.NSPasteboard.generalPasteboard; pb.clearContents; pb.writeObjects(arr); }";
            let status = std::process::Command::new("osascript")
                .args(["-l", "JavaScript", "-e", jxa])
                .args(&valid)
                .status()
                .map_err(|e| format!("调用 macOS 剪贴板失败: {}", e))?;
            if status.success() {
                Ok(())
            } else {
                Err("写入 macOS 剪贴板失败".to_string())
            }
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            let _ = paths;
            Err("当前系统暂不支持复制文件到剪贴板".to_string())
        }
    })
    .await
    .map_err(|e| format!("剪贴板任务异常: {}", e))?
}

#[tauri::command]
fn reveal_in_explorer(path: String) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let normalized = path.replace('/', "\\");
        std::process::Command::new("explorer")
            .args(["/select,", &normalized])
            .spawn()
            .map_err(|e| format!("打开文件管理器失败: {}", e))?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .args(["-R", &path])
            .spawn()
            .map_err(|e| format!("在访达中显示失败: {}", e))?;
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = path;
    }
    Ok(())
}

#[tauri::command]
fn open_with_default_app(path: String) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let normalized = path.replace('/', "\\");
        std::process::Command::new("explorer")
            .arg(&normalized)
            .spawn()
            .map_err(|e| format!("打开默认应用失败: {}", e))?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&path)
            .spawn()
            .map_err(|e| format!("打开默认应用失败: {}", e))?;
    }
    Ok(())
}

#[tauri::command]
async fn list_card_drives() -> Result<Vec<ingest::CardDriveInfo>, String> {
    spawn_blocking(ingest::list_removable_drives_sync)
        .await
        .map_err(|e| format!("读取存储卡列表异常: {}", e))
}

#[tauri::command]
async fn scan_ingest_source(source_dir: String) -> Result<ingest::IngestScanSummary, String> {
    spawn_blocking(move || ingest::scan_ingest_source_sync(&source_dir))
        .await
        .map_err(|e| format!("扫描源目录异常: {}", e))?
}

#[tauri::command]
async fn start_card_ingest(
    app: tauri::AppHandle,
    req: ingest::IngestRequest,
) -> Result<ingest::IngestResult, String> {
    spawn_blocking(move || ingest::run_ingest_sync(Some(&app), req))
        .await
        .map_err(|e| format!("拷卡任务异常: {}", e))?
}

#[tauri::command]
fn cancel_card_ingest() {
    ingest::INGEST_CANCELLED.store(true, Ordering::SeqCst);
}

#[tauri::command]
async fn eject_card_drive(path: String) -> Result<(), String> {
    spawn_blocking(move || ingest::eject_drive_sync(&path))
        .await
        .map_err(|e| format!("弹出存储卡异常: {}", e))?
}

pub(crate) fn decode_oriented_display_image(
    jpg_path: Option<&str>,
    raw_path: Option<&str>,
) -> Result<image::DynamicImage, String> {
    if let Some(jpg) = jpg_path {
        let bytes = fs::read(jpg).map_err(|e| format!("读取图片失败: {}", e))?;
        match image::load_from_memory(&bytes) {
            Ok(im) => Ok(media::apply_exif_orientation(im, &bytes)),
            Err(_) => {
                let fallback = std::env::temp_dir()
                    .join("image_select_cache")
                    .join("peaking_tmp")
                    .join(format!("{}.jpg", cache_key_for_file(jpg)));
                if !fallback.exists() {
                    if let Some(p) = fallback.parent() {
                        let _ = fs::create_dir_all(p);
                    }
                    media::extract_shell_thumbnail(Path::new(jpg), &fallback)
                        .map_err(|_| "该图片格式暂不支持像素分析".to_string())?;
                }
                image::open(&fallback).map_err(|e| format!("解码图片失败: {}", e))
            }
        }
    } else if let Some(raw) = raw_path {
        let preview_path = ensure_raw_preview_sync(raw)?;
        image::open(&preview_path).map_err(|e| format!("解码RAW预览失败: {}", e))
    } else {
        Err("未提供可分析的图片路径".to_string())
    }
}

#[tauri::command]
async fn get_focus_peaking_map(
    jpg_path: Option<String>,
    raw_path: Option<String>,
) -> Result<tauri::ipc::Response, String> {
    let _permit = decode_semaphore()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;

    spawn_blocking(move || -> Result<tauri::ipc::Response, String> {
        let decoded = decode_oriented_display_image(jpg_path.as_deref(), raw_path.as_deref())?;
        let payload = focus::compute_peaking_payload_from_image(decoded);
        Ok(tauri::ipc::Response::new(payload))
    })
    .await
    .map_err(|e| format!("峰值对焦计算异常: {}", e))?
}

#[tauri::command]
async fn get_exposure_clipping_map(
    jpg_path: Option<String>,
    raw_path: Option<String>,
) -> Result<tauri::ipc::Response, String> {
    let _permit = decode_semaphore()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;

    spawn_blocking(move || -> Result<tauri::ipc::Response, String> {
        let decoded = decode_oriented_display_image(jpg_path.as_deref(), raw_path.as_deref())?;
        let payload = focus::compute_clipping_payload_from_image(decoded);
        Ok(tauri::ipc::Response::new(payload))
    })
    .await
    .map_err(|e| format!("曝光斑马纹计算异常: {}", e))?
}

#[derive(Debug, Clone, Deserialize)]
pub struct TrashTarget {
    pub id: String,
    #[serde(default)]
    pub root_dir: String,
    pub dir_path: String,
    pub jpg_path: Option<String>,
    pub raw_path: Option<String>,
    pub video_path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrashResult {
    pub trashed_ids: Vec<String>,
    pub trashed_files: usize,
    pub errors: Vec<String>,
}

fn collect_item_trash_paths(target: &TrashTarget) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for opt in [&target.jpg_path, &target.raw_path, &target.video_path] {
        if let Some(p_str) = opt {
            let p = PathBuf::from(p_str);
            if p.exists() && seen.insert(p_str.to_lowercase()) {
                paths.push(p.clone());
            }
            let xmp = p.with_extension("xmp");
            if xmp.exists() {
                let xs = xmp.to_string_lossy().to_lowercase();
                if seen.insert(xs) {
                    paths.push(xmp);
                }
            }
            let xmp_upper = p.with_extension("XMP");
            if xmp_upper.exists() {
                let xs = xmp_upper.to_string_lossy().to_lowercase();
                if seen.insert(xs) {
                    paths.push(xmp_upper);
                }
            }
        }
    }
    paths
}

#[cfg(target_os = "windows")]
fn move_paths_to_system_trash(paths: &[PathBuf]) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
        FO_DELETE, SHFILEOPSTRUCTW,
    };

    if paths.is_empty() {
        return Ok(());
    }

    let mut from_utf16: Vec<u16> = Vec::new();
    for p in paths {
        let abs = fs::canonicalize(p).unwrap_or_else(|_| p.clone());
        let s = abs.to_string_lossy();
        let clean = s.strip_prefix(r"\\?\").unwrap_or(&s);
        from_utf16.extend(clean.encode_utf16());
        from_utf16.push(0);
    }
    from_utf16.push(0);

    let mut op = SHFILEOPSTRUCTW {
        hwnd: Default::default(),
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from_utf16.as_ptr()),
        pTo: PCWSTR::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT).0 as u16,
        fAnyOperationsAborted: false.into(),
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: PCWSTR::null(),
    };

    let code = unsafe { SHFileOperationW(&mut op) };
    if code == 0 && !op.fAnyOperationsAborted.as_bool() {
        Ok(())
    } else {
        Err(format!("移入回收站失败 (错误码 {})", code))
    }
}

#[cfg(target_os = "macos")]
fn move_paths_to_system_trash(paths: &[PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let jxa = "ObjC.import('Foundation'); function run(argv) { const fm = $.NSFileManager.defaultManager; for (let i = 0; i < argv.length; i++) { const u = $.NSURL.fileURLWithPath($(argv[i])); if (!fm.trashItemAtURLResultingItemURLError(u, null, null)) { throw new Error('trash failed: ' + argv[i]); } } }";
    let args: Vec<String> = paths
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    let status = std::process::Command::new("osascript")
        .args(["-l", "JavaScript", "-e", jxa])
        .args(&args)
        .status()
        .map_err(|e| format!("调用 macOS 废纸篓失败: {}", e))?;
    if status.success() {
        Ok(())
    } else {
        Err("移入 macOS 废纸篓失败".to_string())
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn move_paths_to_system_trash(_paths: &[PathBuf]) -> Result<(), String> {
    Err("当前系统暂不支持移入系统回收站".to_string())
}

#[tauri::command]
async fn move_items_to_trash(targets: Vec<TrashTarget>) -> Result<TrashResult, String> {
    spawn_blocking(move || {
        let mut trashed_ids = Vec::new();
        let mut trashed_files = 0usize;
        let mut errors = Vec::new();
        let mut deleted_by_root: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();

        for target in targets {
            let paths = collect_item_trash_paths(&target);
            if paths.is_empty() {
                // Already missing on disk — clean DB record
                let root = if !target.root_dir.is_empty() {
                    target.root_dir.clone()
                } else {
                    target.dir_path.clone()
                };
                deleted_by_root.entry(root).or_default().push(target.id.clone());
                trashed_ids.push(target.id);
                continue;
            }
            match move_paths_to_system_trash(&paths) {
                Ok(()) => {
                    trashed_files += paths.len();
                    let root = if !target.root_dir.is_empty() {
                        target.root_dir.clone()
                    } else {
                        target.dir_path.clone()
                    };
                    deleted_by_root.entry(root).or_default().push(target.id.clone());
                    trashed_ids.push(target.id);
                }
                Err(e) => errors.push(format!("{}: {}", target.id, e)),
            }
        }

        for (root, ids) in &deleted_by_root {
            if let Err(e) = db::delete_items(Path::new(root), ids) {
                errors.push(format!("清理索引失败 ({}): {}", root, e));
            }
        }

        Ok(TrashResult {
            trashed_ids,
            trashed_files,
            errors,
        })
    })
    .await
    .map_err(|e| format!("移入回收站任务异常: {}", e))?
}

#[derive(Debug, Clone, Deserialize)]
pub struct SharpnessTarget {
    pub id: String,
    pub jpg_path: Option<String>,
    pub raw_path: Option<String>,
}

pub(crate) fn analyze_sharpness_batch_sync(
    items: &[SharpnessTarget],
) -> Result<Vec<focus::SharpnessScore>, String> {
    let mut results = Vec::with_capacity(items.len());
    for target in items {
        let Ok(img) = decode_oriented_display_image(
            target.jpg_path.as_deref(),
            target.raw_path.as_deref(),
        ) else {
            continue;
        };
        let focus_meta =
            focus::extract_focus_overlay(target.jpg_path.as_deref(), target.raw_path.as_deref());
        let af_boxes = focus_meta.as_ref().map(|m| m.boxes.as_slice());
        let (score, hx, hy) = focus::compute_sharpness_and_hotspot(&img, af_boxes);
        results.push(focus::SharpnessScore {
            id: target.id.clone(),
            score,
            hotspot_x: hx,
            hotspot_y: hy,
        });
    }
    Ok(results)
}

#[tauri::command]
async fn analyze_sharpness_batch(
    items: Vec<SharpnessTarget>,
) -> Result<Vec<focus::SharpnessScore>, String> {
    spawn_blocking(move || analyze_sharpness_batch_sync(&items))
        .await
        .map_err(|e| format!("锐度分析任务异常: {}", e))?
}

#[tauri::command]
async fn get_focus_crop_preview(
    jpg_path: Option<String>,
    raw_path: Option<String>,
    norm_x: Option<f32>,
    norm_y: Option<f32>,
    crop_size: Option<u32>,
) -> Result<tauri::ipc::Response, String> {
    let _permit = decode_semaphore()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;

    spawn_blocking(move || -> Result<tauri::ipc::Response, String> {
        let img = decode_oriented_display_image(jpg_path.as_deref(), raw_path.as_deref())?;
        let (hx, hy) = if let (Some(x), Some(y)) = (norm_x, norm_y) {
            (x, y)
        } else {
            let focus_meta =
                focus::extract_focus_overlay(jpg_path.as_deref(), raw_path.as_deref());
            let af_boxes = focus_meta.as_ref().map(|m| m.boxes.as_slice());
            let (_, auto_x, auto_y) = focus::compute_sharpness_and_hotspot(&img, af_boxes);
            (auto_x, auto_y)
        };
        let jpeg = focus::extract_focus_crop_jpeg(&img, hx, hy, crop_size.unwrap_or(320))?;
        Ok(tauri::ipc::Response::new(jpeg))
    })
    .await
    .map_err(|e| format!("生成 1:1 焦点特写失败: {}", e))?
}

pub fn run_mcp_stdio() {
    mcp::run_mcp_stdio();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let bridge_state = mcp::new_bridge_state();
    let bridge_for_setup = Arc::clone(&bridge_state);
    let bridge_for_exit = Arc::clone(&bridge_state);

    tauri::Builder::default()
        .manage(bridge_state)
        .setup(move |app| {
            mcp::start_ui_bridge(app.handle().clone(), bridge_for_setup);
            Ok(())
        })
        .on_window_event(move |_window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                let port = bridge_for_exit.port.lock().ok().map(|p| *p).filter(|&p| p > 0);
                mcp::cleanup_bridge_file(port);
            }
        })
        .invoke_handler(tauri::generate_handler![
            pick_folder,
            pick_scope_file,
            resolve_drop_path,
            scan_directory,
            scan_folders,
            save_item_changes,
            search_fts,
            load_library,
            save_library,
            ensure_tutorial_samples,
            reveal_in_explorer,
            open_with_default_app,
            copy_files_to_clipboard,
            get_raw_preview,
            get_thumbnail,
            get_media_details,
            get_focus_peaking_map,
            get_exposure_clipping_map,
            analyze_sharpness_batch,
            get_focus_crop_preview,
            move_items_to_trash,
            prefetch_raw_previews,
            get_cache_stats,
            clear_cache,
            extract_kept_files,
            cancel_extract,
            list_card_drives,
            scan_ingest_source,
            start_card_ingest,
            cancel_card_ingest,
            eject_card_drive,
            ai::test_ai_connection,
            ai::ai_review_batch,
            ai::cancel_ai_review,
            ai::ai_pick_best_in_burst,
            video_ai::import_tag_scope_file,
            video_ai::probe_ai_video_env,
            mcp::mcp_bridge_reply
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn test_real_dataset_pipeline() {
        let Some(env_path) = std::env::var_os("IMAGE_SELECT_TEST_DATASET") else {
            println!("IMAGE_SELECT_TEST_DATASET not set, skipping optional dataset benchmark");
            return;
        };
        let dataset = PathBuf::from(env_path);
        if !dataset.exists() {
            println!("Dataset missing, skipping");
            return;
        }

        let jpg_sample = dataset.join("DSC00453.JPG");
        let arw_sample = dataset.join("DSC00453.ARW");
        let mp4_sample = dataset.join("C0564.MP4");
        let xmp_sample = dataset.join("DSC00455.xmp");

        // 1. Test XMP read
        let xmp_res = xmp::read_xmp(&xmp_sample).expect("read DSC00455.xmp");
        println!("XMP DSC00455 => status={:?}, tags={:?}", xmp_res.status, xmp_res.tags);
        assert_eq!(xmp_res.status.as_deref(), Some("keep"));
        assert!(xmp_res.tags.contains(&"背影".to_string()));

        // 2. Test EXIF read on 25MB JPG & 44MB ARW
        let t0 = Instant::now();
        let exif_jpg = media::read_exif_info(jpg_sample.to_str().unwrap());
        println!("EXIF JPG ({:?}): {:?}", t0.elapsed(), exif_jpg);
        assert!(exif_jpg.camera.is_some());

        let t1 = Instant::now();
        let exif_arw = media::read_exif_info(arw_sample.to_str().unwrap());
        println!("EXIF ARW ({:?}): {:?}", t1.elapsed(), exif_arw);
        assert_eq!(exif_arw.dimensions.as_deref(), Some("7008 × 4672"));

        // 3. Test RAW embedded JPEG extraction speed (full & medium)
        let t2 = Instant::now();
        let raw_bytes = fs::read(&arw_sample).unwrap();
        let embedded = extract_largest_embedded_jpeg(&raw_bytes).expect("ARW embedded JPEG");
        let med_embedded = extract_medium_embedded_jpeg(&raw_bytes).expect("ARW medium JPEG");
        println!(
            "ARW full={} bytes, medium={} bytes in {:?}",
            embedded.len(),
            med_embedded.len(),
            t2.elapsed()
        );
        assert!(embedded.len() >= 30_000);
        assert_eq!(med_embedded.len(), 540138);

        // 4. Compare JPG thumbnail: Shell vs image crate decode
        let tmp_dir = std::env::temp_dir().join("image_select_test_tmp");
        let _ = fs::create_dir_all(&tmp_dir);

        let shell_jpg_out = tmp_dir.join("shell_jpg.jpg");
        let t3 = Instant::now();
        let shell_jpg_res = media::extract_shell_thumbnail(&jpg_sample, &shell_jpg_out);
        println!("Shell JPG thumb ({:?}): {:?}", t3.elapsed(), shell_jpg_res);

        let image_jpg_out = tmp_dir.join("image_jpg.jpg");
        let t4 = Instant::now();
        let jpg_bytes = fs::read(&jpg_sample).unwrap();
        let img = image::load_from_memory(&jpg_bytes).unwrap();
        let thumb = img.resize(420, 420, FilterType::Triangle);
        thumb.save(&image_jpg_out).unwrap();
        println!("image-rs 61MP JPG thumb ({:?})", t4.elapsed());

        // 5. Test Video Shell thumbnail on MP4
        let shell_mp4_out = tmp_dir.join("shell_mp4.jpg");
        let t5 = Instant::now();
        let shell_mp4_res = media::extract_shell_thumbnail(&mp4_sample, &shell_mp4_out);
        println!(
            "Shell MP4 thumb ({:?}): {:?}, exists={}",
            t5.elapsed(),
            shell_mp4_res,
            shell_mp4_out.exists()
        );

        // 6. Test Histogram on generated thumbnail
        let t6 = Instant::now();
        let hist = media::compute_histogram_from_path(image_jpg_out.to_str().unwrap())
            .expect("histogram");
        println!(
            "Histogram ({:?}): bins={}, luma_peak={:?}",
            t6.elapsed(),
            hist.luma.len(),
            hist.luma.iter().max()
        );
        assert_eq!(hist.luma.len(), 64);

        // 7. Test SQLite DB + FTS5 in temp dir
        let db_dir = tmp_dir.join("db_test");
        let _ = fs::create_dir_all(&db_dir);
        let legacy_copy = db_dir.join(".image_select_state.json");
        fs::copy(dataset.join(".image_select_state.json"), &legacy_copy).unwrap();
        let loaded = db::load_saved_map(&db_dir).unwrap();
        println!("Legacy JSON migrated entries: {}", loaded.len());
        assert_eq!(loaded.len(), 18);

        let sample_change = db::ItemChange {
            id: "test|dsc00455".to_string(),
            dir_path: db_dir.to_string_lossy().to_string(),
            base_name: "DSC00455".to_string(),
            media_type: "image".to_string(),
            jpg_path: Some(jpg_sample.to_string_lossy().to_string()),
            raw_path: Some(arw_sample.to_string_lossy().to_string()),
            video_path: None,
            status: "keep".to_string(),
            rating: 4,
            color_label: "green".to_string(),
            tags: vec!["背影".to_string()],
            description: "测试背影照片".to_string(),
            camera: None,
            lens: None,
            focal_length: None,
            date_taken: None,
            modified_ms: 123456,
        };
        db::save_changes(&db_dir, &[sample_change]).unwrap();
        let fts_hits = db::search_fts(&db_dir, "背影").unwrap();
        println!("FTS5 hits for '背影': {:?}", fts_hits);
        assert_eq!(fts_hits, vec!["test|dsc00455".to_string()]);

        // 8. Probe embedded thumbnails & orientations in real dataset
        let jpg_head = fs::read(&jpg_sample).unwrap();
        let jpg_embeds = find_all_embedded_jpegs(&jpg_head[..jpg_head.len().min(512 * 1024)]);
        println!(
            "JPG header embedded JPEGs: {:?}",
            jpg_embeds.iter().map(|s| s.len()).collect::<Vec<_>>()
        );
        let arw_embeds = find_all_embedded_jpegs(&raw_bytes);
        println!(
            "ARW embedded JPEGs: {:?}",
            arw_embeds.iter().map(|s| s.len()).collect::<Vec<_>>()
        );
        let mp4_bytes = fs::read(&mp4_sample).unwrap();
        let mp4_embeds = find_all_embedded_jpegs(&mp4_bytes[..mp4_bytes.len().min(2 * 1024 * 1024)]);
        let tail_start = mp4_bytes.len().saturating_sub(2 * 1024 * 1024);
        let mp4_tail_embeds = find_all_embedded_jpegs(&mp4_bytes[tail_start..]);
        println!(
            "MP4 head embeds: {:?}, tail embeds: {:?}",
            mp4_embeds.iter().map(|s| s.len()).collect::<Vec<_>>(),
            mp4_tail_embeds.iter().map(|s| s.len()).collect::<Vec<_>>()
        );
        let mut rotated_sample = None;
        let mut rotated_count = 0;
        for entry in fs::read_dir(dataset).unwrap().flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("jpg")).unwrap_or(false) {
                if let Ok(f) = std::fs::File::open(&p) {
                    let mut r = std::io::BufReader::new(f);
                    if let Ok(ex) = exif::Reader::new().read_from_container(&mut r) {
                        if let Some(field) = ex.get_field(exif::Tag::Orientation, exif::In::PRIMARY) {
                            if let Some(v) = field.value.get_uint(0) {
                                if v != 1 {
                                    rotated_count += 1;
                                    if rotated_sample.is_none() {
                                        rotated_sample = Some((p.clone(), v));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        println!("Rotated (non-1 Orientation) JPG count: {}", rotated_count);
        if let Some((rp, orient)) = rotated_sample {
            let rot_out = tmp_dir.join("rot_shell.jpg");
            let _ = media::extract_shell_thumbnail(&rp, &rot_out);
            let dims = image::image_dimensions(&rot_out).ok();
            println!("Rotated sample {:?} orient={} => Shell thumb dims={:?}", rp.file_name(), orient, dims);
            if let Some((w, h)) = dims {
                assert!(h > w, "Expected portrait thumbnail height > width");
            }
            let r_bytes = fs::read(&rp).unwrap();
            let decoded = image::load_from_memory(&r_bytes).unwrap();
            let fixed = media::apply_exif_orientation(decoded, &r_bytes);
            assert!(fixed.height() > fixed.width(), "Expected EXIF orientation fix height > width");
        }

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_multi_folder_scan_and_scoped_db() {
        let base = std::env::temp_dir().join("image_select_multi_folder_test");
        let _ = fs::remove_dir_all(&base);
        let dir_a = base.join("Day1");
        let dir_b = base.join("Day2");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();

        fs::write(dir_a.join("DSC0001.JPG"), b"jpg_a").unwrap();
        fs::write(dir_a.join("DSC0001.ARW"), b"raw_a").unwrap();
        fs::write(dir_b.join("DSC0002.JPG"), b"jpg_b").unwrap();

        let paths = vec![
            dir_a.to_string_lossy().to_string(),
            dir_b.to_string_lossy().to_string(),
            dir_a.to_string_lossy().to_string(), // duplicate should be deduplicated
        ];
        let items = scan_folders_sync(&paths, false).unwrap();
        assert_eq!(items.len(), 2);
        let item_a = items.iter().find(|i| i.base_name == "DSC0001").unwrap();
        let item_b = items.iter().find(|i| i.base_name == "DSC0002").unwrap();
        assert_eq!(item_a.root_dir, dir_a.to_string_lossy().to_string());
        assert_eq!(item_b.root_dir, dir_b.to_string_lossy().to_string());

        // Verify per-folder DB saves independently even when opened together
        let change_a = db::ItemChange {
            id: item_a.id.clone(),
            dir_path: item_a.dir_path.clone(),
            base_name: item_a.base_name.clone(),
            media_type: item_a.media_type.clone(),
            jpg_path: item_a.jpg_path.clone(),
            raw_path: item_a.raw_path.clone(),
            video_path: item_a.video_path.clone(),
            status: "keep".to_string(),
            rating: 5,
            color_label: "blue".to_string(),
            tags: vec!["精选".to_string()],
            description: "sunset".to_string(),
            camera: item_a.camera.clone(),
            lens: item_a.lens.clone(),
            focal_length: item_a.focal_length.clone(),
            date_taken: item_a.date_taken.clone(),
            modified_ms: item_a.modified_ms,
        };
        db::save_changes(&dir_a, &[change_a]).unwrap();

        let re_scanned = scan_folders_sync(&paths, false).unwrap();
        let re_a = re_scanned.iter().find(|i| i.base_name == "DSC0001").unwrap();
        let re_b = re_scanned.iter().find(|i| i.base_name == "DSC0002").unwrap();
        assert_eq!(re_a.status, "keep");
        assert_eq!(re_a.tags, vec!["精选".to_string()]);
        assert_eq!(re_b.status, "pending");

        let fts_hits = db::search_fts(&dir_a, "sunset").unwrap();
        assert_eq!(fts_hits, vec![item_a.id.clone()]);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_chinese_path_full_pipeline() {
        let base = std::env::temp_dir().join("image_select_中文目录 测试_2026");
        let _ = fs::remove_dir_all(&base);
        let sub = base.join("人像外拍 第一天");
        let out_dir = base.join("导出精选 目录");
        let seed_dir = base.join("seed");
        fs::create_dir_all(&sub).unwrap();
        tutorial::ensure_samples_in_dir(&seed_dir).unwrap();

        let jpg_dest = sub.join("测试人像_001.JPG");
        let arw_dest = sub.join("测试人像_001.ARW");
        fs::copy(seed_dir.join("01_金色山峦_成对示例.JPG"), &jpg_dest).unwrap();
        fs::copy(seed_dir.join("01_金色山峦_成对示例.ARW"), &arw_dest).unwrap();
        let _ = fs::remove_dir_all(&seed_dir);

        // 1. Scan directory with Chinese & space characters (recursive = true)
        let items = scan_folders_sync(&[base.to_string_lossy().to_string()], true).unwrap();
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.base_name, "测试人像_001");
        assert!(item.jpg_path.as_deref().unwrap().contains("人像外拍 第一天"));
        assert!(item.raw_path.is_some());

        // 2. DB save, load, and FTS5 Chinese search
        let change = db::ItemChange {
            id: item.id.clone(),
            dir_path: item.dir_path.clone(),
            base_name: item.base_name.clone(),
            media_type: item.media_type.clone(),
            jpg_path: item.jpg_path.clone(),
            raw_path: item.raw_path.clone(),
            video_path: item.video_path.clone(),
            status: "keep".to_string(),
            rating: 5,
            color_label: "red".to_string(),
            tags: vec!["逆光".to_string(), "糖水".to_string()],
            description: "广州塔日落合影".to_string(),
            camera: item.camera.clone(),
            lens: item.lens.clone(),
            focal_length: item.focal_length.clone(),
            date_taken: item.date_taken.clone(),
            modified_ms: item.modified_ms,
        };
        db::save_changes(&base, &[change]).unwrap();
        let saved = db::load_saved_map(&base).unwrap();
        assert_eq!(saved.get(&item.id).unwrap().status, "keep");
        let fts_hits = db::search_fts(&base, "日落").unwrap();
        assert_eq!(fts_hits, vec![item.id.clone()]);

        // 3. XMP sidecar write + read on Chinese path
        let xmp_p = xmp::xmp_path_for(
            item.jpg_path.as_deref(),
            item.raw_path.as_deref(),
            None,
        )
        .unwrap();
        xmp::write_xmp(
            &xmp_p,
            "keep",
            5,
            "red",
            &["逆光".to_string()],
            "广州塔日落合影",
        )
        .unwrap();
        let xmp_read = xmp::read_xmp(&xmp_p).unwrap();
        assert_eq!(xmp_read.status.as_deref(), Some("keep"));
        assert!(xmp_read.tags.contains(&"逆光".to_string()));

        // 4. EXIF & Shell thumbnail extraction on Chinese JPG/ARW path
        let exif = media::read_exif_info(jpg_dest.to_str().unwrap());
        assert!(exif.camera.is_some());

        let thumb_out = base.join("中文缩略图.jpg");
        media::extract_shell_thumbnail(&jpg_dest, &thumb_out).unwrap();
        assert!(thumb_out.exists());

        let raw_preview = ensure_raw_preview_sync(arw_dest.to_str().unwrap()).unwrap();
        assert!(Path::new(&raw_preview).exists());

        // 5. Extract destination & transfer into Chinese output folder
        let ext_item = ExtractItem {
            root_dir: base.to_string_lossy().to_string(),
            dir_path: item.dir_path.clone(),
            jpg_path: item.jpg_path.clone(),
            raw_path: item.raw_path.clone(),
            video_path: None,
            tags: vec!["逆光".to_string()],
        };
        let dest = resolve_extract_dest(&out_dir, &ext_item.root_dir, &ext_item, "preserve_rel", "JPG", false);
        assert!(dest.ends_with("人像外拍 第一天"));
        transfer_file(&jpg_dest, &dest, false).unwrap();
        assert!(dest.join("测试人像_001.JPG").exists());

        // 6. UTF-16LE Base64 PowerShell command encoding check
        let encoded = encode_ps_utf16le_base64("Write-Output '中文测试'");
        assert!(!encoded.is_empty());

        // 7. Verify Win32 COM IFileOpenDialog instantiates and accepts Chinese UTF-16 title
        #[cfg(target_os = "windows")]
        unsafe {
            use windows::core::PCWSTR;
            use windows::Win32::System::Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL,
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
            };
            use windows::Win32::UI::Shell::{
                FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
                FOS_PICKFOLDERS,
            };
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).unwrap();
            let opts = dialog.GetOptions().unwrap();
            dialog
                .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
                .unwrap();
            let title_wide: Vec<u16> = "选择中文测试目录"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            dialog.SetTitle(PCWSTR(title_wide.as_ptr())).unwrap();
            if hr.is_ok() {
                CoUninitialize();
            }
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_tutorial_samples_generation() {
        let dir = std::env::temp_dir().join("image_select_tutorial_gen_test");
        let _ = fs::remove_dir_all(&dir);

        tutorial::ensure_samples_in_dir(&dir).unwrap();
        let items = scan_folders_sync(&[dir.to_string_lossy().to_string()], false).unwrap();
        assert_eq!(items.len(), 6);

        let paired = items.iter().find(|i| i.base_name == "01_金色山峦_成对示例").unwrap();
        assert!(paired.jpg_path.is_some());
        assert!(paired.raw_path.is_some());

        let dng_only = items.iter().find(|i| i.base_name == "05_夜景光斑_纯RAW").unwrap();
        assert!(dng_only.jpg_path.is_none());
        assert!(dng_only.raw_path.is_some());

        let raw_preview = ensure_raw_preview_sync(dng_only.raw_path.as_deref().unwrap()).unwrap();
        assert!(Path::new(&raw_preview).exists());

        let exif = media::read_exif_info(paired.jpg_path.as_deref().unwrap());
        assert_eq!(exif.camera.as_deref(), Some("ImageSelect Lab Demo Camera M1"));
        assert_eq!(exif.focal_length.as_deref(), Some("35 mm"));
        assert_eq!(exif.iso.as_deref(), Some("ISO 100"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_db_prunes_deleted_files_and_exif_orientation_dims() {
        let base = std::env::temp_dir().join("image_select_prune_exif_test");
        let _ = fs::remove_dir_all(&base);
        let sub = base.join("sub");
        fs::create_dir_all(&sub).unwrap();

        // Build a 40x20 JPEG with EXIF Orientation = 6 (90 deg CW -> visual 20 x 40)
        let img = image::DynamicImage::new_rgb8(40, 20);
        let mut raw_jpg = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut raw_jpg), image::ImageFormat::Jpeg)
            .unwrap();
        let app1_exif: [u8; 36] = [
            0xFF, 0xE1, 0x00, 0x22, // APP1 length 34
            b'E', b'x', b'i', b'f', 0x00, 0x00, // Exif\0\0
            b'I', b'I', 0x2A, 0x00, 0x08, 0x00, 0x00, 0x00, // TIFF LE IFD0 @ 8
            0x01, 0x00, // 1 entry
            0x12, 0x01, 0x03, 0x00, 0x01, 0x00, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, // Orientation = 6
            0x00, 0x00, 0x00, 0x00, // next IFD = 0
        ];
        let mut rotated_jpg = Vec::with_capacity(raw_jpg.len() + app1_exif.len());
        rotated_jpg.extend_from_slice(&raw_jpg[..2]);
        rotated_jpg.extend_from_slice(&app1_exif);
        rotated_jpg.extend_from_slice(&raw_jpg[2..]);

        let rot_path = base.join("ROT.JPG");
        let keep_path = base.join("KEEP.JPG");
        let sub_path = sub.join("NESTED.JPG");
        fs::write(&rot_path, &rotated_jpg).unwrap();
        fs::write(&keep_path, &raw_jpg).unwrap();
        fs::write(&sub_path, &raw_jpg).unwrap();

        let exif = media::read_exif_info(rot_path.to_str().unwrap());
        assert_eq!(exif.dimensions.as_deref(), Some("20 × 40"));

        // Initial recursive scan populates root + sub items in DB
        let rec_items = scan_folders_sync(&[base.to_string_lossy().to_string()], true).unwrap();
        assert_eq!(rec_items.len(), 3);
        let rot_item = rec_items.iter().find(|i| i.base_name == "ROT").unwrap();
        let sub_item = rec_items.iter().find(|i| i.base_name == "NESTED").unwrap();
        db::save_changes(
            &base,
            &[
                db::ItemChange {
                    id: rot_item.id.clone(),
                    dir_path: rot_item.dir_path.clone(),
                    base_name: rot_item.base_name.clone(),
                    media_type: rot_item.media_type.clone(),
                    jpg_path: rot_item.jpg_path.clone(),
                    raw_path: rot_item.raw_path.clone(),
                    video_path: rot_item.video_path.clone(),
                    status: "keep".to_string(),
                    rating: 3,
                    color_label: "yellow".to_string(),
                    tags: vec!["测试标签".to_string()],
                    description: "deleted-soon".to_string(),
                    camera: None,
                    lens: None,
                    focal_length: None,
                    date_taken: None,
                    modified_ms: rot_item.modified_ms,
                },
                db::ItemChange {
                    id: sub_item.id.clone(),
                    dir_path: sub_item.dir_path.clone(),
                    base_name: sub_item.base_name.clone(),
                    media_type: sub_item.media_type.clone(),
                    jpg_path: sub_item.jpg_path.clone(),
                    raw_path: sub_item.raw_path.clone(),
                    video_path: sub_item.video_path.clone(),
                    status: "keep".to_string(),
                    rating: 0,
                    color_label: String::new(),
                    tags: vec![],
                    description: "nested-stay".to_string(),
                    camera: None,
                    lens: None,
                    focal_length: None,
                    date_taken: None,
                    modified_ms: sub_item.modified_ms,
                },
            ],
        )
        .unwrap();

        // Delete ROT.JPG from root, then rescan NON-recursively:
        // ROT must be pruned from DB & FTS, while NESTED (in subfolder) must NOT be wrongly pruned!
        fs::remove_file(&rot_path).unwrap();
        let top_items = scan_folders_sync(&[base.to_string_lossy().to_string()], false).unwrap();
        assert_eq!(top_items.len(), 1);
        assert_eq!(top_items[0].base_name, "KEEP");

        let saved = db::load_saved_map(&base).unwrap();
        assert!(!saved.contains_key(&rot_item.id));
        assert!(saved.contains_key(&sub_item.id));
        assert!(db::search_fts(&base, "deleted").unwrap().is_empty());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_card_ingest_incremental_verify_and_backup() {
        let base = std::env::temp_dir().join("image_select_ingest_test");
        let _ = fs::remove_dir_all(&base);
        let card = base.join("SD_CARD").join("DCIM").join("100MSDCF");
        let dest = base.join("PC_DEST");
        let backup = base.join("NAS_BACKUP");
        fs::create_dir_all(&card).unwrap();

        fs::write(card.join("DSC0010.JPG"), b"jpg_data_0010").unwrap();
        fs::write(card.join("DSC0010.ARW"), b"raw_data_0010_xyz").unwrap();
        fs::write(card.join("DSC0010.xmp"), b"<xmp>test</xmp>").unwrap();
        fs::write(card.join("CLIP01.MP4"), b"video_bytes_1234").unwrap();

        let _drives = ingest::list_removable_drives_sync();
        let card_root = base.join("SD_CARD");
        let summary = ingest::scan_ingest_source_sync(card_root.to_str().unwrap()).unwrap();
        assert_eq!(summary.images, 1);
        assert_eq!(summary.raws, 1);
        assert_eq!(summary.videos, 1);
        assert_eq!(summary.total_files, 3);

        let req = ingest::IngestRequest {
            source_dir: card_root.to_string_lossy().to_string(),
            target_dir: dest.to_string_lossy().to_string(),
            project_name: "外拍人像".to_string(),
            layout: "date_project".to_string(),
            incremental_skip: true,
            verify_after_copy: true,
            backup_dir: backup.to_string_lossy().to_string(),
            enable_backup: true,
            today_ymd: "2026-12-05".to_string(),
            tz_offset_minutes: 480,
            rename_template: "keep_original".to_string(),
            creator: String::new(),
            rights: String::new(),
            headline: String::new(),
        };
        let res1 = ingest::run_ingest_sync(None, req.clone()).unwrap();
        assert_eq!(res1.copied_files, 3);
        assert_eq!(res1.verified_files, 3);
        assert_eq!(res1.backup_copied_files, 3);
        assert!(res1.errors.is_empty());

        let expected_dir = dest.join("2026-12-05_外拍人像");
        assert!(expected_dir.join("DSC0010.JPG").exists());
        assert!(expected_dir.join("DSC0010.ARW").exists());
        assert!(expected_dir.join("DSC0010.xmp").exists());
        assert!(!expected_dir.join("DSC0010_1.xmp").exists());
        assert!(backup.join("2026-12-05_外拍人像").join("CLIP01.MP4").exists());

        // Second ingest with incremental_skip=true + 1 new shot on card
        fs::write(card.join("DSC0011.JPG"), b"new_shot_0011").unwrap();
        let res2 = ingest::run_ingest_sync(None, req).unwrap();
        assert_eq!(res2.copied_files, 1);
        assert_eq!(res2.skipped_files, 3);
        assert_eq!(res2.backup_copied_files, 1);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_cycle1_rating_color_xmp_db_migration_clipping_and_delete() {
        let base = std::env::temp_dir().join("image_select_cycle1_test");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        // 1. Simulate a pre-Cycle-1 SQLite DB without rating/color/camera/lens columns and verify migration
        let db_path = base.join(".image_select.db");
        {
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE media_items (
                    id TEXT PRIMARY KEY,
                    dir_path TEXT NOT NULL,
                    base_name TEXT NOT NULL,
                    media_type TEXT NOT NULL,
                    jpg_path TEXT,
                    raw_path TEXT,
                    video_path TEXT,
                    status TEXT NOT NULL DEFAULT 'pending',
                    description TEXT NOT NULL DEFAULT '',
                    modified_ms INTEGER NOT NULL DEFAULT 0,
                    updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
                );
                INSERT INTO media_items (id, dir_path, base_name, media_type, status, description, modified_ms)
                VALUES ('old|1', 'C:\\\\old', 'OLD_01', 'image', 'keep', 'legacy-note', 999);",
            )
            .unwrap();
        }
        let migrated = db::load_saved_map(&base).unwrap();
        let old = migrated.get("old|1").unwrap();
        assert_eq!(old.status, "keep");
        assert_eq!(old.rating, 0);
        assert_eq!(old.color_label, "");
        assert_eq!(old.description, "legacy-note");

        // 2. Save new rating + color_label + EXIF index + delete_items
        let ch = db::ItemChange {
            id: "new|1".to_string(),
            dir_path: base.to_string_lossy().to_string(),
            base_name: "DSC_9001".to_string(),
            media_type: "image".to_string(),
            jpg_path: None,
            raw_path: None,
            video_path: None,
            status: "keep".to_string(),
            rating: 4,
            color_label: "purple".to_string(),
            tags: vec!["星空".to_string()],
            description: "galactic core".to_string(),
            camera: Some("SONY ILCE-7M4".to_string()),
            lens: Some("FE 35mm F1.4 GM".to_string()),
            focal_length: Some("35 mm".to_string()),
            date_taken: Some("2026-12-06 02:15:00".to_string()),
            modified_ms: 4242,
        };
        db::save_changes(&base, &[ch]).unwrap();
        let reloaded = db::load_saved_map(&base).unwrap();
        let n = reloaded.get("new|1").unwrap();
        assert_eq!(n.rating, 4);
        assert_eq!(n.color_label, "purple");
        assert_eq!(n.camera.as_deref(), Some("SONY ILCE-7M4"));
        assert_eq!(n.lens.as_deref(), Some("FE 35mm F1.4 GM"));

        db::delete_items(&base, &["old|1".to_string()]).unwrap();
        let after_del = db::load_saved_map(&base).unwrap();
        assert!(!after_del.contains_key("old|1"));
        assert!(after_del.contains_key("new|1"));

        // 3. XMP rating & color round-trip + IPTC creator/rights/headline
        let xmp_file = base.join("DSC_9001.xmp");
        xmp::write_xmp_with_meta(
            &xmp_file,
            "keep",
            4,
            "purple",
            &["星空".to_string()],
            "galactic core",
            Some("Test Photographer"),
            Some("© 2026 Studio"),
            Some("Night Shoot"),
        )
        .unwrap();
        let parsed = xmp::read_xmp(&xmp_file).unwrap();
        assert_eq!(parsed.rating, Some(4));
        assert_eq!(parsed.color_label.as_deref(), Some("purple"));
        let raw_xml = fs::read_to_string(&xmp_file).unwrap();
        assert!(raw_xml.contains("Test Photographer"));
        assert!(raw_xml.contains("Night Shoot"));

        // 4. Exposure clipping binary payload (highlight >=251 -> 1, shadow <=4 -> 2, mid -> 0)
        let mut clip_img = image::RgbImage::new(3, 1);
        clip_img.put_pixel(0, 0, image::Rgb([255, 254, 255]));
        clip_img.put_pixel(1, 0, image::Rgb([128, 128, 128]));
        clip_img.put_pixel(2, 0, image::Rgb([2, 3, 1]));
        let clip_buf = focus::compute_clipping_payload_from_image(image::DynamicImage::ImageRgb8(clip_img));
        assert_eq!(&clip_buf[8..], &[1u8, 0u8, 2u8]);

        // 5. collect_item_trash_paths gathers paired JPG + RAW + XMP cleanly
        let p_jpg = base.join("PAIR_01.JPG");
        let p_raw = base.join("PAIR_01.ARW");
        let p_xmp = base.join("PAIR_01.xmp");
        fs::write(&p_jpg, b"j").unwrap();
        fs::write(&p_raw, b"r").unwrap();
        fs::write(&p_xmp, b"x").unwrap();
        let trash_paths = collect_item_trash_paths(&TrashTarget {
            id: "t|1".to_string(),
            root_dir: base.to_string_lossy().to_string(),
            dir_path: base.to_string_lossy().to_string(),
            jpg_path: Some(p_jpg.to_string_lossy().to_string()),
            raw_path: Some(p_raw.to_string_lossy().to_string()),
            video_path: None,
        });
        assert_eq!(trash_paths.len(), 3);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_cycle2_ingest_rename_paired_and_sharpness_crop() {
        let base = std::env::temp_dir().join("image_select_cycle2_test");
        let _ = fs::remove_dir_all(&base);
        let card = base.join("CARD").join("DCIM").join("100SONY");
        let dest = base.join("DEST");
        fs::create_dir_all(&card).unwrap();

        fs::write(card.join("DSC0001.JPG"), b"jpg_shot_1").unwrap();
        fs::write(card.join("DSC0001.ARW"), b"raw_shot_1").unwrap();
        fs::write(card.join("DSC0001.xmp"), b"<xmp>orig</xmp>").unwrap();
        fs::write(card.join("DSC0002.JPG"), b"jpg_shot_2").unwrap();

        let req = ingest::IngestRequest {
            source_dir: base.join("CARD").to_string_lossy().to_string(),
            target_dir: dest.to_string_lossy().to_string(),
            project_name: "婚礼跟拍".to_string(),
            layout: "date_project".to_string(),
            incremental_skip: true,
            verify_after_copy: false,
            backup_dir: String::new(),
            enable_backup: false,
            today_ymd: "2026-12-06".to_string(),
            tz_offset_minutes: 480,
            rename_template: "date_project_seq".to_string(),
            creator: "Photographer A".to_string(),
            rights: "© 2026 Studio".to_string(),
            headline: "Wedding Day".to_string(),
        };
        let res = ingest::run_ingest_sync(None, req).unwrap();
        assert_eq!(res.copied_files, 3);
        assert!(res.errors.is_empty());

        let out_dir = PathBuf::from(&res.primary_dest_dir);
        let renamed_stems: Vec<String> = fs::read_dir(&out_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().to_str().map(|s| s.to_string()))
            .collect();
        // Verify paired JPG + ARW + XMP received the EXACT same *_0001 stem!
        assert!(renamed_stems.iter().any(|n| n.ends_with("_婚礼跟拍_0001.JPG")));
        assert!(renamed_stems.iter().any(|n| n.ends_with("_婚礼跟拍_0001.ARW")));
        assert!(renamed_stems.iter().any(|n| n.ends_with("_婚礼跟拍_0001.xmp")));
        assert!(renamed_stems.iter().any(|n| n.ends_with("_婚礼跟拍_0002.JPG")));

        let xmp_name = renamed_stems
            .iter()
            .find(|n| n.ends_with("_0001.xmp"))
            .unwrap();
        let xmp_xml = fs::read_to_string(out_dir.join(xmp_name)).unwrap();
        assert!(xmp_xml.contains("Photographer A"));
        assert!(xmp_xml.contains("Wedding Day"));

        // Verify sharpness ranking: crisp checkerboard beats soft blurred image, hotspot sits on sharp quadrant
        let mut sharp = image::RgbImage::new(200, 200);
        for y in 0..200 {
            for x in 0..200 {
                let v = if x >= 120 && y < 80 && ((x + y) % 2 == 0) {
                    245
                } else {
                    100
                };
                sharp.put_pixel(x, y, image::Rgb([v, v, v]));
            }
        }
        let sharp_dyn = image::DynamicImage::ImageRgb8(sharp);
        let soft_dyn = sharp_dyn.blur(3.5);
        let (sharp_score, hx, hy) = focus::compute_sharpness_and_hotspot(&sharp_dyn, None);
        let (soft_score, _, _) = focus::compute_sharpness_and_hotspot(&soft_dyn, None);
        assert!(sharp_score > soft_score * 2.0, "sharp={} soft={}", sharp_score, soft_score);
        assert!(hx > 0.5 && hy < 0.5, "hx={} hy={}", hx, hy);

        let crop_bytes = focus::extract_focus_crop_jpeg(&sharp_dyn, hx, hy, 96).unwrap();
        assert!(crop_bytes.starts_with(&[0xFF, 0xD8, 0xFF]));

        let _ = fs::remove_dir_all(&base);
    }

    fn find_all_embedded_jpegs(data: &[u8]) -> Vec<&[u8]> {
        let mut list = Vec::new();
        let mut i = 0;
        while i + 3 < data.len() {
            if let Some(pos) = data[i..].windows(3).position(|w| w == [0xFF, 0xD8, 0xFF]) {
                let start = i + pos;
                if start + 3 < data.len() && matches!(data[start + 3], 0xE0 | 0xE1 | 0xDB | 0xC0 | 0xFE) {
                    if let Some(end_rel) = data[start + 4..].windows(2).position(|w| w == [0xFF, 0xD9]) {
                        let end = start + 4 + end_rel + 2;
                        list.push(&data[start..end]);
                        i = end;
                        continue;
                    } else {
                        break;
                    }
                }
                i = start + 3;
            } else {
                break;
            }
        }
        list
    }
}
