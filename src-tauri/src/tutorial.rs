use image::{codecs::jpeg::JpegEncoder, Rgb, RgbImage};
use std::fs;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

pub struct ExifSpec<'a> {
    pub make: &'a str,
    pub model: &'a str,
    pub lens: &'a str,
    pub focal_mm: u32,
    pub fnumber_x10: u32,
    pub shutter_den: u32,
    pub iso: u16,
    pub date_str: &'a str,
}

fn push_ifd_ascii(
    entries: &mut Vec<[u8; 12]>,
    data_buf: &mut Vec<u8>,
    data_base_offset: u32,
    tag: u16,
    text: &str,
) {
    let mut bytes = text.as_bytes().to_vec();
    if !bytes.ends_with(&[0]) {
        bytes.push(0);
    }
    let count = bytes.len() as u32;
    let mut e = [0u8; 12];
    e[0..2].copy_from_slice(&tag.to_be_bytes());
    e[2..4].copy_from_slice(&2u16.to_be_bytes()); // ASCII
    e[4..8].copy_from_slice(&count.to_be_bytes());
    if count <= 4 {
        e[8..8 + bytes.len()].copy_from_slice(&bytes);
    } else {
        let off = data_base_offset + data_buf.len() as u32;
        e[8..12].copy_from_slice(&off.to_be_bytes());
        data_buf.extend_from_slice(&bytes);
    }
    entries.push(e);
}

fn push_ifd_rational(
    entries: &mut Vec<[u8; 12]>,
    data_buf: &mut Vec<u8>,
    data_base_offset: u32,
    tag: u16,
    num: u32,
    den: u32,
) {
    let mut e = [0u8; 12];
    e[0..2].copy_from_slice(&tag.to_be_bytes());
    e[2..4].copy_from_slice(&5u16.to_be_bytes()); // RATIONAL
    e[4..8].copy_from_slice(&1u32.to_be_bytes());
    let off = data_base_offset + data_buf.len() as u32;
    e[8..12].copy_from_slice(&off.to_be_bytes());
    data_buf.extend_from_slice(&num.to_be_bytes());
    data_buf.extend_from_slice(&den.to_be_bytes());
    entries.push(e);
}

fn push_ifd_short(entries: &mut Vec<[u8; 12]>, tag: u16, value: u16) {
    let mut e = [0u8; 12];
    e[0..2].copy_from_slice(&tag.to_be_bytes());
    e[2..4].copy_from_slice(&3u16.to_be_bytes()); // SHORT
    e[4..8].copy_from_slice(&1u32.to_be_bytes());
    e[8..10].copy_from_slice(&value.to_be_bytes());
    entries.push(e);
}

fn push_ifd_long(entries: &mut Vec<[u8; 12]>, tag: u16, value: u32) {
    let mut e = [0u8; 12];
    e[0..2].copy_from_slice(&tag.to_be_bytes());
    e[2..4].copy_from_slice(&4u16.to_be_bytes()); // LONG
    e[4..8].copy_from_slice(&1u32.to_be_bytes());
    e[8..12].copy_from_slice(&value.to_be_bytes());
    entries.push(e);
}

