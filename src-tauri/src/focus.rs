use image::imageops::FilterType;
use serde::Serialize;
use std::fs::File;
use std::io::{BufReader, Read};
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::sync::OnceLock;

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct FocusPointBox {
    /// Normalized 0.0..1.0 coordinates in *displayed/oriented* image space
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub kind: String, // "af_point" | "face" | "subject"
    pub in_focus: bool,
}

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct FocusOverlayData {
    pub source: Option<String>,
    pub af_area_mode: Option<String>,
    pub boxes: Vec<FocusPointBox>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Endian {
    Little,
    Big,
}

fn u16_at(buf: &[u8], off: usize, e: Endian) -> Option<u16> {
    let b: [u8; 2] = buf.get(off..off + 2)?.try_into().ok()?;
    Some(match e {
        Endian::Little => u16::from_le_bytes(b),
        Endian::Big => u16::from_be_bytes(b),
    })
}

fn i16_at(buf: &[u8], off: usize, e: Endian) -> Option<i16> {
    Some(u16_at(buf, off, e)? as i16)
}

fn u32_at(buf: &[u8], off: usize, e: Endian) -> Option<u32> {
    let b: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(match e {
        Endian::Little => u32::from_le_bytes(b),
        Endian::Big => u32::from_be_bytes(b),
    })
}

fn type_unit_size(ft: u16) -> usize {
    match ft {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 => 8,
        _ => 0,
    }
}

struct IfdEntry<'a> {
    tag: u16,
    field_type: u16,
    count: usize,
    raw_value: [u8; 4],
    data: Option<&'a [u8]>,
}

fn parse_ifd<'a>(
    base: &'a [u8],
    ifd_offset: usize,
    e: Endian,
) -> Option<(Vec<IfdEntry<'a>>, usize)> {
    let count = u16_at(base, ifd_offset, e)? as usize;
    if count == 0 || count > 512 {
        return None;
    }
    let entries_start = ifd_offset + 2;
    let entries_end = entries_start.checked_add(count * 12)?;
    if entries_end + 4 > base.len() {
        return None;
    }

    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = entries_start + i * 12;
        let tag = u16_at(base, off, e)?;
        let field_type = u16_at(base, off + 2, e)?;
        let cnt = u32_at(base, off + 4, e)? as usize;
        if cnt > 65_536 {
            continue;
        }
        let mut raw_value = [0u8; 4];
        raw_value.copy_from_slice(&base[off + 8..off + 12]);

        let unit = type_unit_size(field_type);
        let total = unit.saturating_mul(cnt);
        let data = if total == 0 {
            None
        } else if total <= 4 {
            base.get(off + 8..off + 8 + total)
        } else {
            let ptr = u32_at(base, off + 8, e)? as usize;
            base.get(ptr..ptr.saturating_add(total))
        };

        out.push(IfdEntry {
            tag,
            field_type,
            count: cnt,
            raw_value,
            data,
        });
    }

    let next_ifd = u32_at(base, entries_end, e)? as usize;
    Some((out, next_ifd))
}

fn read_u16_vec(data: &[u8], count: usize, e: Endian) -> Vec<u16> {
    let n = count.min(data.len() / 2);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        if let Some(v) = u16_at(data, i * 2, e) {
            out.push(v);
        }
    }
    out
}

fn read_i16_vec(data: &[u8], count: usize, e: Endian) -> Vec<i16> {
    let n = count.min(data.len() / 2);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        if let Some(v) = i16_at(data, i * 2, e) {
            out.push(v);
        }
    }
    out
}

fn find_entry_u32(entry: &IfdEntry<'_>, e: Endian) -> Option<usize> {
    if (entry.field_type == 4 || entry.field_type == 13) && entry.count >= 1 {
        u32_at(&entry.raw_value, 0, e).map(|v| v as usize)
    } else if entry.field_type == 3 && entry.count >= 1 {
        u16_at(&entry.raw_value, 0, e).map(|v| v as usize)
    } else {
        None
    }
}

/// Transforms an unoriented normalized rect `[x, y, w, h]` into oriented image coordinates.
pub fn orient_norm_rect(x: f32, y: f32, w: f32, h: f32, orientation: u32) -> (f32, f32, f32, f32) {
    let x = x.clamp(0.0, 1.0);
    let y = y.clamp(0.0, 1.0);
    let w = w.clamp(0.0, 1.0 - x);
    let h = h.clamp(0.0, 1.0 - y);

    let (nx, ny, nw, nh) = match orientation {
        2 => (1.0 - x - w, y, w, h),
        3 => (1.0 - x - w, 1.0 - y - h, w, h),
        4 => (x, 1.0 - y - h, w, h),
        5 => (y, x, h, w),
        6 => (1.0 - y - h, x, h, w),
        7 => (1.0 - y - h, 1.0 - x - w, h, w),
        8 => (y, 1.0 - x - w, h, w),
        _ => (x, y, w, h),
    };
    let nx = nx.clamp(0.0, 1.0);
    let ny = ny.clamp(0.0, 1.0);
    (nx, ny, nw.clamp(0.005, 1.0 - nx), nh.clamp(0.005, 1.0 - ny))
}

fn make_centered_box(
    cx: f32,
    cy: f32,
    bw: f32,
    bh: f32,
    kind: &str,
    in_focus: bool,
    orientation: u32,
) -> FocusPointBox {
    let rx = (cx - bw * 0.5).clamp(0.0, 1.0 - bw.min(1.0));
    let ry = (cy - bh * 0.5).clamp(0.0, 1.0 - bh.min(1.0));
    let (x, y, w, h) = orient_norm_rect(rx, ry, bw, bh, orientation);
    FocusPointBox {
        x,
        y,
        w,
        h,
        kind: kind.to_string(),
        in_focus,
    }
}

