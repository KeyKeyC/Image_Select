use crate::{
    is_ext_in, media, sanitize_folder_name, unique_dest_path, xmp, IMAGE_EXTS, RAW_EXTS, VIDEO_EXTS,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;
use tauri::{AppHandle, Emitter};
use walkdir::WalkDir;

pub static INGEST_CANCELLED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Serialize)]
pub struct CardDriveInfo {
    pub path: String,
    pub label: String,
    pub drive_type: String, // "removable" | "external_dcim"
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub has_dcim: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct IngestScanSummary {
    pub total_files: usize,
    pub images: usize,
    pub raws: usize,
    pub videos: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct IngestProgress {
    pub current: usize,
    pub total: usize,
    pub copied_bytes: u64,
    pub total_bytes: u64,
    pub file_name: String,
    pub phase: String, // "copying" | "verifying" | "backup"
}

#[derive(Debug, Clone, Deserialize)]
pub struct IngestRequest {
    pub source_dir: String,
    pub target_dir: String,
    #[serde(default)]
    pub project_name: String,
    #[serde(default)]
    pub layout: String, // "date_project" | "year_date" | "by_exif_date" | "by_type" | "preserve_rel"
    #[serde(default)]
    pub incremental_skip: bool,
    #[serde(default)]
    pub verify_after_copy: bool,
    #[serde(default)]
    pub backup_dir: String,
    #[serde(default)]
    pub enable_backup: bool,
    #[serde(default)]
    pub today_ymd: String,
    #[serde(default)]
    pub tz_offset_minutes: i32,
    #[serde(default)]
    pub rename_template: String, // "keep_original" | "date_project_seq" | "date_orig"
    #[serde(default)]
    pub creator: String,
    #[serde(default)]
    pub rights: String,
    #[serde(default)]
    pub headline: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct IngestResult {
    pub copied_files: usize,
    pub skipped_files: usize,
    pub verified_files: usize,
    pub backup_copied_files: usize,
    pub copied_bytes: u64,
    pub primary_dest_dir: String,
    pub dest_dirs: Vec<String>,
    pub cancelled: bool,
    pub errors: Vec<String>,
}

enum CopyOutcome {
    Copied(u64),
    Skipped,
}

enum MediaSlot {
    Image,
    Raw,
    Video,
}

fn classify_ingest_file(path: &Path) -> Option<MediaSlot> {
    let ext = path.extension().and_then(|e| e.to_str())?;
    if is_ext_in(ext, IMAGE_EXTS) {
        Some(MediaSlot::Image)
    } else if is_ext_in(ext, RAW_EXTS) {
        Some(MediaSlot::Raw)
    } else if is_ext_in(ext, VIDEO_EXTS) {
        Some(MediaSlot::Video)
    } else {
        None
    }
}

fn is_ignored_card_entry(path: &Path) -> bool {
    for comp in path.components() {
        if let Some(name) = comp.as_os_str().to_str() {
            if name.starts_with('.')
                || name.eq_ignore_ascii_case("System Volume Information")
                || name.eq_ignore_ascii_case("$RECYCLE.BIN")
                || name.eq_ignore_ascii_case("__MACOSX")
            {
                return true;
            }
        }
    }
    false
}

fn has_camera_tree(root: &Path) -> bool {
    root.join("DCIM").is_dir()
        || root.join("PRIVATE").join("M4ROOT").is_dir()
        || root.join("AVCHD").is_dir()
}

#[cfg(target_os = "windows")]
pub fn list_removable_drives_sync() -> Vec<CardDriveInfo> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDriveStringsW, GetVolumeInformationW,
    };

    const DRIVE_REMOVABLE_CONST: u32 = 2;
    const DRIVE_FIXED_CONST: u32 = 3;

    let mut drives = Vec::new();
    let len = unsafe { GetLogicalDriveStringsW(None) };
    if len == 0 {
        return drives;
    }
    let mut buf = vec![0u16; (len as usize) + 2];
    let written = unsafe { GetLogicalDriveStringsW(Some(&mut buf)) };
    if written == 0 {
        return drives;
    }

    let slice = &buf[..(written as usize)];
    for part in slice.split(|&c| c == 0) {
        if part.is_empty() {
            continue;
        }
        let drive_str = String::from_utf16_lossy(part);
        let wide: Vec<u16> = part.iter().copied().chain(std::iter::once(0)).collect();
        let dtype = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };

        let path = Path::new(&drive_str);
        let is_dcim = has_camera_tree(path);
        let upper = drive_str.to_ascii_uppercase();
        let is_system_drive = upper.starts_with("C:");

        if dtype != DRIVE_REMOVABLE_CONST && !(dtype == DRIVE_FIXED_CONST && is_dcim && !is_system_drive)
        {
            continue;
        }

        let mut label_buf = [0u16; 260];
        let label_ok = unsafe {
            GetVolumeInformationW(
                PCWSTR(wide.as_ptr()),
                Some(&mut label_buf),
                None,
                None,
                None,
                None,
            )
            .is_ok()
        };
        let label_str = if label_ok {
            let end = label_buf
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(label_buf.len());
            String::from_utf16_lossy(&label_buf[..end]).trim().to_string()
        } else {
            String::new()
        };

        let mut total_bytes: u64 = 0;
        let mut free_bytes: u64 = 0;
        unsafe {
            let _ = GetDiskFreeSpaceExW(
                PCWSTR(wide.as_ptr()),
                None,
                Some(&mut total_bytes),
                Some(&mut free_bytes),
            );
        }

        if total_bytes == 0 && !path.exists() {
            continue;
        }

        let drive_letter = drive_str.trim_end_matches('\\');
        let display_label = if label_str.is_empty() {
            format!("存储卡 ({})", drive_letter)
        } else {
            format!("{} ({})", label_str, drive_letter)
        };

        drives.push(CardDriveInfo {
            path: drive_str,
            label: display_label,
            drive_type: if dtype == DRIVE_REMOVABLE_CONST {
                "removable".to_string()
            } else {
                "external_dcim".to_string()
            },
            total_bytes,
            free_bytes,
            has_dcim: is_dcim,
        });
    }