/// Builds a big-endian TIFF/EXIF header + IFD0 + ExifIFD payload for JPEG APP1 or outer TIFF RAW files.
fn build_tiff_exif(spec: &ExifSpec<'_>) -> Vec<u8> {
    // Layout inside TIFF payload:
    // 0..8: "MM\x00*\x00\x00\x00\x08"
    // 8: IFD0 (4 entries: Make 0x010F, Model 0x0110, Orientation 0x0112, ExifIFD 0x8769)
    //    size = 2 + 4*12 + 4 = 54 bytes -> ends at 62
    // 62: ExifIFD (6 entries: ExposureTime 0x829A, FNumber 0x829D, ISO 0x8827, DateTimeOriginal 0x9003, FocalLength 0x920A, LensModel 0xA434)
    //    size = 2 + 6*12 + 4 = 78 bytes -> ends at 140
    let ifd0_offset = 8u32;
    let ifd0_size = 2 + 4 * 12 + 4;
    let exif_ifd_offset = ifd0_offset + ifd0_size as u32; // 62
    let exif_ifd_size = 2 + 6 * 12 + 4;
    let data_base_offset = exif_ifd_offset + exif_ifd_size as u32; // 140

    let mut data_buf = Vec::new();
    let mut ifd0 = Vec::new();
    push_ifd_ascii(&mut ifd0, &mut data_buf, data_base_offset, 0x010F, spec.make);
    push_ifd_ascii(&mut ifd0, &mut data_buf, data_base_offset, 0x0110, spec.model);
    push_ifd_short(&mut ifd0, 0x0112, 1);
    push_ifd_long(&mut ifd0, 0x8769, exif_ifd_offset);

    let mut exif_ifd = Vec::new();
    push_ifd_rational(
        &mut exif_ifd,
        &mut data_buf,
        data_base_offset,
        0x829A,
        1,
        spec.shutter_den,
    );
    push_ifd_rational(
        &mut exif_ifd,
        &mut data_buf,
        data_base_offset,
        0x829D,
        spec.fnumber_x10,
        10,
    );
    push_ifd_short(&mut exif_ifd, 0x8827, spec.iso);
    push_ifd_ascii(
        &mut exif_ifd,
        &mut data_buf,
        data_base_offset,
        0x9003,
        spec.date_str,
    );
    push_ifd_rational(
        &mut exif_ifd,
        &mut data_buf,
        data_base_offset,
        0x920A,
        spec.focal_mm,
        1,
    );
    push_ifd_ascii(
        &mut exif_ifd,
        &mut data_buf,
        data_base_offset,
        0xA434,
        spec.lens,
    );

    let mut tiff = Vec::with_capacity(data_base_offset as usize + data_buf.len());
    tiff.extend_from_slice(&[0x4D, 0x4D, 0x00, 0x2A]);
    tiff.extend_from_slice(&ifd0_offset.to_be_bytes());
    tiff.extend_from_slice(&(ifd0.len() as u16).to_be_bytes());
    for e in ifd0 {
        tiff.extend_from_slice(&e);
    }
    tiff.extend_from_slice(&0u32.to_be_bytes()); // next IFD = 0

    tiff.extend_from_slice(&(exif_ifd.len() as u16).to_be_bytes());
    for e in exif_ifd {
        tiff.extend_from_slice(&e);
    }
    tiff.extend_from_slice(&0u32.to_be_bytes()); // next IFD = 0
    tiff.extend_from_slice(&data_buf);
    tiff
}

/// Builds a standards-compliant JPEG APP1 EXIF segment (big-endian TIFF) and injects it after SOI.
fn inject_exif(jpeg_bytes: &[u8], spec: &ExifSpec<'_>) -> Vec<u8> {
    if jpeg_bytes.len() < 2 || jpeg_bytes[0] != 0xFF || jpeg_bytes[1] != 0xD8 {
        return jpeg_bytes.to_vec();
    }

    let tiff = build_tiff_exif(spec);
    let seg_len = (2 + 6 + tiff.len()) as u16;
    let mut out = Vec::with_capacity(jpeg_bytes.len() + 2 + seg_len as usize);
    out.extend_from_slice(&jpeg_bytes[..2]);
    out.extend_from_slice(&[0xFF, 0xE1]);
    out.extend_from_slice(&seg_len.to_be_bytes());
    out.extend_from_slice(b"Exif\0\0");
    out.extend_from_slice(&tiff);
    out.extend_from_slice(&jpeg_bytes[2..]);
    out
}

fn wrap_raw_with_exif(jpeg_bytes: &[u8], spec: &ExifSpec<'_>) -> Vec<u8> {
    let tiff = build_tiff_exif(spec);
    let mut out = Vec::with_capacity(tiff.len() + jpeg_bytes.len());
    out.extend_from_slice(&tiff);
    out.extend_from_slice(jpeg_bytes);
    out
}

fn encode_jpeg_with_exif(img: &RgbImage, quality: u8, spec: &ExifSpec<'_>) -> Result<Vec<u8>, String> {
    let mut raw_jpg = Vec::with_capacity(64_000);
    let mut enc = JpegEncoder::new_with_quality(&mut raw_jpg, quality);
    enc.encode_image(img)
        .map_err(|e| format!("编码示例图片失败: {}", e))?;
    Ok(inject_exif(&raw_jpg, spec))
}