fn find_jpeg_exif_tiff(data: &[u8]) -> Option<&[u8]> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return None;
    }
    let mut i = 2usize;
    while i + 4 <= data.len() {
        if data[i] != 0xFF {
            break;
        }
        while i < data.len() && data[i] == 0xFF {
            i += 1;
        }
        if i >= data.len() {
            break;
        }
        let marker = data[i];
        i += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        if i + 2 > data.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([data[i], data[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > data.len() {
            break;
        }
        let payload = &data[i + 2..i + seg_len];
        if marker == 0xE1 && payload.starts_with(b"Exif\0\0") {
            return Some(&payload[6..]);
        }
        i += seg_len;
    }
    None
}

fn tiff_header(tiff: &[u8]) -> Option<(Endian, usize)> {
    if tiff.len() < 8 {
        return None;
    }
    let e = match &tiff[0..4] {
        b"II*\0" | b"IIU\0" => Endian::Little,
        b"MM\0*" => Endian::Big,
        _ => return None,
    };
    let ifd0_off = u32_at(tiff, 4, e)? as usize;
    Some((e, ifd0_off))
}

fn read_ascii_entry(entry: &IfdEntry<'_>) -> Option<String> {
    let slice = entry.data?;
    let s = String::from_utf8_lossy(slice)
        .trim_end_matches('\0')
        .trim()
        .to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn is_bit_set(words: &[u16], bit: usize) -> bool {
    let word_idx = bit / 16;
    let bit_idx = bit % 16;
    words
        .get(word_idx)
        .map(|&w| (w & (1u16 << bit_idx)) != 0)
        .unwrap_or(false)
}

fn parse_canon_af_info(
    vals: &[i16],
    orientation: u32,
    tag_name: &str,
) -> Option<FocusOverlayData> {
    if vals.len() < 12 {
        return None;
    }
    let af_area_mode = vals[1];
    let num_pts = usize::try_from(vals[2]).ok()?;
    let valid_pts = usize::try_from(vals[3]).ok()?;
    if num_pts == 0 || num_pts > 512 {
        return None;
    }
    let af_w = if vals[6] > 0 { vals[6] } else { vals[4] };
    let af_h = if vals[7] > 0 { vals[7] } else { vals[5] };
    if af_w <= 0 || af_h <= 0 {
        return None;
    }

    let widths_start = 8usize;
    let heights_start = widths_start + num_pts;
    let xpos_start = heights_start + num_pts;
    let ypos_start = xpos_start + num_pts;
    let in_focus_start = ypos_start + num_pts;
    if in_focus_start > vals.len() {
        return None;
    }

    let bit_words = (num_pts + 15) / 16;
    let in_focus_words: Vec<u16> = vals
        .get(in_focus_start..in_focus_start + bit_words)
        .unwrap_or(&[])
        .iter()
        .map(|&v| v as u16)
        .collect();
    let sel_start = in_focus_start + bit_words;
    let selected_words: Vec<u16> = vals
        .get(sel_start..sel_start + bit_words)
        .unwrap_or(&[])
        .iter()
        .map(|&v| v as u16)
        .collect();

    let fw = af_w as f32;
    let fh = af_h as f32;
    let count = valid_pts.min(num_pts);

    let mut focus_boxes = Vec::new();
    let mut selected_boxes = Vec::new();
    for idx in 0..count {
        let in_focus = is_bit_set(&in_focus_words, idx);
        let selected = is_bit_set(&selected_words, idx);
        if !in_focus && !selected {
            continue;
        }
        let cx = (0.5 + (vals[xpos_start + idx] as f32) / fw).clamp(0.02, 0.98);
        let cy = (0.5 - (vals[ypos_start + idx] as f32) / fh).clamp(0.02, 0.98);
        let bw = ((vals[widths_start + idx].abs() as f32) / fw).clamp(0.016, 0.45);
        let bh = ((vals[heights_start + idx].abs() as f32) / fh).clamp(0.016, 0.45);
        let b = make_centered_box(cx, cy, bw, bh, "af_point", in_focus, orientation);
        if in_focus {
            focus_boxes.push(b);
        } else {
            selected_boxes.push(b);
        }
    }

    let boxes = if !focus_boxes.is_empty() {
        focus_boxes
    } else {
        selected_boxes
    };
    if boxes.is_empty() {
        return None;
    }
    Some(FocusOverlayData {
        source: Some(format!("Canon {}", tag_name)),
        af_area_mode: Some(format!("Canon AF Mode #{}", af_area_mode)),
        boxes,
    })
}

fn parse_sony_makernote(
    tiff_base: &[u8],
    mn: &[u8],
    e: Endian,
    orientation: u32,
) -> Option<FocusOverlayData> {
    let ifd_rel = if mn.starts_with(b"SONY DSC \0\0\0") || mn.starts_with(b"SONY CAM \0\0\0") {
        12
    } else {
        0
    };
    // Sony offsets are usually relative to the outer TIFF base; fall back to mn-local if outside.
    let mn_offset_in_tiff = (mn.as_ptr() as usize).saturating_sub(tiff_base.as_ptr() as usize);
    let in_parent = mn.as_ptr() as usize >= tiff_base.as_ptr() as usize
        && mn_offset_in_tiff + mn.len() <= tiff_base.len();

    let (entries, _) = if in_parent {
        parse_ifd(tiff_base, mn_offset_in_tiff + ifd_rel, e)
            .or_else(|| parse_ifd(mn, ifd_rel, e))?
    } else {
        parse_ifd(mn, ifd_rel, e)?
    };

    for tag_id in [0x2027u16, 0x204au16] {
        if let Some(ent) = entries.iter().find(|x| x.tag == tag_id) {
            if let Some(bytes) = ent.data {
                let vals = read_u16_vec(bytes, ent.count, e);
                if vals.len() >= 4 && vals[0] > 0 && vals[1] > 0 {
                    let iw = vals[0] as f32;
                    let ih = vals[1] as f32;
                    let fx = vals[2] as f32;
                    let fy = vals[3] as f32;
                    if fx <= iw && fy <= ih {
                        let cx = (fx / iw).clamp(0.01, 0.99);
                        let cy = (fy / ih).clamp(0.01, 0.99);
                        let bw = 0.042;
                        let bh = (bw * (iw / ih)).clamp(0.025, 0.09);
                        let b = make_centered_box(cx, cy, bw, bh, "af_point", true, orientation);
                        return Some(FocusOverlayData {
                            source: Some("Sony MakerNotes".to_string()),
                            af_area_mode: Some(if tag_id == 0x204a {
                                "FocusLocation2".to_string()
                            } else {
                                "FocusLocation".to_string()
                            }),
                            boxes: vec![b],
                        });
                    }
                }
            }
        }
    }
    None
}

fn parse_canon_makernote(
    tiff_base: &[u8],
    mn: &[u8],
    e: Endian,
    orientation: u32,
) -> Option<FocusOverlayData> {
    let mn_offset = (mn.as_ptr() as usize).saturating_sub(tiff_base.as_ptr() as usize);
    let in_parent =
        mn.as_ptr() as usize >= tiff_base.as_ptr() as usize && mn_offset + mn.len() <= tiff_base.len();

    let (entries, _) = if in_parent {
        parse_ifd(tiff_base, mn_offset, e).or_else(|| parse_ifd(mn, 0, e))?
    } else {
        parse_ifd(mn, 0, e)?
    };

    for (tag_id, tag_label) in [(0x0026u16, "AFInfo2"), (0x003cu16, "AFInfo3")] {
        if let Some(ent) = entries.iter().find(|x| x.tag == tag_id) {
            if let Some(bytes) = ent.data {
                let vals = read_i16_vec(bytes, ent.count, e);
                if let Some(res) = parse_canon_af_info(&vals, orientation, tag_label) {
                    return Some(res);
                }
            }
        }
    }
    None
}

fn parse_fujifilm_makernote(
    mn: &[u8],
    raw_dims: Option<(u32, u32)>,
    orientation: u32,
) -> Option<FocusOverlayData> {
    if !mn.starts_with(b"FUJIFILM") || mn.len() < 16 {
        return None;
    }
    let ifd_off = u32_at(mn, 8, Endian::Little)? as usize;
    let (entries, _) = parse_ifd(mn, ifd_off, Endian::Little)?;
    let ent = entries.iter().find(|x| x.tag == 0x1023)?;
    let bytes = ent.data?;
    let vals = read_u16_vec(bytes, ent.count, Endian::Little);
    if vals.len() < 2 {
        return None;
    }
    let (rw, rh) = raw_dims?;
    if rw == 0 || rh == 0 {
        return None;
    }
    let fx = vals[0] as f32;
    let fy = vals[1] as f32;
    if fx > rw as f32 || fy > rh as f32 {
        return None;
    }
    let cx = (fx / rw as f32).clamp(0.01, 0.99);
    let cy = (fy / rh as f32).clamp(0.01, 0.99);
    let bw = 0.045;
    let bh = (bw * (rw as f32 / rh as f32)).clamp(0.025, 0.09);
    let b = make_centered_box(cx, cy, bw, bh, "af_point", true, orientation);
    Some(FocusOverlayData {
        source: Some("Fujifilm MakerNotes".to_string()),
        af_area_mode: Some("FocusPixel".to_string()),
        boxes: vec![b],
    })
}

fn parse_panasonic_makernote(
    tiff_base: &[u8],
    mn: &[u8],
    e: Endian,
    orientation: u32,
    raw_dims: Option<(u32, u32)>,
) -> Option<FocusOverlayData> {
    if !mn.starts_with(b"Panasonic\0\0\0") || mn.len() < 16 {
        return None;
    }
    let mn_offset = (mn.as_ptr() as usize).saturating_sub(tiff_base.as_ptr() as usize);
    let in_parent =
        mn.as_ptr() as usize >= tiff_base.as_ptr() as usize && mn_offset + mn.len() <= tiff_base.len();

    let (entries, _) = if in_parent {
        parse_ifd(tiff_base, mn_offset + 12, e).or_else(|| parse_ifd(mn, 12, e))?
    } else {
        parse_ifd(mn, 12, e)?
    };
    let ent = entries.iter().find(|x| x.tag == 0x004d)?;
    let bytes = ent.data?;
    if bytes.len() < 16 {
        return None;
    }
    let nx = u32_at(bytes, 0, e)? as f32;
    let dx = u32_at(bytes, 4, e)? as f32;
    let ny = u32_at(bytes, 8, e)? as f32;
    let dy = u32_at(bytes, 12, e)? as f32;
    if dx <= 0.0 || dy <= 0.0 {
        return None;
    }
    let cx = nx / dx;
    let cy = ny / dy;
    if !(0.0..=1.0).contains(&cx) || !(0.0..=1.0).contains(&cy) {
        return None;
    }
    let aspect = raw_dims
        .filter(|(w, h)| *w > 0 && *h > 0)
        .map(|(w, h)| w as f32 / h as f32)
        .unwrap_or(1.5);
    let bw = 0.045;
    let bh = (bw * aspect).clamp(0.025, 0.09);
    let b = make_centered_box(cx, cy, bw, bh, "af_point", true, orientation);
    Some(FocusOverlayData {
        source: Some("Panasonic MakerNotes".to_string()),
        af_area_mode: Some("AFPointPosition".to_string()),
        boxes: vec![b],
    })
}

/// Parses MakerNotes from a standard TIFF container (TIFF-RAW or EXIF APP1 payload).
fn parse_focus_from_tiff(
    tiff: &[u8],
    display_orientation_override: Option<u32>,
    raw_dims_hint: Option<(u32, u32)>,
) -> Option<FocusOverlayData> {
    let (e, ifd0_off) = tiff_header(tiff)?;
    let (ifd0, _) = parse_ifd(tiff, ifd0_off, e)?;

    let make = ifd0
        .iter()
        .find(|x| x.tag == 0x010f)
        .and_then(read_ascii_entry)
        .unwrap_or_default()
        .to_uppercase();
    let tiff_orient = ifd0
        .iter()
        .find(|x| x.tag == 0x0112)
        .and_then(|x| find_entry_u32(x, e))
        .unwrap_or(1) as u32;
    let orientation = display_orientation_override.unwrap_or(tiff_orient);

    let exif_ifd_off = ifd0
        .iter()
        .find(|x| x.tag == 0x8769)
        .and_then(|x| find_entry_u32(x, e))?;
    let (exif_entries, _) = parse_ifd(tiff, exif_ifd_off, e)?;

    let exif_dims = (
        exif_entries
            .iter()
            .find(|x| x.tag == 0xa002)
            .and_then(|x| find_entry_u32(x, e))
            .map(|v| v as u32),
        exif_entries
            .iter()
            .find(|x| x.tag == 0xa003)
            .and_then(|x| find_entry_u32(x, e))
            .map(|v| v as u32),
    );
    let dims = match exif_dims {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some((w, h)),
        _ => raw_dims_hint,
    };

    if let Some(mn_entry) = exif_entries.iter().find(|x| x.tag == 0x927c) {
        if let Some(mn) = mn_entry.data {
            if make.contains("SONY") || mn.starts_with(b"SONY ") {
                if let Some(res) = parse_sony_makernote(tiff, mn, e, orientation) {
                    return Some(res);
                }
            }
            if make.contains("CANON") {
                if let Some(res) = parse_canon_makernote(tiff, mn, e, orientation) {
                    return Some(res);
                }
            }
            if make.contains("FUJIFILM") || mn.starts_with(b"FUJIFILM") {
                if let Some(res) = parse_fujifilm_makernote(mn, dims, orientation) {
                    return Some(res);
                }
            }
            if make.contains("PANASONIC") || make.contains("LEICA") || mn.starts_with(b"Panasonic") {
                if let Some(res) = parse_panasonic_makernote(tiff, mn, e, orientation, dims) {
                    return Some(res);
                }
            }
        }
    }

    // Fallback inside ExifIFD: Standard EXIF SubjectArea (0x9214) or SubjectLocation (0xa214)
    if let Some((w, h)) = dims {
        if w > 0 && h > 0 {
            for tag_id in [0x9214u16, 0xa214u16] {
                if let Some(ent) = exif_entries.iter().find(|x| x.tag == tag_id) {
                    if let Some(bytes) = ent.data {
                        let vals = read_u16_vec(bytes, ent.count, e);
                        if let Some(b) = subject_area_to_box(&vals, w, h, orientation) {
                            return Some(FocusOverlayData {
                                source: Some("EXIF SubjectArea".to_string()),
                                af_area_mode: None,
                                boxes: vec![b],
                            });
                        }
                    }
                }
            }
        }
    }

    None
}

fn subject_area_to_box(
    vals: &[u16],
    raw_w: u32,
    raw_h: u32,
    orientation: u32,
) -> Option<FocusPointBox> {
    if raw_w == 0 || raw_h == 0 || vals.len() < 2 {
        return None;
    }
    let fw = raw_w as f32;
    let fh = raw_h as f32;
    let cx = (vals[0] as f32 / fw).clamp(0.0, 1.0);
    let cy = (vals[1] as f32 / fh).clamp(0.0, 1.0);
    let (bw, bh) = if vals.len() >= 4 {
        (
            (vals[2] as f32 / fw).clamp(0.018, 0.9),
            (vals[3] as f32 / fh).clamp(0.018, 0.9),
        )
    } else if vals.len() == 3 {
        let d = vals[2] as f32;
        ((d / fw).clamp(0.018, 0.9), (d / fh).clamp(0.018, 0.9))
    } else {
        (0.045, (0.045 * (fw / fh)).clamp(0.025, 0.09))
    };
    Some(make_centered_box(cx, cy, bw, bh, "subject", true, orientation))
}

/// Scans ISO-BMFF boxes (Canon CR3) looking for `CMT1` (IFD0) and `CMT3` (Canon MakerNote IFD).
fn parse_cr3_focus(data: &[u8], display_orientation_override: Option<u32>) -> Option<FocusOverlayData> {
    let mut cmt1: Option<&[u8]> = None;
    let mut cmt3: Option<&[u8]> = None;
    scan_iso_boxes(data, 0, &mut cmt1, &mut cmt3);

    let cmt3_bytes = cmt3?;
    let mut orient = display_orientation_override.unwrap_or(1);
    if display_orientation_override.is_none() {
        if let Some(c1) = cmt1 {
            if let Some((e1, off1)) = tiff_header(c1) {
                if let Some((ifd0, _)) = parse_ifd(c1, off1, e1) {
                    if let Some(o) = ifd0
                        .iter()
                        .find(|x| x.tag == 0x0112)
                        .and_then(|x| find_entry_u32(x, e1))
                    {
                        orient = o as u32;
                    }
                }
            }
        }
    }

    // CMT3 wraps MakerNotes starting directly at TIFF header OR raw IFD0
    let (entries, e3) = if let Some((e3, off3)) = tiff_header(cmt3_bytes) {
        (parse_ifd(cmt3_bytes, off3, e3)?.0, e3)
    } else {
        (parse_ifd(cmt3_bytes, 0, Endian::Little)?.0, Endian::Little)
    };
    for (tag_id, tag_label) in [(0x0026u16, "AFInfo2"), (0x003cu16, "AFInfo3")] {
        if let Some(ent) = entries.iter().find(|x| x.tag == tag_id) {
            if let Some(bytes) = ent.data {
                let vals = read_i16_vec(bytes, ent.count, e3);
                if let Some(res) = parse_canon_af_info(&vals, orient, tag_label) {
                    return Some(res);
                }
            }
        }
    }
    None
}

fn scan_iso_boxes<'a>(
    buf: &'a [u8],
    depth: usize,
    cmt1: &mut Option<&'a [u8]>,
    cmt3: &mut Option<&'a [u8]>,
) {
    if depth > 4 {
        return;
    }
    let mut off = 0usize;
    while off + 8 <= buf.len() {
        let size32 = u32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]) as usize;
        let btype = &buf[off + 4..off + 8];
        let (hdr, box_size) = if size32 == 1 {
            if off + 16 > buf.len() {
                break;
            }
            let s64 = u64::from_be_bytes(buf[off + 8..off + 16].try_into().unwrap()) as usize;
            (16usize, s64)
        } else if size32 == 0 {
            (8usize, buf.len() - off)
        } else {
            (8usize, size32)
        };
        if box_size < hdr || off + box_size > buf.len() {
            break;
        }
        let payload = &buf[off + hdr..off + box_size];
        if btype == b"CMT1" {
            *cmt1 = Some(payload);
        } else if btype == b"CMT3" {
            *cmt3 = Some(payload);
        } else if btype == b"moov" || btype == b"trak" {
            scan_iso_boxes(payload, depth + 1, cmt1, cmt3);
        } else if btype == b"uuid" && payload.len() > 16 {
            // Canon CR3 metadata UUID container holds CMT1..CMT4 right after 16-byte UUID
            scan_iso_boxes(&payload[16..], depth + 1, cmt1, cmt3);
        }
        off += box_size;
    }
}