    drives.sort_by(|a, b| b.has_dcim.cmp(&a.has_dcim).then(a.path.cmp(&b.path)));
    drives
}

#[cfg(target_os = "macos")]
pub fn list_removable_drives_sync() -> Vec<CardDriveInfo> {
    let mut drives = Vec::new();
    let Ok(entries) = fs::read_dir("/Volumes") else {
        return drives;
    };
    let root_canon = fs::canonicalize("/").ok();

    for entry in entries.flatten() {
        let path = entry.path();
        if let Some(rc) = &root_canon {
            if fs::canonicalize(&path).ok().as_ref() == Some(rc) {
                continue;
            }
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.')
            || matches!(
                name.as_str(),
                "Macintosh HD" | "Preboot" | "Recovery" | "VM" | "Update" | "com.apple.TimeMachine.localsnapshots"
            )
        {
            continue;
        }
        if !path.is_dir() {
            continue;
        }

        let (total_bytes, free_bytes) = mac_volume_space(&path).unwrap_or((0, 0));
        let is_dcim = has_camera_tree(&path);
        drives.push(CardDriveInfo {
            path: path.to_string_lossy().to_string(),
            label: name,
            drive_type: if is_dcim {
                "external_dcim".to_string()
            } else {
                "removable".to_string()
            },
            total_bytes,
            free_bytes,
            has_dcim: is_dcim,
        });
    }
    drives.sort_by(|a, b| b.has_dcim.cmp(&a.has_dcim).then(a.path.cmp(&b.path)));
    drives
}

#[cfg(target_os = "macos")]
fn mac_volume_space(path: &Path) -> Option<(u64, u64)> {
    let out = std::process::Command::new("df")
        .arg("-k")
        .arg(path)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().nth(1)?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    if cols.len() >= 4 {
        let total_kb: u64 = cols[1].parse().ok()?;
        let avail_kb: u64 = cols[3].parse().ok()?;
        return Some((total_kb.saturating_mul(1024), avail_kb.saturating_mul(1024)));
    }
    None
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn list_removable_drives_sync() -> Vec<CardDriveInfo> {
    Vec::new()
}

pub fn scan_ingest_source_sync(source_dir: &str) -> Result<IngestScanSummary, String> {
    let root = Path::new(source_dir);
    if !root.exists() || !root.is_dir() {
        return Err("请选择有效的存储卡或源文件夹".to_string());
    }

    let mut summary = IngestScanSummary::default();
    for entry in WalkDir::new(root).into_iter().filter_map(|e| e.ok()) {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        if let Ok(rel) = p.strip_prefix(root) {
            if is_ignored_card_entry(rel) {
                continue;
            }
        }
        let Some(slot) = classify_ingest_file(p) else {
            continue;
        };
        let bytes = fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        summary.total_files += 1;
        summary.total_bytes = summary.total_bytes.saturating_add(bytes);
        match slot {
            MediaSlot::Image => summary.images += 1,
            MediaSlot::Raw => summary.raws += 1,
            MediaSlot::Video => summary.videos += 1,
        }
    }
    Ok(summary)
}

pub fn civil_ymd_from_unix_ms(unix_ms: i64, tz_offset_minutes: i32) -> (i32, u32, u32) {
    let adjusted_secs = (unix_ms / 1000) + (tz_offset_minutes as i64) * 60;
    let z = adjusted_secs.div_euclid(86_400) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year as i32, m as u32, d as u32)
}

fn extract_ymd_for_file(path: &Path, slot: &MediaSlot, tz_offset_minutes: i32) -> (i32, u32, u32) {
    if !matches!(slot, MediaSlot::Video) {
        if let Some(p_str) = path.to_str() {
            let exif = media::read_exif_info(p_str);
            if let Some(dt) = exif.date_taken {
                // EXIF display format: "YYYY-MM-DD HH:MM:SS" or "YYYY:MM:DD HH:MM:SS"
                let date_part = dt.split_whitespace().next().unwrap_or("");
                let normalized = date_part.replace(':', "-");
                let mut segs = normalized.split('-');
                if let (Some(y), Some(m), Some(d)) = (
                    segs.next().and_then(|s| s.parse::<i32>().ok()),
                    segs.next().and_then(|s| s.parse::<u32>().ok()),
                    segs.next().and_then(|s| s.parse::<u32>().ok()),
                ) {
                    if (1970..=2100).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d) {
                        return (y, m, d);
                    }
                }
            }
        }
    }

    let ms = fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0)
        });
    civil_ymd_from_unix_ms(ms, tz_offset_minutes)
}

