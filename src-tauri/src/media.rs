use image::{imageops::FilterType, GenericImageView, ImageFormat};
use serde::Serialize;
#[cfg(any(target_os = "windows", target_os = "macos"))]
use std::fs;
use std::fs::File;
use std::io::{BufReader, Cursor};
use std::path::Path;
#[cfg(any(target_os = "windows", target_os = "macos"))]
use std::path::PathBuf;
#[cfg(any(target_os = "windows", target_os = "macos"))]
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(any(target_os = "windows", target_os = "macos"))]
static MEDIA_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn is_non_empty_file(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && m.len() > 0)
        .unwrap_or(false)
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn unique_media_tmp_path(dest: &Path, prefix: &str, ext: &str) -> PathBuf {
    let seq = MEDIA_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let stem = dest.file_stem().and_then(|s| s.to_str()).unwrap_or("tmp");
    let ext_part = if ext.is_empty() {
        String::new()
    } else {
        format!(".{}", ext)
    };
    parent.join(format!(
        ".{}_{}_{}_{}{}",
        prefix,
        stem,
        std::process::id(),
        seq,
        ext_part
    ))
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn atomic_rename_media_tmp(tmp: &Path, dest: &Path) -> Result<(), String> {
    if !is_non_empty_file(tmp) {
        let _ = fs::remove_file(tmp);
        return Err("生成的缩略图文件为空".to_string());
    }
    match fs::rename(tmp, dest) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(tmp);
            if is_non_empty_file(dest) {
                Ok(())
            } else {
                Err(format!("提交缩略图失败: {}", e))
            }
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn atomic_write_media_bytes(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Err("缩略图数据为空".to_string());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建缩略图目录失败: {}", e))?;
    }
    let ext = dest.extension().and_then(|e| e.to_str()).unwrap_or("jpg");
    let tmp = unique_media_tmp_path(dest, "media_tmp", ext);
    if let Err(e) = fs::write(&tmp, bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("保存缩略图失败: {}", e));
    }
    atomic_rename_media_tmp(&tmp, dest)
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ExifInfo {
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub focal_length: Option<String>,
    pub aperture: Option<String>,
    pub shutter_speed: Option<String>,
    pub iso: Option<String>,
    pub date_taken: Option<String>,
    pub dimensions: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct HistogramData {
    pub r: Vec<u8>,
    pub g: Vec<u8>,
    pub b: Vec<u8>,
    pub luma: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct MediaDetails {
    pub exif: ExifInfo,
    pub histogram: Option<HistogramData>,
    pub focus: Option<crate::focus::FocusOverlayData>,
}

/// EXIF uses colons, ISO dates use hyphens. Never normalize an impossible
/// calendar day into a different month when sorting or creating folders.
pub(crate) fn capture_date(raw: &str) -> Option<(i32, u32, u32)> {
    let b = raw.as_bytes();
    if b.len() != 10
        || !matches!(b[4], b'-' | b':')
        || b[7] != b[4]
        || !b.iter().enumerate().all(|(i, v)| i == 4 || i == 7 || v.is_ascii_digit())
    {
        return None;
    }
    let y: i32 = raw[..4].parse().ok()?;
    let m: u32 = raw[5..7].parse().ok()?;
    let d: u32 = raw[8..].parse().ok()?;
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = match m {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    (y > 0 && (1..=days).contains(&d)).then_some((y, m, d))
}

fn clean_exif_str(s: String) -> Option<String> {
    let trimmed = s.trim().trim_matches('"').trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn extract_exif_core(path: &Path, include_dims: bool) -> ExifInfo {
    let mut info = ExifInfo::default();
    let raw_dims = if include_dims {
        image::image_dimensions(path).ok()
    } else {
        None
    };

    let Ok(file) = File::open(path) else {
        if let Some((w, h)) = raw_dims {
            info.dimensions = Some(format!("{} × {}", w, h));
        }
        return info;
    };
    let mut reader = BufReader::new(file);
    let Ok(exif) = exif::Reader::new().read_from_container(&mut reader) else {
        if let Some((w, h)) = raw_dims {
            info.dimensions = Some(format!("{} × {}", w, h));
        }
        return info;
    };

    let orientation = exif
        .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .unwrap_or(1);
    let swap_axes = matches!(orientation, 5..=8);

    if let Some((w, h)) = raw_dims {
        let (dw, dh) = if swap_axes { (h, w) } else { (w, h) };
        info.dimensions = Some(format!("{} × {}", dw, dh));
    }

    let get_val = |tag: exif::Tag| -> Option<String> {
        exif.get_field(tag, exif::In::PRIMARY)
            .and_then(|f| clean_exif_str(f.display_value().with_unit(&exif).to_string()))
    };

    let make = get_val(exif::Tag::Make);
    let model = get_val(exif::Tag::Model);
    info.camera = match (make, model) {
        (Some(mk), Some(md)) => {
            if md.to_lowercase().starts_with(&mk.to_lowercase()) {
                Some(md)
            } else {
                Some(format!("{} {}", mk, md))
            }
        }
        (None, Some(md)) => Some(md),
        (Some(mk), None) => Some(mk),
        _ => None,
    };

    info.lens = get_val(exif::Tag::LensModel);
    info.focal_length = get_val(exif::Tag::FocalLength);
    info.aperture = get_val(exif::Tag::FNumber);
    info.shutter_speed = get_val(exif::Tag::ExposureTime);
    info.iso = get_val(exif::Tag::PhotographicSensitivity).map(|v| format!("ISO {}", v));
    info.date_taken = get_val(exif::Tag::DateTimeOriginal);

    if include_dims && info.dimensions.is_none() {
        if let (Some(w), Some(h)) = (
            get_val(exif::Tag::PixelXDimension).map(|s| s.replace(" pixels", "")),
            get_val(exif::Tag::PixelYDimension).map(|s| s.replace(" pixels", "")),
        ) {
            let (dw, dh) = if swap_axes { (h, w) } else { (w, h) };
            info.dimensions = Some(format!("{} × {}", dw, dh));
        }
    }

    info
}

pub fn read_exif_info(path_str: &str) -> ExifInfo {
    extract_exif_core(Path::new(path_str), true)
}

/// Fast EXIF header-only read (skips decoding full image dimensions) for folder scan indexing.
pub fn read_exif_header_fast(path_str: &str) -> ExifInfo {
    extract_exif_core(Path::new(path_str), false)
}

pub fn apply_orientation_code(
    img: image::DynamicImage,
    orientation: u32,
) -> image::DynamicImage {
    match orientation {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    }
}

pub fn read_exif_orientation_from_bytes(bytes: &[u8]) -> Option<u32> {
    let mut cursor = Cursor::new(bytes);
    let ex = exif::Reader::new().read_from_container(&mut cursor).ok()?;
    let field = ex.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?;
    field.value.get_uint(0)
}

pub fn read_exif_orientation_from_path(path: &Path) -> Option<u32> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::new(file);
    let ex = exif::Reader::new().read_from_container(&mut reader).ok()?;
    let field = ex.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?;
    field.value.get_uint(0)
}

pub fn apply_exif_orientation(
    img: image::DynamicImage,
    bytes: &[u8],
) -> image::DynamicImage {
    match read_exif_orientation_from_bytes(bytes) {
        Some(orient) => apply_orientation_code(img, orient),
        None => img,
    }
}

pub fn compute_histogram_from_path(path_str: &str) -> Option<HistogramData> {
    let img = image::open(path_str).ok()?;
    let small = if img.width() > 320 || img.height() > 320 {
        img.resize(320, 320, FilterType::Nearest)
    } else {
        img
    };

    let mut r_bins = [0u32; 64];
    let mut g_bins = [0u32; 64];
    let mut b_bins = [0u32; 64];
    let mut l_bins = [0u32; 64];

    for (_, _, px) in small.pixels() {
        let [r, g, b, _] = px.0;
        let l = (0.2126 * (r as f32) + 0.7152 * (g as f32) + 0.0722 * (b as f32))
            .clamp(0.0, 255.0) as u8;
        r_bins[(r >> 2) as usize] += 1;
        g_bins[(g >> 2) as usize] += 1;
        b_bins[(b >> 2) as usize] += 1;
        l_bins[(l >> 2) as usize] += 1;
    }

    let max_val = r_bins
        .iter()
        .chain(g_bins.iter())
        .chain(b_bins.iter())
        .chain(l_bins.iter())
        .copied()
        .max()
        .unwrap_or(1)
        .max(1) as f32;

    let norm = |arr: &[u32; 64]| -> Vec<u8> {
        arr.iter()
            .map(|&v| ((v as f32 / max_val) * 100.0).round().clamp(0.0, 100.0) as u8)
            .collect()
    };

    Some(HistogramData {
        r: norm(&r_bins),
        g: norm(&g_bins),
        b: norm(&b_bins),
        luma: norm(&l_bins),
    })
}

/// Extracts a video (or shell-supported media) thumbnail using Windows Shell IShellItemImageFactory.
#[cfg(target_os = "windows")]
fn extract_shell_thumbnail_sta(src_path: &Path, dest_jpg: &Path) -> Result<(), String> {
    use std::ffi::c_void;
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
    };
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SIIGBF_BIGGERSIZEOK, SIIGBF_THUMBNAILONLY,
    };

    struct BitmapGuard(HBITMAP);
    impl Drop for BitmapGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = DeleteObject(self.0.into());
            }
        }
    }

    unsafe {
        let factory: IShellItemImageFactory = crate::win_shell_create_item(src_path)
            .map_err(|e| format!("SHCreateItemFromParsingName failed: {}", e))?;

        let hbitmap = factory
            .GetImage(
                SIZE { cx: 420, cy: 420 },
                SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK,
            )
            .map_err(|e| format!("GetImage failed: {}", e))?;
        let _bmp_guard = BitmapGuard(hbitmap);

        let mut bm = BITMAP::default();
        let got = GetObjectW(
            hbitmap.into(),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bm as *mut _ as *mut c_void),
        );
        if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
            return Err("无效位图尺寸".to_string());
        }

        let w = bm.bmWidth as u32;
        let h = bm.bmHeight as u32;
        if w > 32_768 || h > 32_768 {
            return Err("缩略图位图尺寸过大".to_string());
        }
        let bgra_len = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| "缩略图尺寸溢出".to_string())?;
        let rgb_len = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(3))
            .ok_or_else(|| "缩略图尺寸溢出".to_string())?;

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: bm.bmWidth,
                biHeight: -bm.bmHeight, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let hdc = GetDC(None);
        if hdc.is_invalid() {
            return Err("获取 GDI 设备上下文失败".to_string());
        }

        let mut bgra = vec![0u8; bgra_len];
        let lines = GetDIBits(
            hdc,
            hbitmap,
            0,
            h,
            Some(bgra.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, hdc);

        if lines == 0 {
            return Err("GetDIBits 读取像素失败".to_string());
        }

        // Convert BGRA -> RGB
        let mut rgb = Vec::with_capacity(rgb_len);
        let (chunks, _) = bgra.as_chunks::<4>();
        for chunk in chunks {
            rgb.push(chunk[2]);
            rgb.push(chunk[1]);
            rgb.push(chunk[0]);
        }

        let img = image::RgbImage::from_raw(w, h, rgb)
            .ok_or_else(|| "构造缩略图失败".to_string())?;
        let mut out = Cursor::new(Vec::with_capacity(32_768));
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut out, ImageFormat::Jpeg)
            .map_err(|e| format!("编码缩略图失败: {}", e))?;

        atomic_write_media_bytes(dest_jpg, &out.into_inner())
    }
}