#[inline]
fn lerp_rgb(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

#[inline]
fn to_rgb(c: [f32; 3]) -> Rgb<u8> {
    Rgb([
        c[0].round().clamp(0.0, 255.0) as u8,
        c[1].round().clamp(0.0, 255.0) as u8,
        c[2].round().clamp(0.0, 255.0) as u8,
    ])
}

/// 100% original procedural golden-hour mountain sunset with lake reflection.
fn gen_sunset_mountains(w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::new(w, h);
    let horizon = h as f32 * 0.64;
    let sun_x = w as f32 * 0.63;
    let sun_y = h as f32 * 0.42;

    for y in 0..h {
        let yf = y as f32;
        for x in 0..w {
            let xf = x as f32;
            let sample_y = if yf <= horizon {
                yf
            } else {
                // Rippled mirror below horizon
                let dy = yf - horizon;
                let wave = (dy * 0.35 + (xf * 0.04).sin() * 2.0).sin() * (1.2 + dy * 0.02);
                (horizon - dy * 0.92 + wave).clamp(0.0, horizon)
            };

            let sky_t = (sample_y / horizon).clamp(0.0, 1.0);
            let mut col = if sky_t < 0.55 {
                lerp_rgb([26.0, 32.0, 62.0], [156.0, 74.0, 78.0], sky_t / 0.55)
            } else {
                lerp_rgb([156.0, 74.0, 78.0], [244.0, 178.0, 96.0], (sky_t - 0.55) / 0.45)
            };

            // Radial sun glow
            let dx = xf - sun_x;
            let dy = sample_y - sun_y;
            let dist = (dx * dx + dy * dy).sqrt();
            let glow = (-dist / (w as f32 * 0.22)).exp();
            col = lerp_rgb(col, [255.0, 232.0, 178.0], glow * 0.72);
            if dist < w as f32 * 0.036 {
                let core = 1.0 - (dist / (w as f32 * 0.036));
                col = lerp_rgb(col, [255.0, 250.0, 236.0], core.powf(0.45));
            }

            // Mountain ridges
            let nx = xf / w as f32;
            let ridge1 = horizon - h as f32 * (0.16 + 0.07 * (nx * 4.8).sin() + 0.035 * (nx * 11.3 + 1.0).cos());
            let ridge2 = horizon - h as f32 * (0.10 + 0.055 * (nx * 6.1 + 2.1).sin() + 0.025 * (nx * 15.0).cos());
            let ridge3 = horizon - h as f32 * (0.045 + 0.03 * (nx * 8.4 + 0.7).cos() + 0.015 * (nx * 21.0).sin());

            if sample_y > ridge1 && sample_y <= ridge2 {
                col = lerp_rgb(col, [62.0, 44.0, 68.0], 0.65);
            } else if sample_y > ridge2 && sample_y <= ridge3 {
                col = lerp_rgb(col, [40.0, 29.0, 46.0], 0.82);
            } else if sample_y > ridge3 {
                col = [22.0, 18.0, 28.0];
            }

            if yf > horizon {
                // Darken lake water slightly
                col = [col[0] * 0.76, col[1] * 0.74, col[2] * 0.80];
            }
            img.put_pixel(x, y, to_rgb(col));
        }
    }
    img
}

/// 100% original crisp architectural grid & light shafts (paired sharp vs blurred compare demo).
fn gen_architecture_grid(w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        let v = y as f32 / h as f32;
        for x in 0..w {
            let u = x as f32 / w as f32;
            let mut col = lerp_rgb([28.0, 36.0, 48.0], [198.0, 97.0, 63.0], (u * 0.55 + (1.0 - v) * 0.45).powf(1.4));

            // Perspective lines & crisp lattice
            let gx = ((u * 14.0).fract() - 0.5).abs();
            let gy = ((v * 9.0).fract() - 0.5).abs();
            let diag = (((u * 6.0 - v * 4.0).fract()) - 0.5).abs();

            if gx < 0.025 || gy < 0.028 {
                col = [238.0, 234.0, 226.0];
            } else if diag < 0.016 {
                col = lerp_rgb(col, [250.0, 215.0, 180.0], 0.65);
            }

            // Sharp architectural frame rings at center for zoom focus inspection
            let cx = (x as f32 - w as f32 * 0.5).abs();
            let cy = (y as f32 - h as f32 * 0.5).abs();
            let r = (cx * cx + cy * cy).sqrt();
            if (r - 110.0).abs() < 2.0 || (r - 150.0).abs() < 1.5 || (cx < 1.5 && cy < 70.0) || (cy < 1.5 && cx < 70.0) {
                col = [255.0, 248.0, 240.0];
            }
            img.put_pixel(x, y, to_rgb(col));
        }
    }
    img
}