fn parse_raf_focus(data: &[u8], display_orientation_override: Option<u32>) -> Option<FocusOverlayData> {
    if !data.starts_with(b"FUJIFILMCCD-RAW ") || data.len() < 92 {
        return None;
    }
    let jpg_off = u32::from_be_bytes([data[84], data[85], data[86], data[87]]) as usize;
    let jpg_len = u32::from_be_bytes([data[88], data[89], data[90], data[91]]) as usize;
    let jpg_slice = data.get(jpg_off..jpg_off.saturating_add(jpg_len))?;
    let dims = image::load_from_memory_with_format(jpg_slice, image::ImageFormat::Jpeg)
        .ok()
        .map(|im| (im.width(), im.height()));
    let tiff = find_jpeg_exif_tiff(jpg_slice)?;
    parse_focus_from_tiff(tiff, display_orientation_override, dims)
}

fn read_header_or_file(path: &Path) -> Option<Vec<u8>> {
    let f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len() as usize;
    // MakerNotes / APP1 / CR3 CMT boxes / RAF embedded JPEG reside near the start;
    // cap read at 24 MB to handle large RAF/CR3/TIFF headers cleanly without buffering huge raw sensors unnecessarily.
    let cap = len.min(24 * 1024 * 1024);
    let mut reader = BufReader::new(f);
    let mut buf = vec![0u8; cap];
    let n = reader.read(&mut buf).ok()?;
    buf.truncate(n);
    Some(buf)
}

