use image::{imageops::FilterType, GenericImageView, ImageFormat};
use serde::Serialize;
use std::fs::File;
use std::io::{BufReader, Cursor};
use std::path::Path;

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
    let swap_axes = matches!(orientation, 5 | 6 | 7 | 8);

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
pub fn extract_shell_thumbnail(src_path: &Path, dest_jpg: &Path) -> Result<(), String> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };
    use windows::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK,
        SIIGBF_THUMBNAILONLY,
    };

    let wide: Vec<u16> = src_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let hr_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = hr_init.is_ok();

        let res = (|| -> Result<(), String> {
            let factory: IShellItemImageFactory =
                SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)
                    .map_err(|e| format!("SHCreateItemFromParsingName failed: {}", e))?;

            let hbitmap = factory
                .GetImage(
                    SIZE { cx: 420, cy: 420 },
                    SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK,
                )
                .map_err(|e| format!("GetImage failed: {}", e))?;

            let mut bm = BITMAP::default();
            let got = GetObjectW(
                hbitmap.into(),
                std::mem::size_of::<BITMAP>() as i32,
                Some(&mut bm as *mut _ as *mut c_void),
            );
            if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
                let _ = DeleteObject(hbitmap.into());
                return Err("无效位图尺寸".to_string());
            }

            let w = bm.bmWidth as u32;
            let h = bm.bmHeight as u32;
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32), // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let mut bgra = vec![0u8; (w * h * 4) as usize];
            let hdc = GetDC(None);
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
            let _ = DeleteObject(hbitmap.into());

            if lines == 0 {
                return Err("GetDIBits 读取像素失败".to_string());
            }

            // Convert BGRA -> RGB
            let mut rgb = Vec::with_capacity((w * h * 3) as usize);
            for chunk in bgra.chunks_exact(4) {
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

            std::fs::write(dest_jpg, out.into_inner())
                .map_err(|e| format!("保存缩略图失败: {}", e))?;
            Ok(())
        })();

        if should_uninit {
            CoUninitialize();
        }
        res
    }
}

#[cfg(target_os = "macos")]
pub fn extract_shell_thumbnail(src_path: &Path, dest_jpg: &Path) -> Result<(), String> {
    let sips_ok = std::process::Command::new("sips")
        .args([
            "-Z",
            "420",
            "-s",
            "format",
            "jpeg",
            &src_path.to_string_lossy(),
            "--out",
            &dest_jpg.to_string_lossy(),
        ])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    if sips_ok
        && dest_jpg.exists()
        && std::fs::metadata(dest_jpg)
            .map(|m| m.len() > 0)
            .unwrap_or(false)
    {
        return Ok(());
    }

    // Fallback to macOS Quick Look thumbnailer (handles video MOV/MP4 & camera RAW)
    let tmp_dir = std::env::temp_dir().join(format!(
        "image_select_ql_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::create_dir_all(&tmp_dir);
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
            if ql_png.exists() {
                if let Ok(img) = image::open(&ql_png) {
                    let mut out = Cursor::new(Vec::with_capacity(32_768));
                    if img.write_to(&mut out, ImageFormat::Jpeg).is_ok()
                        && std::fs::write(dest_jpg, out.into_inner()).is_ok()
                    {
                        let _ = std::fs::remove_dir_all(&tmp_dir);
                        return Ok(());
                    }
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&tmp_dir);
    Err("macOS 缩略图生成失败".to_string())
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn extract_shell_thumbnail(_src_path: &Path, _dest_jpg: &Path) -> Result<(), String> {
    Err("当前系统暂不支持原生缩略图".to_string())
}