/// Horizontal motion smear to create a realistic "slightly blurred" companion for CompareView.
fn horizontal_motion_blur(src: &RgbImage, radius: i32) -> RgbImage {
    let (w, h) = src.dimensions();
    let mut out = RgbImage::new(w, h);
    let count = (radius * 2 + 1) as f32;
    for y in 0..h {
        for x in 0..w {
            let mut sr = 0.0f32;
            let mut sg = 0.0f32;
            let mut sb = 0.0f32;
            for dx in -radius..=radius {
                let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as u32;
                let p = src.get_pixel(sx, y).0;
                sr += p[0] as f32;
                sg += p[1] as f32;
                sb += p[2] as f32;
            }
            out.put_pixel(
                x,
                y,
                Rgb([
                    (sr / count) as u8,
                    (sg / count) as u8,
                    (sb / count) as u8,
                ]),
            );
        }
    }
    out
}

/// 100% original portrait composition with studio rim light & soft bokeh.
fn gen_portrait_studio(w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::new(w, h);
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.40;
    let bokehs: &[(f32, f32, f32, [f32; 3])] = &[
        (0.18, 0.20, 48.0, [240.0, 148.0, 92.0]),
        (0.84, 0.25, 62.0, [198.0, 97.0, 63.0]),
        (0.75, 0.78, 56.0, [245.0, 188.0, 112.0]),
        (0.22, 0.72, 42.0, [130.0, 165.0, 215.0]),
    ];

    for y in 0..h {
        let yf = y as f32;
        for x in 0..w {
            let xf = x as f32;
            let dx = xf - cx;
            let dy = yf - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let halo = (-dist / (w as f32 * 0.48)).exp();
            let mut col = lerp_rgb([24.0, 24.0, 28.0], [116.0, 68.0, 52.0], halo);

            for &(bx, by, br, bc) in bokehs {
                let d = ((xf - bx * w as f32).powi(2) + (yf - by * h as f32).powi(2)).sqrt();
                if d < br {
                    let edge = ((d / br).powf(3.0) * 0.35 + 0.15).min(0.45);
                    col = lerp_rgb(col, bc, edge);
                }
            }

            // Stylized minimalist silhouette bust (zero likeness / zero copyright)
            let head_r = w as f32 * 0.16;
            let head_d = ((xf - cx).powi(2) + (yf - h as f32 * 0.38).powi(2)).sqrt();
            let shoulder_d = (((xf - cx) / (w as f32 * 0.34)).powi(2)
                + ((yf - h as f32 * 0.92) / (h as f32 * 0.36)).powi(2))
            .sqrt();

            if head_d < head_r || shoulder_d < 1.0 {
                // Warm rim edge highlight on top-right
                let rim = if head_d < head_r && head_d > head_r - 5.0 && xf > cx - 20.0 {
                    0.85
                } else {
                    0.0
                };
                col = lerp_rgb([20.0, 19.0, 22.0], [238.0, 162.0, 110.0], rim);
            }
            img.put_pixel(x, y, to_rgb(col));
        }
    }
    img
}

/// 100% original night neon bokeh orbs (embedded inside pure .DNG RAW sample).
fn gen_night_bokeh(w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::new(w, h);
    let orbs: &[(f32, f32, f32, [f32; 3])] = &[
        (0.22, 0.34, 92.0, [56.0, 189.0, 248.0]),
        (0.38, 0.48, 128.0, [244.0, 114.0, 182.0]),
        (0.55, 0.30, 82.0, [251.0, 191.0, 36.0]),
        (0.68, 0.56, 140.0, [167.0, 139.0, 250.0]),
        (0.80, 0.36, 95.0, [52.0, 211.0, 153.0]),
        (0.46, 0.68, 76.0, [249.0, 115.0, 22.0]),
        (0.16, 0.64, 65.0, [96.0, 165.0, 250.0]),
        (0.88, 0.68, 70.0, [251.0, 113.0, 133.0]),
    ];
    for y in 0..h {
        let yf = y as f32;
        let v = yf / h as f32;
        for x in 0..w {
            let xf = x as f32;
            let mut col = lerp_rgb([10.0, 13.0, 24.0], [20.0, 16.0, 34.0], v);
            for &(ox, oy, orad, oc) in orbs {
                let d = ((xf - ox * w as f32).powi(2) + (yf - oy * h as f32).powi(2)).sqrt();
                if d < orad {
                    let ring = (d / orad).powf(2.4);
                    let intensity = 0.25 + 0.55 * ring;
                    col = [
                        (col[0] + oc[0] * intensity * 0.55).min(255.0),
                        (col[1] + oc[1] * intensity * 0.55).min(255.0),
                        (col[2] + oc[2] * intensity * 0.55).min(255.0),
                    ];
                }
            }
            // Subtle deterministic starfield & natural sensor micro-texture
            let hash = (x.wrapping_mul(73856093)) ^ (y.wrapping_mul(19349663));
            if hash % 311 == 0 && yf < h as f32 * 0.72 {
                col = [235.0, 240.0, 255.0];
            } else {
                let dither = ((hash & 7) as f32) - 3.5;
                col = [col[0] + dither, col[1] + dither, col[2] + dither];
            }
            img.put_pixel(x, y, to_rgb(col));
        }
    }
    img
}