fn detect_display_orientation(path: &Path) -> Option<u32> {
    let f = File::open(path).ok()?;
    let mut r = BufReader::new(f);
    let ex = exif::Reader::new().read_from_container(&mut r).ok()?;
    ex.get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
}

fn parse_single_file_native(
    path: &Path,
    display_orientation_override: Option<u32>,
) -> Option<FocusOverlayData> {
    let buf = read_header_or_file(path)?;
    if buf.starts_with(b"FUJIFILMCCD-RAW ") {
        if let Some(res) = parse_raf_focus(&buf, display_orientation_override) {
            return Some(res);
        }
    }
    if buf.len() >= 12 && &buf[4..8] == b"ftyp" {
        if let Some(res) = parse_cr3_focus(&buf, display_orientation_override) {
            return Some(res);
        }
    }
    if let Some(tiff) = find_jpeg_exif_tiff(&buf) {
        let dims = image::image_dimensions(path).ok();
        if let Some(res) = parse_focus_from_tiff(tiff, display_orientation_override, dims) {
            return Some(res);
        }
    } else if tiff_header(&buf).is_some() {
        if let Some(res) = parse_focus_from_tiff(&buf, display_orientation_override, None) {
            return Some(res);
        }
    }
    None
}

fn has_system_exiftool() -> bool {
    static HAS_EXIFTOOL: OnceLock<bool> = OnceLock::new();
    *HAS_EXIFTOOL.get_or_init(|| {
        let mut cmd = std::process::Command::new("exiftool");
        cmd.arg("-ver");
        #[cfg(target_os = "windows")]
        cmd.creation_flags(0x08000000);
        cmd.output().map(|o| o.status.success()).unwrap_or(false)
    })
}