#[cfg(target_os = "windows")]
pub fn extract_shell_thumbnail(src_path: &Path, dest_jpg: &Path) -> Result<(), String> {
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
    };

    struct ComInitGuard;
    impl Drop for ComInitGuard {
        fn drop(&mut self) {
            unsafe {
                CoUninitialize();
            }
        }
    }

    let hr_init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if hr_init.is_ok() {
        let _com_guard = ComInitGuard;
        extract_shell_thumbnail_sta(src_path, dest_jpg)
    } else if hr_init == RPC_E_CHANGED_MODE {
        let src_owned = src_path.to_path_buf();
        let dest_owned = dest_jpg.to_path_buf();
        std::thread::spawn(move || {
            let hr_thread = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if hr_thread.is_ok() {
                let _com_guard = ComInitGuard;
                extract_shell_thumbnail_sta(&src_owned, &dest_owned)
            } else {
                Err(format!("CoInitializeEx (STA thread) failed: {:?}", hr_thread))
            }
        })
        .join()
        .map_err(|_| "缩略图 STA COM 线程异常终止".to_string())?
    } else {
        Err(format!("CoInitializeEx failed: {:?}", hr_init))
    }
}

#[cfg(target_os = "macos")]
pub fn extract_shell_thumbnail(src_path: &Path, dest_jpg: &Path) -> Result<(), String> {
    if let Some(parent) = dest_jpg.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建缩略图目录失败: {}", e))?;
    }
    let tmp_sips = unique_media_tmp_path(dest_jpg, "sips", "jpg");
    let sips_ok = std::process::Command::new("sips")
        .args([
            "-Z",
            "420",
            "-s",
            "format",
            "jpeg",
            &src_path.to_string_lossy(),
            "--out",
            &tmp_sips.to_string_lossy(),
        ])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    if sips_ok && is_non_empty_file(&tmp_sips) {
        if let Some(orient) = read_exif_orientation_from_path(&tmp_sips).filter(|o| (2..=8).contains(o)) {
            if let Ok(bytes) = fs::read(&tmp_sips) {
                if let Ok(decoded) = image::load_from_memory(&bytes) {
                    let oriented = apply_orientation_code(decoded, orient);
                    let mut out = Cursor::new(Vec::with_capacity(32_768));
                    if oriented.write_to(&mut out, ImageFormat::Jpeg).is_ok() {
                        let _ = fs::remove_file(&tmp_sips);
                        return atomic_write_media_bytes(dest_jpg, &out.into_inner());
                    }
                }
            }
        }
        return atomic_rename_media_tmp(&tmp_sips, dest_jpg);
    }
    let _ = fs::remove_file(&tmp_sips);

    // Fallback to macOS Quick Look thumbnailer (handles video MOV/MP4 & camera RAW)
    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let seq = MEDIA_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_dir = std::env::temp_dir().join(format!(
        "image_select_ql_{}_{}_{}",
        std::process::id(),
        seq,
        nanos
    ));
    let _dir_guard = TempDirGuard(tmp_dir.clone());
    let _ = fs::create_dir_all(&tmp_dir);

    let ql_ok = std::process::Command::new("qlmanage")
        .args([
            "-t",
            "-s",
            "420",
            "-o",
            &tmp_dir.to_string_lossy(),
            &src_path.to_string_lossy(),
        ])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    if ql_ok {
        if let Some(file_name) = src_path.file_name().and_then(|n| n.to_str()) {
            let ql_png = tmp_dir.join(format!("{}.png", file_name));
            if is_non_empty_file(&ql_png) {
                if let Ok(img) = image::open(&ql_png) {
                    let mut out = Cursor::new(Vec::with_capacity(32_768));
                    if img.write_to(&mut out, ImageFormat::Jpeg).is_ok() {
                        return atomic_write_media_bytes(dest_jpg, &out.into_inner());
                    }
                }
            }
        }
    }
    Err("macOS 缩略图生成失败".to_string())
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn extract_shell_thumbnail(_src_path: &Path, _dest_jpg: &Path) -> Result<(), String> {
    Err("当前系统暂不支持原生缩略图".to_string())
}