/// 100% original studio color calibration reference card (awesome multi-peak histogram).
fn gen_color_chart(w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::new(w, h);
    let palette: [[f32; 3]; 18] = [
        [115.0, 82.0, 68.0],
        [194.0, 150.0, 130.0],
        [98.0, 122.0, 157.0],
        [87.0, 108.0, 67.0],
        [133.0, 128.0, 177.0],
        [103.0, 189.0, 170.0],
        [214.0, 126.0, 44.0],
        [80.0, 91.0, 166.0],
        [193.0, 90.0, 99.0],
        [94.0, 60.0, 108.0],
        [157.0, 188.0, 64.0],
        [224.0, 163.0, 46.0],
        [56.0, 61.0, 150.0],
        [70.0, 148.0, 73.0],
        [175.0, 54.0, 60.0],
        [231.0, 199.0, 31.0],
        [187.0, 86.0, 149.0],
        [8.0, 133.0, 161.0],
    ];

    let cols = 6u32;
    let rows = 4u32;
    let pad_x = 96u32;
    let pad_y = 76u32;
    let gap = 18u32;
    let cell_w = (w - pad_x * 2 - gap * (cols - 1)) / cols;
    let cell_h = (h - pad_y * 2 - gap * (rows - 1)) / rows;

    for y in 0..h {
        for x in 0..w {
            let mut col = [26.0f32, 26.0, 26.0];
            if x >= pad_x && y >= pad_y {
                let rx = x - pad_x;
                let ry = y - pad_y;
                let cx = rx / (cell_w + gap);
                let cy = ry / (cell_h + gap);
                let ix = rx % (cell_w + gap);
                let iy = ry % (cell_h + gap);
                if cx < cols && cy < rows && ix < cell_w && iy < cell_h {
                    if cy < 3 {
                        col = palette[(cy * cols + cx) as usize];
                    } else {
                        let g = 240.0 - (cx as f32) * 38.0;
                        col = [g, g, g];
                    }
                }
            }
            img.put_pixel(x, y, to_rgb(col));
        }
    }
    img
}