fn try_exiftool_focus(path: &Path, orientation_override: Option<u32>) -> Option<FocusOverlayData> {
    if !has_system_exiftool() {
        return None;
    }
    let mut cmd = std::process::Command::new("exiftool");
    cmd.args([
        "-j",
        "-n",
        "-Make",
        "-Orientation",
        "-ImageWidth",
        "-ImageHeight",
        "-FocusLocation",
        "-FocusLocation2",
        "-SubjectArea",
        "-AFPointPosition",
        "-FocusPixel",
        "-AFImageWidth",
        "-AFImageHeight",
        "-AFAreaXPositions",
        "-AFAreaYPositions",
        "-AFAreaWidths",
        "-AFAreaHeights",
        "-AFPointsInFocus",
        "-FacesDetected",
        "-Face1Position",
        "-Face2Position",
    ]);
    cmd.arg(path);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(0x08000000);

    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let arr: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let obj = arr.get(0)?.as_object()?;

    let orient = orientation_override.unwrap_or_else(|| {
        obj.get("Orientation")
            .and_then(|v| v.as_u64())
            .unwrap_or(1) as u32
    });
    let img_w = obj.get("ImageWidth").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    let img_h = obj.get("ImageHeight").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;

    let parse_nums = |key: &str| -> Vec<f32> {
        let Some(val) = obj.get(key) else {
            return Vec::new();
        };
        if let Some(s) = val.as_str() {
            s.split_whitespace()
                .filter_map(|p| p.parse::<f32>().ok())
                .collect()
        } else if let Some(a) = val.as_array() {
            a.iter()
                .filter_map(|x| x.as_f64().map(|n| n as f32))
                .collect()
        } else {
            Vec::new()
        }
    };

    let mut boxes = Vec::new();

    // Face positions (Sony format: [top, left, height, width] in 0..1000 or pixels)
    for fkey in ["Face1Position", "Face2Position"] {
        let fv = parse_nums(fkey);
        if fv.len() >= 4 && img_w > 0.0 && img_h > 0.0 {
            let (top, left, fh, fw) = (fv[0], fv[1], fv[2], fv[3]);
            if fh > 0.0 && fw > 0.0 && left < img_w && top < img_h {
                let (x, y, w, h) = orient_norm_rect(
                    left / img_w,
                    top / img_h,
                    fw / img_w,
                    fh / img_h,
                    orient,
                );
                boxes.push(FocusPointBox {
                    x,
                    y,
                    w,
                    h,
                    kind: "face".to_string(),
                    in_focus: true,
                });
            }
        }
    }

    for key in ["FocusLocation", "FocusLocation2"] {
        let fl = parse_nums(key);
        if fl.len() >= 4 && fl[0] > 0.0 && fl[1] > 0.0 && fl[2] <= fl[0] && fl[3] <= fl[1] {
            let cx = fl[2] / fl[0];
            let cy = fl[3] / fl[1];
            boxes.push(make_centered_box(
                cx,
                cy,
                0.042,
                (0.042 * (fl[0] / fl[1])).clamp(0.025, 0.09),
                "af_point",
                true,
                orient,
            ));
            break;
        }
    }

    if boxes.is_empty() {
        let ap = parse_nums("AFPointPosition");
        if ap.len() >= 2 && (0.0..=1.0).contains(&ap[0]) && (0.0..=1.0).contains(&ap[1]) {
            boxes.push(make_centered_box(ap[0], ap[1], 0.045, 0.06, "af_point", true, orient));
        }
    }

    if boxes.is_empty() {
        let fp = parse_nums("FocusPixel");
        if fp.len() >= 2 && img_w > 0.0 && img_h > 0.0 && fp[0] <= img_w && fp[1] <= img_h {
            boxes.push(make_centered_box(
                fp[0] / img_w,
                fp[1] / img_h,
                0.045,
                0.06,
                "af_point",
                true,
                orient,
            ));
        }
    }

    if boxes.is_empty() {
        let sa: Vec<u16> = parse_nums("SubjectArea").into_iter().map(|n| n.max(0.0) as u16).collect();
        if img_w > 0.0 && img_h > 0.0 {
            if let Some(b) = subject_area_to_box(&sa, img_w as u32, img_h as u32, orient) {
                boxes.push(b);
            }
        }
    }

    if boxes.is_empty() {
        return None;
    }

    Some(FocusOverlayData {
        source: Some("ExifTool".to_string()),
        af_area_mode: obj
            .get("Make")
            .and_then(|v| v.as_str())
            .map(|m| format!("{} ExifTool", m.trim())),
        boxes,
    })
}

pub fn extract_focus_overlay(jpg_path: Option<&str>, raw_path: Option<&str>) -> Option<FocusOverlayData> {
    let display_src = jpg_path.or(raw_path)?;
    let display_orient = detect_display_orientation(Path::new(display_src));

    // Prefer RAW first when paired (RAW retains intact MakerNotes even when JPG was re-saved), then JPG.
    let mut candidates: Vec<&str> = Vec::new();
    if let Some(r) = raw_path {
        candidates.push(r);
    }
    if let Some(j) = jpg_path {
        candidates.push(j);
    }

    for cand in &candidates {
        if let Some(res) = parse_single_file_native(Path::new(cand), display_orient) {
            if !res.boxes.is_empty() {
                return Some(res);
            }
        }
    }

    for cand in &candidates {
        if let Some(res) = try_exiftool_focus(Path::new(cand), display_orient) {
            if !res.boxes.is_empty() {
                return Some(res);
            }
        }
    }

    None
}