fn fnv1a_update(hash: &mut u64, data: &[u8]) {
    for &b in data {
        *hash ^= b as u64;
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

fn verify_file_hash(path: &Path, expected_len: u64, expected_hash: u64) -> Result<(), String> {
    let f = File::open(path).map_err(|e| format!("校验打开目标文件失败: {}", e))?;
    let actual_len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if actual_len != expected_len {
        return Err(format!(
            "文件大小校验不一致 (期望 {} 字节，实际 {} 字节)",
            expected_len, actual_len
        ));
    }
    let mut reader = BufReader::with_capacity(256 * 1024, f);
    let mut buf = vec![0u8; 256 * 1024];
    let mut hash = 0xcbf29ce484222325u64;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("校验读取失败: {}", e))?;
        if n == 0 {
            break;
        }
        fnv1a_update(&mut hash, &buf[..n]);
    }
    if hash != expected_hash {
        return Err("文件回读校验和不一致，可能存在写入损坏".to_string());
    }
    Ok(())
}

fn copy_one_safe(
    src: &Path,
    dest_dir: &Path,
    dest_file_name: Option<&std::ffi::OsStr>,
    incremental_skip: bool,
    verify: bool,
) -> Result<(CopyOutcome, PathBuf), String> {
    let file_name = dest_file_name
        .or_else(|| src.file_name())
        .ok_or_else(|| "无效源文件名".to_string())?;
    let src_meta = fs::metadata(src).map_err(|e| format!("读取源文件信息失败: {}", e))?;
    let src_len = src_meta.len();
    let src_mtime = src_meta.modified().ok();

    let candidate = dest_dir.join(file_name);
    if candidate.exists() {
        let dest_len = fs::metadata(&candidate).map(|m| m.len()).unwrap_or(u64::MAX);
        if incremental_skip && dest_len == src_len {
            return Ok((CopyOutcome::Skipped, candidate));
        }
    }

    fs::create_dir_all(dest_dir).map_err(|e| format!("创建目标目录失败: {}", e))?;
    let final_dest = if candidate.exists() {
        unique_dest_path(dest_dir, file_name)
    } else {
        candidate
    };

    let tmp_name = format!(
        ".ingest_tmp_{}_{}",
        std::process::id(),
        file_name.to_string_lossy()
    );
    let tmp_path = dest_dir.join(tmp_name);

    let copy_res = (|| -> Result<u64, String> {
        let src_file = File::open(src).map_err(|e| format!("打开源文件失败: {}", e))?;
        let dst_file = File::create(&tmp_path).map_err(|e| format!("创建临时目标文件失败: {}", e))?;
        let mut reader = BufReader::with_capacity(256 * 1024, src_file);
        let mut writer = BufWriter::with_capacity(256 * 1024, dst_file);
        let mut buf = vec![0u8; 256 * 1024];
        let mut hash = 0xcbf29ce484222325u64;

        loop {
            if INGEST_CANCELLED.load(Ordering::SeqCst) {
                return Err("__CANCELLED__".to_string());
            }
            let n = reader
                .read(&mut buf)
                .map_err(|e| format!("读取源文件失败: {}", e))?;
            if n == 0 {
                break;
            }
            if verify {
                fnv1a_update(&mut hash, &buf[..n]);
            }
            writer
                .write_all(&buf[..n])
                .map_err(|e| format!("写入目标磁盘失败: {}", e))?;
        }
        writer
            .flush()
            .map_err(|e| format!("刷新写入缓冲区失败: {}", e))?;
        let inner_file = writer
            .into_inner()
            .map_err(|e| format!("完成文件写入失败: {}", e))?;
        let _ = inner_file.sync_all();
        if let Some(mt) = src_mtime {
            let _ = inner_file.set_modified(mt);
        }
        Ok(hash)
    })();

    let src_hash = match copy_res {
        Ok(h) => h,
        Err(e) => {
            let _ = fs::remove_file(&tmp_path);
            return Err(e);
        }
    };

    if let Err(e) = fs::rename(&tmp_path, &final_dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("提交目标文件失败: {}", e));
    }

    if verify {
        if let Err(e) = verify_file_hash(&final_dest, src_len, src_hash) {
            return Err(e);
        }
    }

    Ok((CopyOutcome::Copied(src_len), final_dest))
}