/// Ensures built-in copyright-free tutorial sample assets exist under `app_data_dir()/tutorial_samples`
/// and returns that folder path.
pub fn ensure_samples_in_dir(dir: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| format!("创建教程示例目录失败: {}", e))?;

    let spec_landscape = ExifSpec {
        make: "ImageSelect Lab",
        model: "Demo Camera M1",
        lens: "Demo Prime 35mm F1.8",
        focal_mm: 35,
        fnumber_x10: 40,
        shutter_den: 250,
        iso: 100,
        date_str: "2026:12:01 17:32:10",
    };

    // 1. JPG + ARW paired sample
    let jpg1 = dir.join("01_金色山峦_成对示例.JPG");
    let arw1 = dir.join("01_金色山峦_成对示例.ARW");
    if !jpg1.exists() || !arw1.exists() {
        let sunset = gen_sunset_mountains(1200, 800);
        let bytes = encode_jpeg_with_exif(&sunset, 90, &spec_landscape)?;
        if !jpg1.exists() {
            fs::write(&jpg1, &bytes).map_err(|e| e.to_string())?;
        }
        if !arw1.exists() {
            // Outer TIFF IFD0 + ExifIFD header + valid >32KB embedded JPEG for RAW pairing & EXIF demonstration
            let raw_buf = wrap_raw_with_exif(&bytes, &spec_landscape);
            fs::write(&arw1, &raw_buf).map_err(|e| e.to_string())?;
        }
    }

    // 2 & 3. Sharp vs motion-blurred architectural pair for CompareView
    let jpg2 = dir.join("02_建筑网格_清晰对焦.JPG");
    let jpg3 = dir.join("03_建筑网格_手抖对比.JPG");
    if !jpg2.exists() || !jpg3.exists() {
        let arch = gen_architecture_grid(1200, 800);
        if !jpg2.exists() {
            let b2 = encode_jpeg_with_exif(
                &arch,
                92,
                &ExifSpec {
                    make: "ImageSelect Lab",
                    model: "Demo Camera M1",
                    lens: "Demo Planar 50mm F2",
                    focal_mm: 50,
                    fnumber_x10: 56,
                    shutter_den: 1000,
                    iso: 100,
                    date_str: "2026:12:01 15:10:05",
                },
            )?;
            fs::write(&jpg2, b2).map_err(|e| e.to_string())?;
        }
        if !jpg3.exists() {
            let blurred = horizontal_motion_blur(&arch, 8);
            let b3 = encode_jpeg_with_exif(
                &blurred,
                88,
                &ExifSpec {
                    make: "ImageSelect Lab",
                    model: "Demo Camera M1",
                    lens: "Demo Planar 50mm F2",
                    focal_mm: 50,
                    fnumber_x10: 56,
                    shutter_den: 15,
                    iso: 400,
                    date_str: "2026:12:01 15:10:12",
                },
            )?;
            fs::write(&jpg3, b3).map_err(|e| e.to_string())?;
        }
    }

    // 4. Vertical portrait lighting study
    let jpg4 = dir.join("04_暖光光影_竖构图.JPG");
    if !jpg4.exists() {
        let portrait = gen_portrait_studio(800, 1200);
        let b4 = encode_jpeg_with_exif(
            &portrait,
            90,
            &ExifSpec {
                make: "ImageSelect Lab",
                model: "Demo Camera M1",
                lens: "Demo Portrait 85mm F1.4",
                focal_mm: 85,
                fnumber_x10: 18,
                shutter_den: 320,
                iso: 200,
                date_str: "2026:12:01 16:40:22",
            },
        )?;
        fs::write(&jpg4, b4).map_err(|e| e.to_string())?;
    }

    // 5. Pure RAW (.DNG) sample with outer TIFF EXIF header + >32KB embedded JPEG
    let dng5 = dir.join("05_夜景光斑_纯RAW.DNG");
    if !dng5.exists() {
        let bokeh = gen_night_bokeh(1200, 800);
        let spec_dng = ExifSpec {
            make: "ImageSelect Lab",
            model: "Demo Camera M1",
            lens: "Demo Wide 24mm F1.4",
            focal_mm: 24,
            fnumber_x10: 14,
            shutter_den: 60,
            iso: 1600,
            date_str: "2026:12:01 20:05:41",
        };
        let b5 = encode_jpeg_with_exif(&bokeh, 92, &spec_dng)?;
        let dng_buf = wrap_raw_with_exif(&b5, &spec_dng);
        fs::write(&dng5, dng_buf).map_err(|e| e.to_string())?;
    }

    // 6. Standard color calibration reference card
    let jpg6 = dir.join("06_标准色彩校准卡.JPG");
    if !jpg6.exists() {
        let chart = gen_color_chart(1200, 800);
        let b6 = encode_jpeg_with_exif(
            &chart,
            92,
            &ExifSpec {
                make: "ImageSelect Lab",
                model: "Demo Camera M1",
                lens: "Demo Macro 50mm F2.8",
                focal_mm: 50,
                fnumber_x10: 80,
                shutter_den: 125,
                iso: 100,
                date_str: "2026:12:01 11:00:00",
            },
        )?;
        fs::write(&jpg6, b6).map_err(|e| e.to_string())?;
    }

    Ok(dir.to_path_buf())
}

pub fn ensure_tutorial_samples_sync(app: &AppHandle) -> Result<String, String> {
    let base = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("获取应用数据目录失败: {}", e))?;
    let sample_dir = base.join("tutorial_samples");
    ensure_samples_in_dir(&sample_dir)?;
    Ok(sample_dir.to_string_lossy().to_string())
}