/// Builds `(w, h, energy_u8)` Sobel gradient grid on `img` resized to `max_dim`.
pub fn compute_sobel_energy_grid(
    img: &image::DynamicImage,
    max_dim: u32,
) -> (usize, usize, Vec<u8>) {
    let resized = if img.width() > max_dim || img.height() > max_dim {
        img.resize(max_dim, max_dim, FilterType::Triangle)
    } else {
        img.clone()
    };
    let gray = resized.to_luma8();
    let w = gray.width() as usize;
    let h = gray.height() as usize;
    let src = gray.as_raw();
    let mut out = vec![0u8; w * h];

    if w < 5 || h < 5 {
        return (w, h, out);
    }

    // Pass 1: 3x3 binomial smoothing suppresses high-ISO grain before gradient extraction
    let mut blur = vec![0u8; w * h];
    for y in 1..h - 1 {
        let row_prev = (y - 1) * w;
        let row_curr = y * w;
        let row_next = (y + 1) * w;
        for x in 1..w - 1 {
            let sum = (src[row_prev + x - 1] as u32)
                + (src[row_prev + x] as u32) * 2
                + (src[row_prev + x + 1] as u32)
                + (src[row_curr + x - 1] as u32) * 2
                + (src[row_curr + x] as u32) * 4
                + (src[row_curr + x + 1] as u32) * 2
                + (src[row_next + x - 1] as u32)
                + (src[row_next + x] as u32) * 2
                + (src[row_next + x + 1] as u32);
            blur[row_curr + x] = (sum >> 4) as u8;
        }
    }

    // Pass 2: Sobel edge magnitude normalized into 0..=255
    for y in 2..h - 2 {
        let rp = (y - 1) * w;
        let rc = y * w;
        let rn = (y + 1) * w;
        for x in 2..w - 2 {
            let tl = blur[rp + x - 1] as i32;
            let tc = blur[rp + x] as i32;
            let tr = blur[rp + x + 1] as i32;
            let ml = blur[rc + x - 1] as i32;
            let mr = blur[rc + x + 1] as i32;
            let bl = blur[rn + x - 1] as i32;
            let bc = blur[rn + x] as i32;
            let br = blur[rn + x + 1] as i32;

            let gx = (tr + 2 * mr + br) - (tl + 2 * ml + bl);
            let gy = (bl + 2 * bc + br) - (tl + 2 * tc + tr);
            let mag = (gx.abs() + gy.abs()) >> 2;
            out[rc + x] = mag.clamp(0, 255) as u8;
        }
    }

    (w, h, out)
}

/// Builds `[w: u32 LE, h: u32 LE, ...edge_energy_u8]` using smoothed Sobel gradient magnitude.
pub fn compute_peaking_payload_from_image(img: image::DynamicImage) -> Vec<u8> {
    let (w, h, out) = compute_sobel_energy_grid(&img, 1200);
    let mut payload = Vec::with_capacity(8 + out.len());
    payload.extend_from_slice(&(w as u32).to_le_bytes());
    payload.extend_from_slice(&(h as u32).to_le_bytes());
    payload.extend_from_slice(&out);
    payload
}

#[derive(Debug, Clone, Serialize)]
pub struct SharpnessScore {
    pub id: String,
    pub score: f32,
    pub hotspot_x: f32,
    pub hotspot_y: f32,
}

/// Computes subject-weighted micro-contrast sharpness score and normalized hotspot `(0..=1, 0..=1)`.
pub fn compute_sharpness_and_hotspot(
    img: &image::DynamicImage,
    af_boxes: Option<&[FocusPointBox]>,
) -> (f32, f32, f32) {
    let (w, h, energy) = compute_sobel_energy_grid(img, 640);
    if w < 8 || h < 8 || energy.is_empty() {
        return (0.0, 0.5, 0.5);
    }

    // 1. Find peak sharpest localized patch (12x12 coarse grid window)
    let gx_cells = 12usize;
    let gy_cells = 12usize;
    let mut best_cell_score = -1.0f32;
    let mut best_hx = 0.5f32;
    let mut best_hy = 0.5f32;
    for cy in 0..gy_cells {
        let y0 = (cy * h) / gy_cells;
        let y1 = (((cy + 1) * h) / gy_cells).max(y0 + 1).min(h);
        for cx in 0..gx_cells {
            let x0 = (cx * w) / gx_cells;
            let x1 = (((cx + 1) * w) / gx_cells).max(x0 + 1).min(w);
            let mut sum = 0u64;
            let mut sum_sq = 0u64;
            let mut cnt = 0u64;
            for y in y0..y1 {
                let row = y * w;
                for x in x0..x1 {
                    let v = energy[row + x] as u64;
                    sum += v;
                    sum_sq += v * v;
                    cnt += 1;
                }
            }
            if cnt > 0 {
                // Emphasize strong micro-contrast peaks inside patch
                let patch = (sum_sq as f32) / (cnt as f32) + (sum as f32) / (cnt as f32);
                if patch > best_cell_score {
                    best_cell_score = patch;
                    best_hx = (cx as f32 + 0.5) / (gx_cells as f32);
                    best_hy = (cy as f32 + 0.5) / (gy_cells as f32);
                }
            }
        }
    }

    // 2. If MakerNote / SubjectArea focus boxes exist, weight inside focus target directly
    if let Some(boxes) = af_boxes {
        let primary: Vec<&FocusPointBox> = boxes
            .iter()
            .filter(|b| b.in_focus || b.kind == "face")
            .collect();
        let chosen = if !primary.is_empty() {
            primary
        } else {
            boxes.iter().collect()
        };
        if !chosen.is_empty() {
            let mut af_sum_sq = 0u64;
            let mut af_cnt = 0u64;
            let mut sum_x = 0.0f32;
            let mut sum_y = 0.0f32;
            for b in &chosen {
                let bx0 = ((b.x * w as f32).floor() as isize).clamp(0, w as isize - 1) as usize;
                let by0 = ((b.y * h as f32).floor() as isize).clamp(0, h as isize - 1) as usize;
                let bx1 = (((b.x + b.w) * w as f32).ceil() as isize).clamp(bx0 as isize + 1, w as isize) as usize;
                let by1 = (((b.y + b.h) * h as f32).ceil() as isize).clamp(by0 as isize + 1, h as isize) as usize;
                for y in by0..by1 {
                    let row = y * w;
                    for x in bx0..bx1 {
                        let v = energy[row + x] as u64;
                        af_sum_sq += v * v;
                        af_cnt += 1;
                    }
                }
                sum_x += (b.x + b.w * 0.5).clamp(0.05, 0.95);
                sum_y += (b.y + b.h * 0.5).clamp(0.05, 0.95);
            }
            if af_cnt > 0 {
                let af_rms = ((af_sum_sq as f32) / (af_cnt as f32)).sqrt();
                let n = chosen.len() as f32;
                return (
                    af_rms,
                    (sum_x / n).clamp(0.05, 0.95),
                    (sum_y / n).clamp(0.05, 0.95),
                );
            }
        }
    }

    // 3. No AF box fallback: measure top-4% sharpest edge RMS across the image (ignores flat/bokeh areas)
    let mut vals = energy;
    vals.sort_unstable_by(|a, b| b.cmp(a));
    let top_n = (vals.len() / 25).max(32).min(vals.len());
    let top_sq: u64 = vals[..top_n].iter().map(|&v| (v as u64) * (v as u64)).sum();
    let score = ((top_sq as f32) / (top_n as f32)).sqrt();
    (score, best_hx, best_hy)
}