fn stamp_ingest_xmp_metadata(xmp_path: &Path, req: &IngestRequest) -> Result<(), String> {
    if req.creator.trim().is_empty()
        && req.rights.trim().is_empty()
        && req.headline.trim().is_empty()
    {
        return Ok(());
    }
    let existing = if xmp_path.exists() {
        xmp::read_xmp(xmp_path).unwrap_or_default()
    } else {
        xmp::XmpData::default()
    };
    let status = existing.status.as_deref().unwrap_or("pending");
    let rating = existing.rating.unwrap_or(0);
    let color = existing.color_label.as_deref().unwrap_or("");
    let desc = existing.description.as_deref().unwrap_or("");
    xmp::write_xmp_with_meta(
        xmp_path,
        status,
        rating,
        color,
        &existing.tags,
        desc,
        if req.creator.trim().is_empty() {
            None
        } else {
            Some(req.creator.trim())
        },
        if req.rights.trim().is_empty() {
            None
        } else {
            Some(req.rights.trim())
        },
        if req.headline.trim().is_empty() {
            None
        } else {
            Some(req.headline.trim())
        },
    )
}

fn resolve_ingest_dest_dir(
    target_root: &Path,
    source_root: &Path,
    src_file: &Path,
    slot: &MediaSlot,
    req: &IngestRequest,
    today_ymd: &str,
    year_str: &str,
    session_folder: &str,
) -> PathBuf {
    match req.layout.as_str() {
        "year_date" => target_root.join(year_str).join(session_folder),
        "by_exif_date" => {
            let (y, m, d) = extract_ymd_for_file(src_file, slot, req.tz_offset_minutes);
            let date_folder = format!("{:04}-{:02}-{:02}", y, m, d);
            let clean_proj = req.project_name.trim();
            if clean_proj.is_empty() {
                target_root.join(date_folder)
            } else {
                target_root.join(format!("{}_{}", date_folder, sanitize_folder_name(clean_proj)))
            }
        }
        "by_type" => {
            let sub = match slot {
                MediaSlot::Image => "JPG",
                MediaSlot::Raw => "RAW",
                MediaSlot::Video => "Video",
            };
            target_root.join(session_folder).join(sub)
        }
        "preserve_rel" => {
            let base = target_root.join(session_folder);
            if let Ok(rel_parent) = src_file
                .parent()
                .unwrap_or(source_root)
                .strip_prefix(source_root)
            {
                if !rel_parent.as_os_str().is_empty() {
                    return base.join(rel_parent);
                }
            }
            base
        }
        _ => {
            let _ = today_ymd;
            target_root.join(session_folder)
        }
    }
}