/// Extracts a 1:1 native pixel JPEG crop around `(norm_x, norm_y)` for instant focus/expression check.
pub fn extract_focus_crop_jpeg(
    img: &image::DynamicImage,
    norm_x: f32,
    norm_y: f32,
    crop_size: u32,
) -> Result<Vec<u8>, String> {
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        return Err("无效图像尺寸".to_string());
    }
    let size = crop_size.clamp(64, 512).min(w).min(h);
    let cx = (norm_x.clamp(0.0, 1.0) * (w as f32)) as i64;
    let cy = (norm_y.clamp(0.0, 1.0) * (h as f32)) as i64;
    let half = (size / 2) as i64;
    let x0 = (cx - half).clamp(0, (w - size) as i64) as u32;
    let y0 = (cy - half).clamp(0, (h - size) as i64) as u32;

    let patch = img.crop_imm(x0, y0, size, size).to_rgb8();
    let mut out = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88);
    enc.encode_image(&patch)
        .map_err(|e| format!("编码特写裁剪图失败: {}", e))?;
    Ok(out)
}

/// Builds `[w: u32 LE, h: u32 LE, ...clip_flags]` where bit 1 = highlight clipped, bit 2 = crushed shadow.
pub fn compute_clipping_payload_from_image(img: image::DynamicImage) -> Vec<u8> {
    let resized = if img.width() > 1200 || img.height() > 1200 {
        img.resize(1200, 1200, FilterType::Triangle)
    } else {
        img
    };
    let rgb = resized.to_rgb8();
    let w = rgb.width() as usize;
    let h = rgb.height() as usize;
    let src = rgb.as_raw();

    let mut payload = Vec::with_capacity(8 + w * h);
    payload.extend_from_slice(&(w as u32).to_le_bytes());
    payload.extend_from_slice(&(h as u32).to_le_bytes());

    for px in src.chunks_exact(3) {
        let [r, g, b] = [px[0], px[1], px[2]];
        let high_count = (r >= 251) as u8 + (g >= 251) as u8 + (b >= 251) as u8;
        let is_high = high_count >= 2;
        let is_low = r <= 4 && g <= 4 && b <= 4;
        let flag = if is_high {
            1u8
        } else if is_low {
            2u8
        } else {
            0u8
        };
        payload.push(flag);
    }

    payload
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_ifd_entry(buf: &mut Vec<u8>, tag: u16, ftype: u16, count: u32, val_or_off: u32) {
        buf.extend_from_slice(&tag.to_le_bytes());
        buf.extend_from_slice(&ftype.to_le_bytes());
        buf.extend_from_slice(&count.to_le_bytes());
        buf.extend_from_slice(&val_or_off.to_le_bytes());
    }

    #[test]
    fn test_orientation_transforms() {
        let (x, y, w, h) = orient_norm_rect(0.75, 0.05, 0.1, 0.1, 6);
        assert!((x - 0.85).abs() < 1e-4);
        assert!((y - 0.75).abs() < 1e-4);
        assert!((w - 0.1).abs() < 1e-4);
        assert!((h - 0.1).abs() < 1e-4);

        let (x8, y8, _, _) = orient_norm_rect(0.1, 0.2, 0.1, 0.1, 8);
        assert!((x8 - 0.2).abs() < 1e-4);
        assert!((y8 - 0.8).abs() < 1e-4);

        let (x3, y3, _, _) = orient_norm_rect(0.1, 0.2, 0.1, 0.1, 3);
        assert!((x3 - 0.8).abs() < 1e-4);
        assert!((y3 - 0.7).abs() < 1e-4);
    }

    #[test]
    fn test_sony_focus_location_and_orient6() {
        // Construct minimal TIFF LE with IFD0 (Make="SONY", Orient=6, ExifIFD) -> MakerNote ("SONY DSC \0\0\0" + 0x2027)
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II*\0");
        tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 @ 8

        let ifd0_off = 8usize;
        let make_off = 8 + 2 + 3 * 12 + 4; // 50
        let exif_ifd_off = 56usize;
        let mn_off = exif_ifd_off + 2 + 12 + 4; // 74
        let mn_data_off = mn_off + 12 + 2 + 12 + 4; // 104

        tiff.resize(mn_data_off + 8, 0);
        tiff[make_off..make_off + 5].copy_from_slice(b"SONY\0");

        // IFD0
        tiff[ifd0_off..ifd0_off + 2].copy_from_slice(&3u16.to_le_bytes());
        let mut cur = Vec::new();
        push_ifd_entry(&mut cur, 0x010f, 2, 5, make_off as u32);
        push_ifd_entry(&mut cur, 0x0112, 3, 1, 6); // Orientation = 6
        push_ifd_entry(&mut cur, 0x8769, 4, 1, exif_ifd_off as u32);
        cur.extend_from_slice(&0u32.to_le_bytes());
        tiff[ifd0_off + 2..ifd0_off + 2 + cur.len()].copy_from_slice(&cur);

        // ExifIFD -> MakerNote 0x927c pointing to mn_off
        let mn_len = (tiff.len() - mn_off) as u32;
        tiff[exif_ifd_off..exif_ifd_off + 2].copy_from_slice(&1u16.to_le_bytes());
        let mut ebuf = Vec::new();
        push_ifd_entry(&mut ebuf, 0x927c, 7, mn_len, mn_off as u32);
        ebuf.extend_from_slice(&0u32.to_le_bytes());
        tiff[exif_ifd_off + 2..exif_ifd_off + 2 + ebuf.len()].copy_from_slice(&ebuf);

        // Sony MakerNote header + IFD
        tiff[mn_off..mn_off + 12].copy_from_slice(b"SONY DSC \0\0\0");
        tiff[mn_off + 12..mn_off + 14].copy_from_slice(&1u16.to_le_bytes());
        let mut mbuf = Vec::new();
        push_ifd_entry(&mut mbuf, 0x2027, 3, 4, mn_data_off as u32);
        mbuf.extend_from_slice(&0u32.to_le_bytes());
        tiff[mn_off + 14..mn_off + 14 + mbuf.len()].copy_from_slice(&mbuf);

        // FocusLocation: [6000, 4000, 4800, 1000] -> raw (0.8, 0.25) -> Orient 6 -> visual ~(0.75, 0.8)
        let fl: [u16; 4] = [6000, 4000, 4800, 1000];
        for (idx, val) in fl.iter().enumerate() {
            tiff[mn_data_off + idx * 2..mn_data_off + idx * 2 + 2].copy_from_slice(&val.to_le_bytes());
        }

        let res = parse_focus_from_tiff(&tiff, None, None).unwrap();
        assert_eq!(res.source.as_deref(), Some("Sony MakerNotes"));
        assert_eq!(res.boxes.len(), 1);
        let b = &res.boxes[0];
        let cx = b.x + b.w * 0.5;
        let cy = b.y + b.h * 0.5;
        assert!((cx - 0.75).abs() < 0.02);
        assert!((cy - 0.80).abs() < 0.02);
    }

    #[test]
    fn test_canon_cr3_af_info2_and_subject_area_and_fuji_panasonic() {
        // 1. Canon CR3 box with CMT1 (Orient=1) + CMT3 (AFInfo2 with 2 points, point #1 in focus)
        let mut cmt3 = Vec::new();
        cmt3.extend_from_slice(b"II*\0");
        cmt3.extend_from_slice(&8u32.to_le_bytes());
        let ifd_off = 8usize;
        let data_off = 8 + 2 + 12 + 4; // 26
        let af_vals: Vec<i16> = vec![
            40, // AFInfoSize
            1,  // AFAreaMode
            2,  // NumAFPoints
            2,  // ValidAFPoints
            6000, 4000, // CanonImageWidth/Height
            6000, 4000, // AFImageWidth/Height
            300, 300,   // AFAreaWidths
            300, 300,   // AFAreaHeights
            0, 1500,    // AFAreaXPositions (point 0 center, point 1 +25% right -> 0.75)
            0, 1000,    // AFAreaYPositions (EOS +Y up -> 0.5 - 0.25 = 0.25)
            0b10,       // AFPointsInFocus (point 1)
            0b10,       // AFPointsSelected
        ];
        cmt3.resize(data_off + af_vals.len() * 2, 0);
        cmt3[ifd_off..ifd_off + 2].copy_from_slice(&1u16.to_le_bytes());
        let mut ebuf = Vec::new();
        push_ifd_entry(&mut ebuf, 0x0026, 3, af_vals.len() as u32, data_off as u32);
        ebuf.extend_from_slice(&0u32.to_le_bytes());
        cmt3[ifd_off + 2..ifd_off + 2 + ebuf.len()].copy_from_slice(&ebuf);
        for (i, v) in af_vals.iter().enumerate() {
            cmt3[data_off + i * 2..data_off + i * 2 + 2].copy_from_slice(&v.to_le_bytes());
        }

        let wrap_box = |tag: &[u8; 4], payload: &[u8]| -> Vec<u8> {
            let mut b = Vec::new();
            b.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
            b.extend_from_slice(tag);
            b.extend_from_slice(payload);
            b
        };
        let mut uuid_payload = vec![0x85; 16];
        uuid_payload.extend_from_slice(&wrap_box(b"CMT3", &cmt3));
        let moov = wrap_box(b"moov", &wrap_box(b"uuid", &uuid_payload));
        let ftyp = wrap_box(b"ftyp", b"crx \0\0\0\0");
        let mut cr3 = Vec::new();
        cr3.extend_from_slice(&ftyp);
        cr3.extend_from_slice(&moov);

        let res = parse_cr3_focus(&cr3, Some(1)).unwrap();
        assert_eq!(res.source.as_deref(), Some("Canon AFInfo2"));
        assert_eq!(res.boxes.len(), 1);
        let b = &res.boxes[0];
        assert!(((b.x + b.w * 0.5) - 0.75).abs() < 0.02);
        assert!(((b.y + b.h * 0.5) - 0.25).abs() < 0.02);

        // 2. Fujifilm FocusPixel
        let mut fuji_mn = vec![0u8; 12 + 2 + 12 + 4 + 4];
        fuji_mn[0..8].copy_from_slice(b"FUJIFILM");
        fuji_mn[8..12].copy_from_slice(&12u32.to_le_bytes());
        fuji_mn[12..14].copy_from_slice(&1u16.to_le_bytes());
        let mut fb = Vec::new();
        let val_pack = (1500u32) | ((1000u32) << 16);
        push_ifd_entry(&mut fb, 0x1023, 3, 2, val_pack);
        fb.extend_from_slice(&0u32.to_le_bytes());
        fuji_mn[14..14 + fb.len()].copy_from_slice(&fb);
        let fres = parse_fujifilm_makernote(&fuji_mn, Some((6000, 4000)), 1).unwrap();
        assert!(((fres.boxes[0].x + fres.boxes[0].w * 0.5) - 0.25).abs() < 0.02);

        // 3. SubjectArea standard fallback
        let sb = subject_area_to_box(&[300, 200, 100, 80], 1000, 1000, 1).unwrap();
        assert!(((sb.x + sb.w * 0.5) - 0.3).abs() < 0.01);
        assert!(((sb.y + sb.h * 0.5) - 0.2).abs() < 0.01);

        // 4. Focus peaking gradient energy distinguishes sharp edge vs flat background
        let mut sharp_img = image::RgbImage::new(64, 64);
        for y in 0..64 {
            for x in 0..64 {
                let v = if x < 32 { 20 } else { 230 };
                sharp_img.put_pixel(x, y, image::Rgb([v, v, v]));
            }
        }
        let peak = compute_peaking_payload_from_image(image::DynamicImage::ImageRgb8(sharp_img));
        assert_eq!(peak.len(), 8 + 64 * 64);
        let energy = &peak[8..];
        let edge_val = energy[32 * 64 + 32];
        let flat_val = energy[32 * 64 + 10];
        assert!(edge_val > 60 && flat_val == 0);
    }
}