pub fn run_ingest_sync(app: Option<&AppHandle>, req: IngestRequest) -> Result<IngestResult, String> {
    INGEST_CANCELLED.store(false, Ordering::SeqCst);

    let source_root = Path::new(&req.source_dir);
    if !source_root.exists() || !source_root.is_dir() {
        return Err(format!("源目录无效: {}", req.source_dir));
    }
    let target_root = Path::new(&req.target_dir);
    fs::create_dir_all(target_root).map_err(|e| format!("无法创建目标目录: {}", e))?;

    let backup_root_opt = if req.enable_backup && !req.backup_dir.trim().is_empty() {
        let bp = PathBuf::from(req.backup_dir.trim());
        fs::create_dir_all(&bp).map_err(|e| format!("无法创建热备目录: {}", e))?;
        Some(bp)
    } else {
        None
    };

    let today_ymd = if !req.today_ymd.trim().is_empty() {
        req.today_ymd.trim().to_string()
    } else {
        let now_ms = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let (y, m, d) = civil_ymd_from_unix_ms(now_ms, req.tz_offset_minutes);
        format!("{:04}-{:02}-{:02}", y, m, d)
    };
    let year_str = today_ymd.split('-').next().unwrap_or("2026").to_string();
    let clean_proj = req.project_name.trim();
    let session_folder = if clean_proj.is_empty() {
        today_ymd.clone()
    } else {
        format!("{}_{}", today_ymd, sanitize_folder_name(clean_proj))
    };

    let mut queue: Vec<(PathBuf, MediaSlot, u64)> = Vec::new();
    let mut total_bytes = 0u64;
    for entry in WalkDir::new(source_root).into_iter().filter_map(|e| e.ok()) {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        if let Ok(rel) = p.strip_prefix(source_root) {
            if is_ignored_card_entry(rel) {
                continue;
            }
        }
        let Some(slot) = classify_ingest_file(p) else {
            continue;
        };
        let sz = fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        total_bytes = total_bytes.saturating_add(sz);
        queue.push((p.to_path_buf(), slot, sz));
    }

    queue.sort_by(|a, b| a.0.cmp(&b.0));

    let rename_mode = req.rename_template.trim();
    let has_xmp_stamp = !req.creator.trim().is_empty()
        || !req.rights.trim().is_empty()
        || !req.headline.trim().is_empty();
    let mut stem_rename_map: HashMap<String, String> = HashMap::new();
    let mut seq_counter = 0usize;

    let total_files = queue.len();
    let mut res = IngestResult::default();
    let mut dest_dir_set: HashSet<String> = HashSet::new();
    let mut copied_xmp_set: HashSet<PathBuf> = HashSet::new();
    let mut stamped_xmp_set: HashSet<PathBuf> = HashSet::new();
    let mut processed_bytes = 0u64;

    for (idx, (src_path, slot, file_sz)) in queue.into_iter().enumerate() {
        if INGEST_CANCELLED.load(Ordering::SeqCst) {
            res.cancelled = true;
            break;
        }

        let file_name = src_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();

        // Synchronize stem renaming across paired JPG + RAW + XMP from the same shot
        let target_dest_name: Option<std::ffi::OsString> = if rename_mode == "date_project_seq"
            || rename_mode == "date_orig"
        {
            let parent_key = src_path
                .parent()
                .map(|p| p.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let orig_stem = src_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("IMG");
            let orig_ext = src_path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("");
            let pair_key = if matches!(slot, MediaSlot::Video) {
                format!("vid|{}|{}|{}", parent_key, orig_stem.to_lowercase(), orig_ext.to_lowercase())
            } else {
                format!("img|{}|{}", parent_key, orig_stem.to_lowercase())
            };
            let new_stem = stem_rename_map
                .entry(pair_key)
                .or_insert_with(|| {
                    seq_counter += 1;
                    let (y, m, d) = extract_ymd_for_file(&src_path, &slot, req.tz_offset_minutes);
                    let ymd = format!("{:04}{:02}{:02}", y, m, d);
                    if rename_mode == "date_project_seq" {
                        let proj = if req.project_name.trim().is_empty() {
                            "Shoot".to_string()
                        } else {
                            sanitize_folder_name(req.project_name.trim())
                        };
                        format!("{}_{}_{:04}", ymd, proj, seq_counter)
                    } else {
                        format!("{}_{}", ymd, orig_stem)
                    }
                })
                .clone();
            let full = if orig_ext.is_empty() {
                new_stem
            } else {
                format!("{}.{}", new_stem, orig_ext)
            };
            Some(std::ffi::OsString::from(full))
        } else {
            None
        };

        if let Some(a) = app {
            let _ = a.emit(
                "ingest-progress",
                IngestProgress {
                    current: idx + 1,
                    total: total_files,
                    copied_bytes: processed_bytes,
                    total_bytes,
                    file_name: file_name.clone(),
                    phase: "copying".to_string(),
                },
            );
        }

        let dest_dir = resolve_ingest_dest_dir(
            target_root,
            source_root,
            &src_path,
            &slot,
            &req,
            &today_ymd,
            &year_str,
            &session_folder,
        );
        let dest_dir_str = dest_dir.to_string_lossy().to_string();
        if res.primary_dest_dir.is_empty() {
            res.primary_dest_dir = if req.layout == "by_exif_date" {
                target_root.to_string_lossy().to_string()
            } else if req.layout == "by_type" {
                target_root.join(&session_folder).to_string_lossy().to_string()
            } else {
                dest_dir_str.clone()
            };
        }
        if dest_dir_set.insert(dest_dir_str.clone()) {
            res.dest_dirs.push(dest_dir_str);
        }

        let mut primary_final_dest: Option<PathBuf> = None;
        match copy_one_safe(
            &src_path,
            &dest_dir,
            target_dest_name.as_deref(),
            req.incremental_skip,
            req.verify_after_copy,
        ) {
            Ok((CopyOutcome::Copied(bytes), fdest)) => {
                primary_final_dest = Some(fdest);
                res.copied_files += 1;
                res.copied_bytes = res.copied_bytes.saturating_add(bytes);
                if req.verify_after_copy {
                    res.verified_files += 1;
                }
            }
            Ok((CopyOutcome::Skipped, fdest)) => {
                primary_final_dest = Some(fdest);
                res.skipped_files += 1;
            }
            Err(e) if e == "__CANCELLED__" => {
                res.cancelled = true;
                break;
            }
            Err(e) => {
                res.errors.push(format!("{}: {}", file_name, e));
            }
        }

        // Copy companion .xmp sidecar (keeping new stem if renamed) & optionally stamp IPTC/XMP metadata
        let xmp_src = src_path.with_extension("xmp");
        let dest_xmp_path = primary_final_dest
            .as_ref()
            .map(|p| p.with_extension("xmp"))
            .unwrap_or_else(|| dest_dir.join(xmp_src.file_name().unwrap_or_default()));
        if xmp_src.is_file() && copied_xmp_set.insert(dest_xmp_path.clone()) {
            let xmp_dest_name = dest_xmp_path.file_name().map(|n| n.to_os_string());
            let _ = copy_one_safe(
                &xmp_src,
                &dest_dir,
                xmp_dest_name.as_deref(),
                req.incremental_skip,
                false,
            );
        }
        if has_xmp_stamp && stamped_xmp_set.insert(dest_xmp_path.clone()) {
            let _ = stamp_ingest_xmp_metadata(&dest_xmp_path, &req);
        }

        if let Some(backup_root) = &backup_root_opt {
            if INGEST_CANCELLED.load(Ordering::SeqCst) {
                res.cancelled = true;
                break;
            }
            let backup_dest_dir = resolve_ingest_dest_dir(
                backup_root,
                source_root,
                &src_path,
                &slot,
                &req,
                &today_ymd,
                &year_str,
                &session_folder,
            );
            let mut backup_final_dest: Option<PathBuf> = None;
            match copy_one_safe(
                &src_path,
                &backup_dest_dir,
                target_dest_name.as_deref(),
                req.incremental_skip,
                req.verify_after_copy,
            ) {
                Ok((CopyOutcome::Copied(_), bdest)) => {
                    backup_final_dest = Some(bdest);
                    res.backup_copied_files += 1;
                }
                Ok((CopyOutcome::Skipped, bdest)) => {
                    backup_final_dest = Some(bdest);
                }
                Err(e) if e == "__CANCELLED__" => {
                    res.cancelled = true;
                    break;
                }
                Err(e) => {
                    res.errors.push(format!("热备 {}: {}", file_name, e));
                }
            }
            let backup_xmp_path = backup_final_dest
                .as_ref()
                .map(|p| p.with_extension("xmp"))
                .unwrap_or_else(|| backup_dest_dir.join(xmp_src.file_name().unwrap_or_default()));
            if xmp_src.is_file() && copied_xmp_set.insert(backup_xmp_path.clone()) {
                let xmp_dest_name = backup_xmp_path.file_name().map(|n| n.to_os_string());
                let _ = copy_one_safe(
                    &xmp_src,
                    &backup_dest_dir,
                    xmp_dest_name.as_deref(),
                    req.incremental_skip,
                    false,
                );
            }
            if has_xmp_stamp && stamped_xmp_set.insert(backup_xmp_path.clone()) {
                let _ = stamp_ingest_xmp_metadata(&backup_xmp_path, &req);
            }
        }

        processed_bytes = processed_bytes.saturating_add(file_sz);
        if let Some(a) = app {
            let _ = a.emit(
                "ingest-progress",
                IngestProgress {
                    current: idx + 1,
                    total: total_files,
                    copied_bytes: processed_bytes,
                    total_bytes,
                    file_name,
                    phase: if req.verify_after_copy {
                        "verifying".to_string()
                    } else {
                        "copying".to_string()
                    },
                },
            );
        }
    }

    if res.primary_dest_dir.is_empty() {
        res.primary_dest_dir = target_root.join(&session_folder).to_string_lossy().to_string();
    }

    Ok(res)
}

pub fn eject_drive_sync(path: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let drive = path.trim().trim_end_matches(['\\', '/']);
        if drive.len() < 2 || drive.as_bytes()[1] != b':' {
            return Err("仅支持弹出盘符根目录（如 E:）".to_string());
        }
        let drive_root = &drive[..2];
        if drive_root.eq_ignore_ascii_case("C:") {
            return Err("禁止弹出系统盘 C:".to_string());
        }
        let ps_cmd = format!(
            "$s = New-Object -ComObject Shell.Application; $item = $s.Namespace(17).ParseName('{}'); if ($item) {{ $item.InvokeVerb('Eject') }} else {{ exit 1 }}",
            drive_root
        );
        let encoded = crate::encode_ps_utf16le_base64(&ps_cmd);
        let mut cmd = std::process::Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded]);
        cmd.creation_flags(0x08000000);
        let status = cmd
            .status()
            .map_err(|e| format!("执行安全弹出失败: {}", e))?;
        if !status.success() {
            return Err("系统未能弹出该存储卡，请确认没有文件正在占用".to_string());
        }
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("diskutil")
            .args(["eject", path])
            .status()
            .map_err(|e| format!("调用 diskutil 弹出失败: {}", e))?;
        if !status.success() {
            return Err("无法安全推出存储卡，请确认没有程序正在占用".to_string());
        }
        return Ok(());
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = path;
        Err("当前系统暂不支持快捷弹出".to_string())
    }
}
