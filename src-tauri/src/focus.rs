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
    ptr: Option<usize>,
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
    let entries_start = ifd_offset.checked_add(2)?;
    let entries_bytes = count.checked_mul(12)?;
    let entries_end = entries_start.checked_add(entries_bytes)?;
    if entries_end.checked_add(4)? > base.len() {
        return None;
    }

    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = entries_start + i * 12;
        let tag = u16_at(base, off, e)?;
        let field_type = u16_at(base, off + 2, e)?;
        let cnt = u32_at(base, off + 4, e)? as usize;
        let mut raw_value = [0u8; 4];
        raw_value.copy_from_slice(&base[off + 8..off + 12]);

        let unit = type_unit_size(field_type);
        let total = unit.saturating_mul(cnt);
        if total > 2 * 1024 * 1024 {
            continue;
        }
        let (ptr, data) = if total == 0 {
            (None, None)
        } else if total <= 4 {
            (None, base.get(off + 8..off + 8 + total))
        } else {
            let p = u32_at(base, off + 8, e)? as usize;
            let slice = p.checked_add(total).and_then(|end| base.get(p..end));
            (Some(p), slice)
        };

        out.push(IfdEntry {
            tag,
            field_type,
            count: cnt,
            raw_value,
            ptr,
            data,
        });
    }

    let next_ifd = u32_at(base, entries_end, e)? as usize;
    Some((out, next_ifd))
}

fn slice_offset_in_parent(parent: &[u8], child: &[u8]) -> Option<usize> {
    let p_start = parent.as_ptr() as usize;
    let c_start = child.as_ptr() as usize;
    let off = c_start.checked_sub(p_start)?;
    let end = off.checked_add(child.len())?;
    if end <= parent.len() {
        Some(off)
    } else {
        None
    }
}

fn entry_within_mn(ent: &IfdEntry<'_>, mn_offset: usize, mn_len: usize) -> bool {
    match ent.ptr {
        Some(p) => p >= mn_offset && p < mn_offset.saturating_add(mn_len),
        None => true,
    }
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
    let x = if x.is_nan() { 0.0 } else { x.clamp(0.0, 1.0) };
    let y = if y.is_nan() { 0.0 } else { y.clamp(0.0, 1.0) };
    let w = if w.is_nan() { 0.0 } else { w.clamp(0.0, (1.0 - x).max(0.0)) };
    let h = if h.is_nan() { 0.0 } else { h.clamp(0.0, (1.0 - y).max(0.0)) };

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
    let nx = nx.clamp(0.0, 0.995);
    let ny = ny.clamp(0.0, 0.995);
    (
        nx,
        ny,
        nw.clamp(0.005, (1.0 - nx).max(0.005)),
        nh.clamp(0.005, (1.0 - ny).max(0.005)),
    )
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

    let bit_words = num_pts.div_ceil(16);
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
        let bw = ((vals[widths_start + idx].unsigned_abs() as f32) / fw).clamp(0.016, 0.45);
        let bh = ((vals[heights_start + idx].unsigned_abs() as f32) / fh).clamp(0.016, 0.45);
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

fn extract_sony_from_entries(
    entries: &[IfdEntry<'_>],
    e: Endian,
    orientation: u32,
    bounds: Option<(usize, usize)>,
) -> Option<FocusOverlayData> {
    for tag_id in [0x2027u16, 0x204au16] {
        if let Some(ent) = entries.iter().find(|x| x.tag == tag_id) {
            if let Some((mn_off, mn_len)) = bounds {
                if !entry_within_mn(ent, mn_off, mn_len) {
                    continue;
                }
            }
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
    // Sony offsets are usually relative to the outer TIFF base; fall back to mn-local if outside or invalid.
    if let Some(mn_offset) = slice_offset_in_parent(tiff_base, mn) {
        if let Some(ifd_off) = mn_offset.checked_add(ifd_rel) {
            if let Some((entries, _)) = parse_ifd(tiff_base, ifd_off, e) {
                if let Some(res) =
                    extract_sony_from_entries(&entries, e, orientation, Some((mn_offset, mn.len())))
                {
                    return Some(res);
                }
            }
        }
    }

    let (entries, _) = parse_ifd(mn, ifd_rel, e)?;
    extract_sony_from_entries(&entries, e, orientation, None)
}

fn extract_canon_from_entries(
    entries: &[IfdEntry<'_>],
    e: Endian,
    orientation: u32,
    bounds: Option<(usize, usize)>,
) -> Option<FocusOverlayData> {
    for (tag_id, tag_label) in [(0x0026u16, "AFInfo2"), (0x003cu16, "AFInfo3")] {
        if let Some(ent) = entries.iter().find(|x| x.tag == tag_id) {
            if let Some((mn_off, mn_len)) = bounds {
                if !entry_within_mn(ent, mn_off, mn_len) {
                    continue;
                }
            }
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

fn parse_canon_makernote(
    tiff_base: &[u8],
    mn: &[u8],
    e: Endian,
    orientation: u32,
) -> Option<FocusOverlayData> {
    if let Some(mn_offset) = slice_offset_in_parent(tiff_base, mn) {
        if let Some((entries, _)) = parse_ifd(tiff_base, mn_offset, e) {
            if let Some(res) =
                extract_canon_from_entries(&entries, e, orientation, Some((mn_offset, mn.len())))
            {
                return Some(res);
            }
        }
    }

    let (entries, _) = parse_ifd(mn, 0, e)?;
    extract_canon_from_entries(&entries, e, orientation, None)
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

fn extract_panasonic_from_entries(
    entries: &[IfdEntry<'_>],
    e: Endian,
    orientation: u32,
    raw_dims: Option<(u32, u32)>,
    bounds: Option<(usize, usize)>,
) -> Option<FocusOverlayData> {
    let ent = entries.iter().find(|x| x.tag == 0x004d)?;
    if let Some((mn_off, mn_len)) = bounds {
        if !entry_within_mn(ent, mn_off, mn_len) {
            return None;
        }
    }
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
    if let Some(mn_offset) = slice_offset_in_parent(tiff_base, mn) {
        if let Some(ifd_off) = mn_offset.checked_add(12) {
            if let Some((entries, _)) = parse_ifd(tiff_base, ifd_off, e) {
                if let Some(res) = extract_panasonic_from_entries(
                    &entries,
                    e,
                    orientation,
                    raw_dims,
                    Some((mn_offset, mn.len())),
                ) {
                    return Some(res);
                }
            }
        }
    }
    let (entries, _) = parse_ifd(mn, 12, e)?;
    extract_panasonic_from_entries(&entries, e, orientation, raw_dims, None)
}

fn nikon_51pt_rc(pt: u8) -> Option<(usize, usize)> {
    // Verified against ExifTool Nikon.pm %afPoints51 (rows A-E = 0..4, cols 1-11 = 0..10)
    let (r, c) = match pt {
        1 => (2, 5),  2 => (1, 5),  3 => (0, 4),  4 => (3, 5),  5 => (4, 4),
        6 => (2, 6),  7 => (1, 6),  8 => (0, 5),  9 => (3, 6), 10 => (4, 5),
        11 => (2, 4), 12 => (1, 4), 13 => (0, 3), 14 => (3, 4), 15 => (4, 3),
        16 => (2, 7), 17 => (1, 7), 18 => (0, 6), 19 => (3, 7), 20 => (4, 6),
        21 => (2, 8), 22 => (1, 8), 23 => (0, 7), 24 => (3, 8), 25 => (4, 7),
        26 => (2, 9), 27 => (1, 9), 28 => (0, 8), 29 => (3, 9), 30 => (4, 8),
        31 => (2, 10),32 => (1, 10),33 => (3, 10),34 => (2, 3), 35 => (1, 3),
        36 => (0, 2), 37 => (3, 3), 38 => (4, 2), 39 => (2, 2), 40 => (1, 2),
        41 => (0, 1), 42 => (3, 2), 43 => (4, 1), 44 => (2, 1), 45 => (1, 1),
        46 => (0, 0), 47 => (3, 1), 48 => (4, 0), 49 => (2, 0), 50 => (1, 0),
        51 => (3, 0),
        _ => return None,
    };
    Some((r, c))
}

fn nikon_39pt_rc(pt: u8) -> Option<(usize, usize)> {
    // Verified against ExifTool Nikon.pm %afPoints39 (rows A-E = 0..4, cols 1-11 = 0..10; A1-3 & E1-3 sit over cols 4..6)
    let (r, c) = match pt {
        1 => (2, 5),  2 => (1, 5),  3 => (0, 5),  4 => (3, 5),  5 => (4, 5),
        6 => (2, 6),  7 => (1, 6),  8 => (0, 6),  9 => (3, 6), 10 => (4, 6),
        11 => (2, 4), 12 => (1, 4), 13 => (0, 4), 14 => (3, 4), 15 => (4, 4),
        16 => (2, 7), 17 => (1, 7), 18 => (3, 7), 19 => (2, 8), 20 => (1, 8),
        21 => (3, 8), 22 => (2, 9), 23 => (1, 9), 24 => (3, 9), 25 => (2, 10),
        26 => (1, 10),27 => (3, 10),28 => (2, 3), 29 => (1, 3), 30 => (3, 3),
        31 => (2, 2), 32 => (1, 2), 33 => (3, 2), 34 => (2, 1), 35 => (1, 1),
        36 => (3, 1), 37 => (2, 0), 38 => (1, 0), 39 => (3, 0),
        _ => return None,
    };
    Some((r, c))
}

/// Exact 153-point AF grid lookup matching ExifTool `Nikon.pm %afPoints153` (rows A-I = 0..8, cols 1-17 = 0..16).
fn nikon_153pt_rc(pt: u8) -> Option<(usize, usize)> {
    if !(1..=153).contains(&pt) {
        return None;
    }
    const COLS: [usize; 17] = [8, 9, 10, 7, 6, 11, 12, 13, 14, 15, 16, 5, 4, 3, 2, 1, 0];
    const ROWS: [usize; 9] = [4, 3, 2, 1, 0, 5, 6, 7, 8];
    let idx = (pt - 1) as usize;
    let group = idx / 9;
    let rem = idx % 9;
    Some((ROWS[rem], COLS[group]))
}

fn nikon_81pt_rc(pt: u8) -> Option<(usize, usize)> {
    // Verified against ExifTool Nikon.pm %afPoints81 (rows A-I = 0..8, cols 1-9 = 0..8)
    let (r, c) = match pt {
         1 => (4, 4),  2 => (3, 4),  3 => (2, 4),  4 => (1, 4),  5 => (0, 4),
         6 => (5, 4),  7 => (6, 4),  8 => (7, 4),  9 => (8, 4), 10 => (4, 5),
        11 => (3, 5), 12 => (2, 5), 13 => (1, 5), 14 => (0, 5), 15 => (5, 5),
        16 => (6, 5), 17 => (7, 5), 18 => (8, 5), 19 => (4, 3), 20 => (3, 3),
        21 => (2, 3), 22 => (1, 3), 23 => (0, 3), 24 => (5, 3), 25 => (6, 3),
        26 => (7, 3), 27 => (8, 3), 28 => (4, 6), 29 => (3, 6), 30 => (2, 6),
        31 => (1, 6), 32 => (0, 6), 33 => (5, 6), 34 => (6, 6), 35 => (7, 6),
        36 => (8, 6), 37 => (4, 2), 38 => (3, 2), 39 => (2, 2), 40 => (1, 2),
        41 => (0, 2), 42 => (5, 2), 43 => (6, 2), 44 => (7, 2), 45 => (8, 2),
        46 => (4, 7), 47 => (3, 7), 48 => (2, 7), 49 => (1, 7), 50 => (0, 7),
        51 => (5, 7), 52 => (6, 7), 53 => (7, 7), 54 => (8, 7), 55 => (4, 1),
        56 => (3, 1), 57 => (2, 1), 58 => (1, 1), 59 => (0, 1), 60 => (5, 1),
        61 => (6, 1), 62 => (7, 1), 63 => (8, 1), 64 => (4, 8), 65 => (3, 8),
        66 => (2, 8), 67 => (1, 8), 68 => (0, 8), 69 => (5, 8), 70 => (6, 8),
        71 => (7, 8), 72 => (8, 8), 73 => (4, 0), 74 => (3, 0), 75 => (2, 0),
        76 => (1, 0), 77 => (0, 0), 78 => (5, 0), 79 => (6, 0), 80 => (7, 0),
        81 => (8, 0),
        _ => return None,
    };
    Some((r, c))
}

fn nikon_11pt_xy(idx_1based: u8) -> Option<(f32, f32)> {
    let (cx, cy) = match idx_1based {
        1 => (0.50, 0.50),  // Center
        2 => (0.50, 0.30),  // Top
        3 => (0.50, 0.70),  // Bottom
        4 => (0.34, 0.50),  // Mid-left
        5 => (0.34, 0.34),  // Upper-left
        6 => (0.34, 0.66),  // Lower-left
        7 => (0.20, 0.50),  // Far Left
        8 => (0.66, 0.50),  // Mid-right
        9 => (0.66, 0.34),  // Upper-right
        10 => (0.66, 0.66), // Lower-right
        11 => (0.80, 0.50), // Far Right
        _ => return None,
    };
    Some((cx, cy))
}

fn nikon_af_mode_label(ver: &[u8], data: &[u8]) -> String {
    let ver_str = String::from_utf8_lossy(ver);
    if ver.len() >= 2 && ver[0] == b'0' && ver[1] >= b'4' && data.len() > 5 {
        let mode_str = match data[5] {
            192 => "Pinpoint",
            193 => "Single",
            195 => "Wide (S)",
            196 => "Wide (L)",
            197 => "Auto-Area",
            204 => "Dynamic (S)",
            205 => "Dynamic (M)",
            206 => "Dynamic (L)",
            207 => "3D-tracking",
            208 => "Wide (C1/C2)",
            m => return format!("AFInfo2 v{} Mode #{}", ver_str, m),
        };
        return format!("Nikon {} (v{})", mode_str, ver_str);
    }
    if data.get(4) == Some(&1) {
        return format!("Nikon LiveView AF (v{})", ver_str);
    }
    format!("Nikon AFInfo2 v{}", ver_str)
}

fn grid_box(
    r: usize,
    c: usize,
    grid: (usize, usize),
    x_span: (f32, f32),
    y_span: (f32, f32),
    box_size: (f32, f32),
    orientation: u32,
) -> FocusPointBox {
    let (rows, cols) = grid;
    let (bw, bh) = box_size;
    let cx = if cols <= 1 {
        0.5
    } else {
        x_span.0 + (x_span.1 - x_span.0) * (c as f32 / (cols - 1) as f32)
    };
    let cy = if rows <= 1 {
        0.5
    } else {
        y_span.0 + (y_span.1 - y_span.0) * (r as f32 / (rows - 1) as f32)
    };
    make_centered_box(cx, cy, bw, bh, "af_point", true, orientation)
}

fn parse_nikon_af_info2(
    data: &[u8],
    mn_e: Endian,
    orientation: u32,
    model: &str,
) -> Option<FocusOverlayData> {
    if data.len() < 8 {
        return None;
    }
    let ver = &data[0..4];
    let is_v0100 = ver == b"0100";
    let is_v0101 = ver == b"0101";
    let is_v03 = ver.len() == 4 && ver[0] == b'0' && ver[1] == b'3';
    let is_v04_plus = ver.len() == 4 && ver[0] == b'0' && ver[1] >= b'4';

    // 1. Direct normalized AF area rectangle (Z-series mirrorless + DSLR LiveView contrast/hybrid AF)
    struct NikonCoordSpec(usize, usize, usize, usize, usize, usize, Option<usize>, bool);
    let coord_spec = if is_v0100 {
        Some(NikonCoordSpec(0x10, 0x12, 0x14, 0x16, 0x18, 0x1a, Some(0x1c), data[4] == 1))
    } else if is_v0101 {
        Some(NikonCoordSpec(0x46, 0x48, 0x4a, 0x4c, 0x4e, 0x50, Some(0x52), data[4] == 1))
    } else if is_v03 {
        Some(NikonCoordSpec(0x2a, 0x2c, 0x2e, 0x30, 0x32, 0x34, None, data[7] == 1))
    } else if is_v04_plus {
        Some(NikonCoordSpec(0x3e, 0x40, 0x42, 0x44, 0x46, 0x48, Some(0x4a), data[7] == 1))
    } else {
        None
    };

    if let Some(NikonCoordSpec(w_off, h_off, x_off, y_off, bw_off, bh_off, focus_off, coord_enabled)) =
        coord_spec
    {
        if coord_enabled {
            if let (Some(af_w), Some(af_h), Some(ax), Some(ay)) = (
                u16_at(data, w_off, mn_e),
                u16_at(data, h_off, mn_e),
                u16_at(data, x_off, mn_e),
                u16_at(data, y_off, mn_e),
            ) {
                if af_w > 0 && af_h > 0 && ax <= af_w && ay <= af_h && (ax > 0 || ay > 0) {
                    let area_w = u16_at(data, bw_off, mn_e).unwrap_or(0);
                    let area_h = u16_at(data, bh_off, mn_e).unwrap_or(0);
                    let cx = (ax as f32 / af_w as f32).clamp(0.01, 0.99);
                    let cy = (ay as f32 / af_h as f32).clamp(0.01, 0.99);
                    let bw = if area_w > 0 {
                        (area_w as f32 / af_w as f32).clamp(0.018, 0.85)
                    } else {
                        0.042
                    };
                    let bh = if area_h > 0 {
                        (area_h as f32 / af_h as f32).clamp(0.018, 0.85)
                    } else {
                        (0.042 * (af_w as f32 / af_h as f32)).clamp(0.025, 0.09)
                    };
                    let in_focus = focus_off
                        .and_then(|fo| data.get(fo))
                        .map(|&v| v != 0)
                        .unwrap_or(true);
                    let b = make_centered_box(cx, cy, bw, bh, "af_point", in_focus, orientation);
                    return Some(FocusOverlayData {
                        source: Some("Nikon MakerNotes".to_string()),
                        af_area_mode: Some(nikon_af_mode_label(ver, data)),
                        boxes: vec![b],
                    });
                }
            }
        }
    }

    // 2. Expeed 7 (V04xx) AFPointsUsed bitmask when AFCoordinatesAvailable == 0 (Auto-Area / 3D-tracking)
    if is_v04_plus && data.len() > 0x0a {
        let (rows, cols, byte_len) = if model.contains("Z 8") || model.contains("Z 9") || ver == b"0400" {
            (15usize, 27usize, 51usize)
        } else if model.contains("Z50_2") || model.contains("Z 50II") {
            (11usize, 21usize, 29usize)
        } else {
            (13usize, 23usize, 38usize)
        };
        if let Some(mask) = data.get(0x0a..0x0a + byte_len) {
            let mut boxes = Vec::new();
            for (bi, &byte) in mask.iter().enumerate() {
                if byte == 0 {
                    continue;
                }
                for bit in 0..8 {
                    if (byte & (1 << bit)) != 0 {
                        let idx = bi * 8 + bit;
                        let r = idx / cols;
                        let c = idx % cols;
                        if r < rows {
                            boxes.push(grid_box(
                                r,
                                c,
                                (rows, cols),
                                (0.08, 0.92),
                                (0.08, 0.92),
                                (0.036, 0.046),
                                orientation,
                            ));
                            if boxes.len() >= 16 {
                                break;
                            }
                        }
                    }
                }
                if boxes.len() >= 16 {
                    break;
                }
            }
            if !boxes.is_empty() {
                return Some(FocusOverlayData {
                    source: Some("Nikon MakerNotes".to_string()),
                    af_area_mode: Some(nikon_af_mode_label(ver, data)),
                    boxes,
                });
            }
        }
    }

    // 3. Expeed 6 (V03xx) & DSLR OVF FocusPointSchema (PrimaryAFPoint + AFPointsUsed bitmask fallback)
    let schema = data[6];
    let primary_opt = if is_v0100 {
        data.get(7).copied()
    } else if is_v0101 {
        data.get(0x44).copied()
    } else if is_v03 {
        data.get(0x38).copied()
    } else {
        None
    };

    let map_primary = |pt: u8| -> Option<FocusPointBox> {
        if pt == 0 {
            return None;
        }
        match schema {
            1 => {
                let (r, c) = nikon_51pt_rc(pt)?;
                Some(grid_box(r, c, (5, 11), (0.18, 0.82), (0.24, 0.76), (0.042, 0.056), orientation))
            }
            2 => {
                let (cx, cy) = nikon_11pt_xy(pt)?;
                Some(make_centered_box(cx, cy, 0.045, 0.06, "af_point", true, orientation))
            }
            3 => {
                let (r, c) = nikon_39pt_rc(pt)?;
                Some(grid_box(r, c, (5, 11), (0.20, 0.80), (0.25, 0.75), (0.042, 0.056), orientation))
            }
            7 => {
                // 153-point (Multi-CAM 20K): D5 / D500 / D850 / D6
                let (r, c) = nikon_153pt_rc(pt)?;
                let (x_span, y_span) = if model.contains("D500") {
                    ((0.06, 0.94), (0.12, 0.88))
                } else {
                    ((0.15, 0.85), (0.22, 0.78))
                };
                Some(grid_box(r, c, (9, 17), x_span, y_span, (0.032, 0.044), orientation))
            }
            8 => {
                let (r, c) = nikon_81pt_rc(pt)?;
                Some(grid_box(r, c, (9, 9), (0.10, 0.90), (0.10, 0.90), (0.045, 0.055), orientation))
            }
            9 if pt == 1 => {
                Some(make_centered_box(0.5, 0.5, 0.04, 0.052, "af_point", true, orientation))
            }
            _ => None,
        }
    };

    if let Some(pt) = primary_opt {
        if let Some(b) = map_primary(pt) {
            return Some(FocusOverlayData {
                source: Some("Nikon MakerNotes".to_string()),
                af_area_mode: Some(nikon_af_mode_label(ver, data)),
                boxes: vec![b],
            });
        }
    }

    // Fallback to AFPointsUsed bitmask at 0x08 (V0100), 0x30 (V0101), or 0x0a (V03xx)
    let mask_off = if is_v0101 {
        0x30usize
    } else if is_v03 {
        0x0ausize
    } else {
        0x08usize
    };
    if data.len() > mask_off {
        let mut boxes = Vec::new();
        let byte_len = match schema {
            1 => 7,
            2 => 2,
            3 => 5,
            7 => 20,
            8 => 11,
            _ => 0,
        };
        if let Some(mask) = data.get(mask_off..mask_off + byte_len) {
            if schema == 2 {
                let bits = u16_at(mask, 0, mn_e).unwrap_or(0);
                for bit in 0..11u8 {
                    if (bits & (1u16 << bit)) != 0 {
                        if let Some((cx, cy)) = nikon_11pt_xy(bit + 1) {
                            boxes.push(make_centered_box(cx, cy, 0.045, 0.06, "af_point", true, orientation));
                        }
                    }
                }
            } else {
                for (bi, &byte) in mask.iter().enumerate() {
                    if byte == 0 {
                        continue;
                    }
                    for bit in 0..8 {
                        if (byte & (1 << bit)) != 0 {
                            let pt_1based = (bi * 8 + bit + 1) as u8;
                            if let Some(b) = map_primary(pt_1based) {
                                boxes.push(b);
                                if boxes.len() >= 12 {
                                    break;
                                }
                            }
                        }
                    }
                    if boxes.len() >= 12 {
                        break;
                    }
                }
            }
        }
        if !boxes.is_empty() {
            return Some(FocusOverlayData {
                source: Some("Nikon MakerNotes".to_string()),
                af_area_mode: Some(nikon_af_mode_label(ver, data)),
                boxes,
            });
        }
    }

    None
}

fn parse_nikon_af_info_legacy(data: &[u8], mn_e: Endian, orientation: u32) -> Option<FocusOverlayData> {
    if data.len() < 4 {
        return None;
    }
    let mut boxes = Vec::new();
    let bits = u16_at(data, 2, mn_e).unwrap_or(0);
    for bit in 0..11u8 {
        if (bits & (1u16 << bit)) != 0 {
            if let Some((cx, cy)) = nikon_11pt_xy(bit + 1) {
                boxes.push(make_centered_box(cx, cy, 0.045, 0.06, "af_point", true, orientation));
            }
        }
    }
    if boxes.is_empty() {
        if let Some((cx, cy)) = nikon_11pt_xy(data[1].saturating_add(1)) {
            boxes.push(make_centered_box(cx, cy, 0.045, 0.06, "af_point", true, orientation));
        }
    }
    if boxes.is_empty() {
        return None;
    }
    Some(FocusOverlayData {
        source: Some("Nikon MakerNotes".to_string()),
        af_area_mode: Some("Nikon AFInfo (11-pt)".to_string()),
        boxes,
    })
}

fn extract_nikon_from_entries(
    entries: &[IfdEntry<'_>],
    mn_e: Endian,
    orientation: u32,
    model: &str,
    bounds: Option<(usize, usize)>,
) -> Option<FocusOverlayData> {
    if let Some(ent) = entries.iter().find(|x| x.tag == 0x00b7) {
        let within = bounds
            .map(|(mn_off, mn_len)| entry_within_mn(ent, mn_off, mn_len))
            .unwrap_or(true);
        if within {
            if let Some(bytes) = ent.data {
                if let Some(res) = parse_nikon_af_info2(bytes, mn_e, orientation, model) {
                    return Some(res);
                }
            }
        }
    }

    if let Some(ent) = entries.iter().find(|x| x.tag == 0x0088) {
        let within = bounds
            .map(|(mn_off, mn_len)| entry_within_mn(ent, mn_off, mn_len))
            .unwrap_or(true);
        if within {
            if let Some(bytes) = ent.data {
                if let Some(res) = parse_nikon_af_info_legacy(bytes, mn_e, orientation) {
                    return Some(res);
                }
            }
        }
    }

    None
}

fn parse_nikon_makernote(
    tiff_base: &[u8],
    mn: &[u8],
    outer_e: Endian,
    orientation: u32,
    model: &str,
) -> Option<FocusOverlayData> {
    let mn_offset = slice_offset_in_parent(tiff_base, mn);

    // Nikon Type 3 MakerNote wraps an independent TIFF container starting at byte 10 after "Nikon\0..."
    if mn.len() >= 18 && mn.starts_with(b"Nikon\0") {
        let mn_tiff = &mn[10..];
        if let Some((te, ifd_off)) = tiff_header(mn_tiff) {
            let (entries, _) = parse_ifd(mn_tiff, ifd_off, te)?;
            return extract_nikon_from_entries(&entries, te, orientation, model, None);
        }
        if let Some(off) = mn_offset {
            if let Some(ifd_off) = off.checked_add(8) {
                if let Some((entries, _)) = parse_ifd(tiff_base, ifd_off, outer_e) {
                    if let Some(res) = extract_nikon_from_entries(
                        &entries,
                        outer_e,
                        orientation,
                        model,
                        Some((off, mn.len())),
                    ) {
                        return Some(res);
                    }
                }
            }
        }
        let (entries, _) = parse_ifd(mn, 8, outer_e)?;
        return extract_nikon_from_entries(&entries, outer_e, orientation, model, None);
    }

    if let Some(off) = mn_offset {
        if let Some((entries, _)) = parse_ifd(tiff_base, off, outer_e) {
            if let Some(res) = extract_nikon_from_entries(
                &entries,
                outer_e,
                orientation,
                model,
                Some((off, mn.len())),
            ) {
                return Some(res);
            }
        }
    }
    let (entries, _) = parse_ifd(mn, 0, outer_e)?;
    extract_nikon_from_entries(&entries, outer_e, orientation, model, None)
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
    let model = ifd0
        .iter()
        .find(|x| x.tag == 0x0110)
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
            if make.contains("NIKON") || mn.starts_with(b"Nikon\0") {
                if let Some(res) = parse_nikon_makernote(tiff, mn, e, orientation, &model) {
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
    while off.checked_add(8).is_some_and(|e| e <= buf.len()) {
        let size32 = u32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]) as usize;
        let btype = &buf[off + 4..off + 8];
        let (hdr, box_size) = if size32 == 1 {
            let Some(hdr16_end) = off.checked_add(16) else {
                break;
            };
            if hdr16_end > buf.len() {
                break;
            }
            let s64 = u64::from_be_bytes(buf[off + 8..off + 16].try_into().unwrap());
            let Ok(sz) = usize::try_from(s64) else {
                break;
            };
            (16usize, sz)
        } else if size32 == 0 {
            (8usize, buf.len() - off)
        } else {
            (8usize, size32)
        };
        let Some(box_end) = off.checked_add(box_size) else {
            break;
        };
        if box_size < hdr || box_end > buf.len() {
            break;
        }
        let payload = &buf[off + hdr..box_end];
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
        off = box_end;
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
    // MakerNotes / APP1 / CR3 CMT boxes / RAF embedded JPEG reside near the start;
    // cap read at 24 MB to handle large RAF/CR3/TIFF headers cleanly without buffering huge raw sensors unnecessarily.
    let cap = f.metadata().ok()?.len().min(24 * 1024 * 1024) as usize;
    let mut buf = Vec::with_capacity(cap);
    f.take(cap as u64).read_to_end(&mut buf).ok()?;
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

fn run_command_with_timeout(
    mut cmd: std::process::Command,
    timeout: std::time::Duration,
) -> Option<std::process::Output> {
    use std::process::Stdio;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().ok()?;
    let stdout_pipe = child.stdout.take()?;
    let stderr_pipe = child.stderr.take()?;

    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.take(16 * 1024 * 1024).read_to_end(&mut buf);
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.take(1024 * 1024).read_to_end(&mut buf);
        buf
    });

    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };

    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    status.map(|st| std::process::Output {
        status: st,
        stdout,
        stderr,
    })
}

fn system_exiftool_path() -> Option<&'static Path> {
    static EXIFTOOL_PATH: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    EXIFTOOL_PATH
        .get_or_init(|| {
            let exe = crate::video_ai::find_tool_executable("exiftool")?;
            let mut cmd = std::process::Command::new(&exe);
            cmd.arg("-ver");
            #[cfg(target_os = "windows")]
            cmd.creation_flags(0x08000000);
            let ok = run_command_with_timeout(cmd, std::time::Duration::from_secs(3))
                .map(|o| o.status.success())
                .unwrap_or(false);
            if ok {
                Some(exe)
            } else {
                None
            }
        })
        .as_deref()
}

fn parse_exiftool_json_focus(
    obj: &serde_json::Map<String, serde_json::Value>,
    orientation_override: Option<u32>,
) -> Option<FocusOverlayData> {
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
            s.split(|c: char| c.is_whitespace() || c == ',')
                .filter_map(|p| p.parse::<f32>().ok().filter(|n| n.is_finite()))
                .collect()
        } else if let Some(a) = val.as_array() {
            a.iter()
                .filter_map(|x| x.as_f64().map(|n| n as f32))
                .collect()
        } else if let Some(n) = val.as_f64() {
            vec![n as f32]
        } else {
            Vec::new()
        }
    };

    let mut boxes = Vec::new();

    // Face positions (Sony format: [top, left, height, width] in 0..1000 normalized or full-image pixels)
    let faces_detected = obj.get("FacesDetected").and_then(|v| v.as_i64());
    if faces_detected != Some(0) {
        let fd_frame = parse_nums("FaceDetectFrameSize");
        for fkey in ["Face1Position", "Face2Position"] {
            let fv = parse_nums(fkey);
            if fv.len() >= 4 {
                let (top, left, fh, fw) = (fv[0], fv[1], fv[2], fv[3]);
                if fh <= 0.0 || fw <= 0.0 || left < 0.0 || top < 0.0 {
                    continue;
                }
                let (denom_w, denom_h) = if fd_frame.len() >= 2
                    && fd_frame[0] > 0.0
                    && fd_frame[1] > 0.0
                    && left <= fd_frame[0]
                    && top <= fd_frame[1]
                {
                    (fd_frame[0], fd_frame[1])
                } else if top + fh <= 1000.0
                    && left + fw <= 1000.0
                    && (img_w <= 0.0
                        || img_h <= 0.0
                        || img_w > 1000.0
                        || img_h > 1000.0
                        || left + fw > img_w
                        || top + fh > img_h)
                {
                    (1000.0, 1000.0)
                } else if img_w > 0.0 && img_h > 0.0 && left < img_w && top < img_h {
                    (img_w, img_h)
                } else {
                    continue;
                };

                let (x, y, w, h) = orient_norm_rect(
                    left / denom_w,
                    top / denom_h,
                    fw / denom_w,
                    fh / denom_h,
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
        let af_w = obj.get("AFImageWidth").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
        let af_h = obj.get("AFImageHeight").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
        if af_w > 0.0 && af_h > 0.0 {
            let xs = parse_nums("AFAreaXPositions");
            let ys = parse_nums("AFAreaYPositions");
            let ws = parse_nums("AFAreaWidths");
            let hs = parse_nums("AFAreaHeights");
            let in_focus_idxs: Vec<usize> = parse_nums("AFPointsInFocus")
                .into_iter()
                .filter(|n| *n >= 0.0)
                .map(|n| n.round() as usize)
                .collect();
            let pts_len = xs.len().min(ys.len());
            if pts_len > 0 && !in_focus_idxs.is_empty() {
                for idx in in_focus_idxs {
                    if idx >= pts_len {
                        continue;
                    }
                    let cx = (0.5 + xs[idx] / af_w).clamp(0.02, 0.98);
                    let cy = (0.5 - ys[idx] / af_h).clamp(0.02, 0.98);
                    let bw = ws
                        .get(idx)
                        .map(|w| (w.abs() / af_w).clamp(0.016, 0.45))
                        .unwrap_or(0.042);
                    let bh = hs
                        .get(idx)
                        .map(|h| (h.abs() / af_h).clamp(0.016, 0.45))
                        .unwrap_or((0.042 * (af_w / af_h)).clamp(0.025, 0.09));
                    boxes.push(make_centered_box(cx, cy, bw, bh, "af_point", true, orient));
                    if boxes.len() >= 16 {
                        break;
                    }
                }
            }
        }
        if boxes.is_empty() {
            let ax = obj.get("AFAreaXPosition").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
            let ay = obj.get("AFAreaYPosition").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
            if af_w > 0.0 && af_h > 0.0 && (ax > 0.0 || ay > 0.0) && ax <= af_w && ay <= af_h {
                let aw = obj.get("AFAreaWidth").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                let ah = obj.get("AFAreaHeight").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                let bw = if aw > 0.0 {
                    (aw / af_w).clamp(0.018, 0.85)
                } else {
                    0.042
                };
                let bh = if ah > 0.0 {
                    (ah / af_h).clamp(0.018, 0.85)
                } else {
                    (0.042 * (af_w / af_h)).clamp(0.025, 0.09)
                };
                boxes.push(make_centered_box(
                    ax / af_w,
                    ay / af_h,
                    bw,
                    bh,
                    "af_point",
                    true,
                    orient,
                ));
            }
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

fn try_exiftool_focus(path: &Path, orientation_override: Option<u32>) -> Option<FocusOverlayData> {
    let exiftool = system_exiftool_path()?;
    let mut cmd = std::process::Command::new(exiftool);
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
        "-AFAreaXPosition",
        "-AFAreaYPosition",
        "-AFAreaWidth",
        "-AFAreaHeight",
        "-AFAreaXPositions",
        "-AFAreaYPositions",
        "-AFAreaWidths",
        "-AFAreaHeights",
        "-AFPointsInFocus",
        "-FacesDetected",
        "-FaceDetectFrameSize",
        "-Face1Position",
        "-Face2Position",
    ]);
    cmd.arg(path);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(0x08000000);

    let out = run_command_with_timeout(cmd, std::time::Duration::from_secs(8))?;
    if !out.status.success() {
        return None;
    }
    let arr: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let obj = arr.as_array()?.first()?.as_object()?;
    parse_exiftool_json_focus(obj, orientation_override)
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
        let y1 = (((cy + 1) * h) / gy_cells).clamp(y0 + 1, h);
        for cx in 0..gx_cells {
            let x0 = (cx * w) / gx_cells;
            let x1 = (((cx + 1) * w) / gx_cells).clamp(x0 + 1, w);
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
    let top_n = (vals.len() / 25).clamp(32.min(vals.len()), vals.len());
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

    let (pixels, _) = src.as_chunks::<3>();
    for &[r, g, b] in pixels {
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

    fn build_nikon_test_tiff(orient: u16, model: &[u8], af_info2: &[u8]) -> Vec<u8> {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II*\0");
        tiff.extend_from_slice(&8u32.to_le_bytes());

        let ifd0_off = 8usize;
        let ifd0_len = 2 + 4 * 12 + 4; // 54
        let make_off = ifd0_off + ifd0_len; // 62
        let make_bytes = b"NIKON CORPORATION\0";
        let model_off = make_off + make_bytes.len();
        let exif_ifd_off = (model_off + model.len() + 1) & !1;
        let exif_ifd_len = 2 + 12 + 4; // 18
        let mn_off = exif_ifd_off + exif_ifd_len;

        // Build Nikon Type 3 MakerNote (MM big-endian inside "Nikon\0\x02\x10\0\0")
        let mut mn = Vec::new();
        mn.extend_from_slice(b"Nikon\0\x02\x10\0\0");
        let tiff_start = mn.len(); // 10
        mn.extend_from_slice(b"MM\0*");
        mn.extend_from_slice(&8u32.to_be_bytes()); // IFD0 @ 8 relative to tiff_start
        mn.extend_from_slice(&1u16.to_be_bytes());
        let af_rel_off = 8 + 2 + 12 + 4; // 26
        mn.extend_from_slice(&0x00b7u16.to_be_bytes());
        mn.extend_from_slice(&7u16.to_be_bytes());
        mn.extend_from_slice(&(af_info2.len() as u32).to_be_bytes());
        mn.extend_from_slice(&(af_rel_off as u32).to_be_bytes());
        mn.extend_from_slice(&0u32.to_be_bytes());
        assert_eq!(mn.len() - tiff_start, af_rel_off);
        mn.extend_from_slice(af_info2);

        tiff.resize(mn_off + mn.len(), 0);
        tiff[make_off..make_off + make_bytes.len()].copy_from_slice(make_bytes);
        tiff[model_off..model_off + model.len()].copy_from_slice(model);

        tiff[ifd0_off..ifd0_off + 2].copy_from_slice(&4u16.to_le_bytes());
        let mut cur = Vec::new();
        push_ifd_entry(&mut cur, 0x010f, 2, make_bytes.len() as u32, make_off as u32);
        push_ifd_entry(&mut cur, 0x0110, 2, model.len() as u32, model_off as u32);
        push_ifd_entry(&mut cur, 0x0112, 3, 1, orient as u32);
        push_ifd_entry(&mut cur, 0x8769, 4, 1, exif_ifd_off as u32);
        cur.extend_from_slice(&0u32.to_le_bytes());
        tiff[ifd0_off + 2..ifd0_off + 2 + cur.len()].copy_from_slice(&cur);

        tiff[exif_ifd_off..exif_ifd_off + 2].copy_from_slice(&1u16.to_le_bytes());
        let mut ebuf = Vec::new();
        push_ifd_entry(&mut ebuf, 0x927c, 7, mn.len() as u32, mn_off as u32);
        ebuf.extend_from_slice(&0u32.to_le_bytes());
        tiff[exif_ifd_off + 2..exif_ifd_off + 2 + ebuf.len()].copy_from_slice(&ebuf);

        tiff[mn_off..mn_off + mn.len()].copy_from_slice(&mn);
        tiff
    }

    #[test]
    fn test_nikon_af_info2_v0300_v0400_v0100_and_orientation() {
        let put_be16 = |buf: &mut [u8], off: usize, val: u16| {
            buf[off..off + 2].copy_from_slice(&val.to_be_bytes());
        };

        // 1. Nikon Z6 II (V0300): AFImage=6048x4024, pos=(4536, 1006) -> (0.75, 0.25), Orient=1
        let mut v0300 = vec![0u8; 0x3a];
        v0300[0..4].copy_from_slice(b"0300");
        v0300[6] = 8;
        v0300[7] = 1; // AFCoordinatesAvailable = 1
        put_be16(&mut v0300, 0x2a, 6048);
        put_be16(&mut v0300, 0x2c, 4024);
        put_be16(&mut v0300, 0x2e, 4536);
        put_be16(&mut v0300, 0x30, 1006);
        put_be16(&mut v0300, 0x32, 300);
        put_be16(&mut v0300, 0x34, 200);
        let tiff3 = build_nikon_test_tiff(1, b"NIKON Z 6_2\0", &v0300);
        let res3 = parse_focus_from_tiff(&tiff3, None, None).unwrap();
        assert_eq!(res3.source.as_deref(), Some("Nikon MakerNotes"));
        assert_eq!(res3.boxes.len(), 1);
        assert!(((res3.boxes[0].x + res3.boxes[0].w * 0.5) - 0.75).abs() < 0.01);
        assert!(((res3.boxes[0].y + res3.boxes[0].h * 0.5) - 0.25).abs() < 0.01);

        // 2. Nikon Z8 (V0400): pos=(2064, 2752) -> unoriented (0.25, 0.5), Orient=6 -> visual ~(0.5, 0.25)
        let mut v0400 = vec![0u8; 0x4c];
        v0400[0..4].copy_from_slice(b"0400");
        v0400[5] = 207; // 3D-tracking
        v0400[7] = 1;   // AFCoordinatesAvailable = 1
        put_be16(&mut v0400, 0x3e, 8256);
        put_be16(&mut v0400, 0x40, 5504);
        put_be16(&mut v0400, 0x42, 2064);
        put_be16(&mut v0400, 0x44, 2752);
        put_be16(&mut v0400, 0x46, 400);
        put_be16(&mut v0400, 0x48, 400);
        v0400[0x4a] = 1; // FocusResult = Focus
        let tiff4 = build_nikon_test_tiff(6, b"NIKON Z 8\0", &v0400);
        let res4 = parse_focus_from_tiff(&tiff4, None, None).unwrap();
        assert_eq!(res4.source.as_deref(), Some("Nikon MakerNotes"));
        assert!(res4.af_area_mode.as_deref().unwrap().contains("3D-tracking"));
        assert!(res4.boxes[0].in_focus);
        assert!(((res4.boxes[0].x + res4.boxes[0].w * 0.5) - 0.50).abs() < 0.02);
        assert!(((res4.boxes[0].y + res4.boxes[0].h * 0.5) - 0.25).abs() < 0.02);

        // 3. Nikon D750 (V0100) 51-pt OVF: PrimaryAFPoint=1 (Center C6) -> (0.5, 0.5)
        let mut v0100_ovf = vec![0u8; 0x1e];
        v0100_ovf[0..4].copy_from_slice(b"0100");
        v0100_ovf[4] = 0; // Phase Detect OVF
        v0100_ovf[6] = 1; // 51-point
        v0100_ovf[7] = 1; // C6 (Center)
        let tiff_ovf = build_nikon_test_tiff(1, b"NIKON D750\0", &v0100_ovf);
        let res_ovf = parse_focus_from_tiff(&tiff_ovf, None, None).unwrap();
        assert_eq!(res_ovf.source.as_deref(), Some("Nikon MakerNotes"));
        assert!(((res_ovf.boxes[0].x + res_ovf.boxes[0].w * 0.5) - 0.50).abs() < 0.01);
        assert!(((res_ovf.boxes[0].y + res_ovf.boxes[0].h * 0.5) - 0.50).abs() < 0.01);

        // 4. Nikon D750 (V0100) Live View Contrast Detect: pos=(3008, 2008) in 6016x4016 -> (0.5, 0.5)
        let mut v0100_lv = vec![0u8; 0x20];
        v0100_lv[0..4].copy_from_slice(b"0100");
        v0100_lv[4] = 1; // Contrast Detect Live View
        put_be16(&mut v0100_lv, 0x10, 6016);
        put_be16(&mut v0100_lv, 0x12, 4016);
        put_be16(&mut v0100_lv, 0x14, 3008);
        put_be16(&mut v0100_lv, 0x16, 2008);
        put_be16(&mut v0100_lv, 0x18, 400);
        put_be16(&mut v0100_lv, 0x1a, 300);
        v0100_lv[0x1c] = 1;
        let tiff_lv = build_nikon_test_tiff(1, b"NIKON D750\0", &v0100_lv);
        let res_lv = parse_focus_from_tiff(&tiff_lv, None, None).unwrap();
        assert_eq!(res_lv.source.as_deref(), Some("Nikon MakerNotes"));
        assert!(((res_lv.boxes[0].x + res_lv.boxes[0].w * 0.5) - 0.50).abs() < 0.01);
        assert!(((res_lv.boxes[0].y + res_lv.boxes[0].h * 0.5) - 0.50).abs() < 0.01);
    }

    #[test]
    fn test_nikon_large_makernote_over_64kb_z8_little_endian() {
        let mut v0400 = vec![0u8; 80];
        v0400[0..4].copy_from_slice(b"0400");
        v0400[4] = 2;
        v0400[5] = 197; // Auto-Area
        v0400[7] = 1; // AFCoordinatesAvailable = 1
        v0400[0x3e..0x40].copy_from_slice(&8256u16.to_le_bytes());
        v0400[0x40..0x42].copy_from_slice(&5504u16.to_le_bytes());
        v0400[0x42..0x44].copy_from_slice(&3182u16.to_le_bytes());
        v0400[0x44..0x46].copy_from_slice(&1587u16.to_le_bytes());
        v0400[0x46..0x48].copy_from_slice(&196u16.to_le_bytes());
        v0400[0x48..0x4a].copy_from_slice(&196u16.to_le_bytes());
        v0400[0x4a] = 1;

        // Build >180KB Nikon Type 3 MakerNote with Little-Endian inner TIFF (matching Z8/Zf NEF)
        let mut mn = Vec::new();
        mn.extend_from_slice(b"Nikon\0\x02\x11\0\0");
        let tiff_start = mn.len(); // 10
        mn.extend_from_slice(b"II*\0");
        mn.extend_from_slice(&8u32.to_le_bytes());
        mn.extend_from_slice(&1u16.to_le_bytes());
        let af_rel_off = 8 + 2 + 12 + 4; // 26
        mn.extend_from_slice(&0x00b7u16.to_le_bytes());
        mn.extend_from_slice(&7u16.to_le_bytes());
        mn.extend_from_slice(&(v0400.len() as u32).to_le_bytes());
        mn.extend_from_slice(&(af_rel_off as u32).to_le_bytes());
        mn.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(mn.len() - tiff_start, af_rel_off);
        mn.extend_from_slice(&v0400);
        // Pad MakerNote past 180 KB (> 65_536 limit)
        mn.resize(185_000, 0);

        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II*\0");
        tiff.extend_from_slice(&8u32.to_le_bytes());
        let ifd0_off = 8usize;
        let ifd0_len = 2 + 4 * 12 + 4;
        let make_off = ifd0_off + ifd0_len;
        let make_bytes = b"NIKON CORPORATION\0";
        let model_off = make_off + make_bytes.len();
        let model_bytes = b"NIKON Z 8\0";
        let exif_ifd_off = (model_off + model_bytes.len() + 1) & !1;
        let exif_ifd_len = 2 + 12 + 4;
        let mn_off = exif_ifd_off + exif_ifd_len;

        tiff.resize(mn_off + mn.len(), 0);
        tiff[make_off..make_off + make_bytes.len()].copy_from_slice(make_bytes);
        tiff[model_off..model_off + model_bytes.len()].copy_from_slice(model_bytes);

        tiff[ifd0_off..ifd0_off + 2].copy_from_slice(&4u16.to_le_bytes());
        let mut cur = Vec::new();
        push_ifd_entry(&mut cur, 0x010f, 2, make_bytes.len() as u32, make_off as u32);
        push_ifd_entry(&mut cur, 0x0110, 2, model_bytes.len() as u32, model_off as u32);
        push_ifd_entry(&mut cur, 0x0112, 3, 1, 1);
        push_ifd_entry(&mut cur, 0x8769, 4, 1, exif_ifd_off as u32);
        cur.extend_from_slice(&0u32.to_le_bytes());
        tiff[ifd0_off + 2..ifd0_off + 2 + cur.len()].copy_from_slice(&cur);

        tiff[exif_ifd_off..exif_ifd_off + 2].copy_from_slice(&1u16.to_le_bytes());
        let mut ebuf = Vec::new();
        push_ifd_entry(&mut ebuf, 0x927c, 7, mn.len() as u32, mn_off as u32);
        ebuf.extend_from_slice(&0u32.to_le_bytes());
        tiff[exif_ifd_off + 2..exif_ifd_off + 2 + ebuf.len()].copy_from_slice(&ebuf);
        tiff[mn_off..mn_off + mn.len()].copy_from_slice(&mn);

        let res = parse_focus_from_tiff(&tiff, None, None).unwrap();
        assert_eq!(res.source.as_deref(), Some("Nikon MakerNotes"));
        assert!(res.af_area_mode.as_deref().unwrap().contains("Auto-Area"));
        assert_eq!(res.boxes.len(), 1);
        assert!(res.boxes[0].in_focus);
        let cx = res.boxes[0].x + res.boxes[0].w * 0.5;
        let cy = res.boxes[0].y + res.boxes[0].h * 0.5;
        assert!((cx - (3182.0 / 8256.0)).abs() < 0.01);
        assert!((cy - (1587.0 / 5504.0)).abs() < 0.01);
    }

    #[test]
    fn test_nikon_d850_153pt_v0101_primary_and_mask() {
        // Primary 153pt mapping: 1=E9 center, 37=E7 left, 64=E14 right, 102=C6 upper-left
        let mut v0101 = vec![0u8; 84];
        v0101[0..4].copy_from_slice(b"0101");
        v0101[4] = 0; // OVF Phase Detect
        v0101[5] = 8; // Dynamic/Single OVF
        v0101[6] = 7; // 153-point schema
        v0101[0x44] = 37; // E7 (row 4, col 6)
        let res37 = parse_focus_from_tiff(&build_nikon_test_tiff(1, b"NIKON D850\0", &v0101), None, None).unwrap();
        assert_eq!(res37.source.as_deref(), Some("Nikon MakerNotes"));
        let cx37 = res37.boxes[0].x + res37.boxes[0].w * 0.5;
        let cy37 = res37.boxes[0].y + res37.boxes[0].h * 0.5;
        assert!(cx37 < 0.5 && (cy37 - 0.5).abs() < 0.02);

        v0101[0x44] = 64; // E14 (row 4, col 13)
        let res64 = parse_focus_from_tiff(&build_nikon_test_tiff(1, b"NIKON D850\0", &v0101), None, None).unwrap();
        let cx64 = res64.boxes[0].x + res64.boxes[0].w * 0.5;
        assert!(cx64 > 0.65);

        v0101[0x44] = 102; // C6 (row 2, col 5)
        let res102 = parse_focus_from_tiff(&build_nikon_test_tiff(1, b"NIKON D850\0", &v0101), None, None).unwrap();
        let cx102 = res102.boxes[0].x + res102.boxes[0].w * 0.5;
        let cy102 = res102.boxes[0].y + res102.boxes[0].h * 0.5;
        assert!(cx102 < 0.45 && cy102 < 0.45);

        // Bitmask fallback at 0x30 when PrimaryAFPoint=0 (point 37 -> byte 4 bit 4 = 0x10 at 0x34)
        v0101[0x44] = 0;
        v0101[0x34] = 0x10;
        let res_mask = parse_focus_from_tiff(&build_nikon_test_tiff(1, b"NIKON D850\0", &v0101), None, None).unwrap();
        assert_eq!(res_mask.boxes.len(), 1);
        let cxm = res_mask.boxes[0].x + res_mask.boxes[0].w * 0.5;
        assert!((cxm - cx37).abs() < 0.001);
    }

    #[test]
    fn test_malformed_cr3_iso_box_64bit_overflow_safe() {
        let mut cr3 = Vec::new();
        // Valid ftyp box (16 bytes) so off > 0 when hitting malformed 64-bit box
        cr3.extend_from_slice(&16u32.to_be_bytes());
        cr3.extend_from_slice(b"ftyp");
        cr3.extend_from_slice(b"crx \0\0\0\0");
        // Malformed moov box with size32=1 and u64::MAX - 4 (would wrap on off + box_size)
        cr3.extend_from_slice(&1u32.to_be_bytes());
        cr3.extend_from_slice(b"moov");
        cr3.extend_from_slice(&(u64::MAX - 4).to_be_bytes());
        assert!(parse_cr3_focus(&cr3, Some(1)).is_none());

        // Truncated 64-bit box header (< 16 bytes remaining)
        let mut trunc = Vec::new();
        trunc.extend_from_slice(&1u32.to_be_bytes());
        trunc.extend_from_slice(b"moov");
        trunc.extend_from_slice(&[0u8; 4]);
        assert!(parse_cr3_focus(&trunc, Some(1)).is_none());
    }

    #[test]
    fn test_nikon_big_endian_11pt_bitmask_and_canon_i16_min_and_mn_relative_fallback() {
        // 1. RS-MEDIA-12: Big-Endian Nikon 11-pt (schema == 2) Center point = 0x0001 ([0x00, 0x01] BE)
        let mut af11 = vec![0u8; 0x10];
        af11[0..4].copy_from_slice(b"0100");
        af11[4] = 0; // Phase detect OVF
        af11[6] = 2; // 11-point schema
        af11[7] = 0; // PrimaryAFPoint unset -> bitmask fallback at 0x08..0x0a
        af11[8..10].copy_from_slice(&0x0001u16.to_be_bytes());
        let res11 = parse_focus_from_tiff(&build_nikon_test_tiff(1, b"NIKON D90\0", &af11), None, None).unwrap();
        let cx = res11.boxes[0].x + res11.boxes[0].w * 0.5;
        let cy = res11.boxes[0].y + res11.boxes[0].h * 0.5;
        assert!((cx - 0.50).abs() < 0.01, "expected Center x=0.50, got {}", cx);
        assert!((cy - 0.50).abs() < 0.01, "expected Center y=0.50, got {}", cy);

        // 2. RS-MEDIA-13: parse_canon_af_info handles i16::MIN width/height without debug panic
        let min_vals: Vec<i16> = vec![40, 1, 1, 1, 6000, 4000, 6000, 4000, i16::MIN, i16::MIN, 0, 0, 1, 1];
        let min_res = parse_canon_af_info(&min_vals, 1, "AFInfo2").unwrap();
        assert_eq!(min_res.boxes.len(), 1);

        // 3. RS-MEDIA-13: Sony MakerNote whose IFD header parses inside tiff_base, but ptr=26 is mn-relative
        let mut tiff = vec![0u8; 256];
        tiff[0..4].copy_from_slice(b"II*\0");
        tiff[4..8].copy_from_slice(&8u32.to_le_bytes());
        // Put misleading non-zero bytes at tiff[26..34] so tiff_base[26..] would fail or misread
        tiff[26..34].copy_from_slice(&[0u8, 0, 0, 0, 100, 0, 100, 0]);
        let ifd0_off = 8usize;
        let make_off = 60usize;
        tiff[make_off..make_off + 5].copy_from_slice(b"SONY\0");
        let exif_off = 70usize;
        let mn_off = 120usize;

        tiff[ifd0_off..ifd0_off + 2].copy_from_slice(&2u16.to_le_bytes());
        let mut cur = Vec::new();
        push_ifd_entry(&mut cur, 0x010f, 2, 5, make_off as u32);
        push_ifd_entry(&mut cur, 0x8769, 4, 1, exif_off as u32);
        cur.extend_from_slice(&0u32.to_le_bytes());
        tiff[ifd0_off + 2..ifd0_off + 2 + cur.len()].copy_from_slice(&cur);

        let mut mn = Vec::new();
        mn.extend_from_slice(b"SONY DSC \0\0\0");
        mn.extend_from_slice(&1u16.to_le_bytes());
        let mn_data_rel = 12 + 2 + 12 + 4; // 30 (mn-relative, < mn_off=120!)
        let mut mbuf = Vec::new();
        push_ifd_entry(&mut mbuf, 0x2027, 3, 4, mn_data_rel as u32);
        mbuf.extend_from_slice(&0u32.to_le_bytes());
        mn.extend_from_slice(&mbuf);
        for val in [6000u16, 4000u16, 1500u16, 2000u16] {
            mn.extend_from_slice(&val.to_le_bytes());
        }
        tiff.resize(mn_off + mn.len(), 0);
        tiff[mn_off..mn_off + mn.len()].copy_from_slice(&mn);

        tiff[exif_off..exif_off + 2].copy_from_slice(&1u16.to_le_bytes());
        let mut ebuf = Vec::new();
        push_ifd_entry(&mut ebuf, 0x927c, 7, mn.len() as u32, mn_off as u32);
        ebuf.extend_from_slice(&0u32.to_le_bytes());
        tiff[exif_off + 2..exif_off + 2 + ebuf.len()].copy_from_slice(&ebuf);

        let sony_res = parse_focus_from_tiff(&tiff, Some(1), None).unwrap();
        let scx = sony_res.boxes[0].x + sony_res.boxes[0].w * 0.5;
        let scy = sony_res.boxes[0].y + sony_res.boxes[0].h * 0.5;
        assert!((scx - 0.25).abs() < 0.02);
        assert!((scy - 0.50).abs() < 0.02);
    }

    #[test]
    fn test_exiftool_json_sony_0_1000_and_canon_plural_tags() {
        // 1. Sony Face1Position in 0..1000 normalized coords on a 6000x4000 image
        let sony_json: serde_json::Map<String, serde_json::Value> = serde_json::from_value(serde_json::json!({
            "Make": "SONY",
            "Orientation": 1,
            "ImageWidth": 6000,
            "ImageHeight": 4000,
            "FacesDetected": 1,
            "Face1Position": "200 300 200 150"
        }))
        .unwrap();
        let face_res = parse_exiftool_json_focus(&sony_json, None).unwrap();
        assert_eq!(face_res.boxes[0].kind, "face");
        assert!((face_res.boxes[0].x - 0.30).abs() < 0.005);
        assert!((face_res.boxes[0].y - 0.20).abs() < 0.005);
        assert!((face_res.boxes[0].w - 0.15).abs() < 0.005);
        assert!((face_res.boxes[0].h - 0.20).abs() < 0.005);

        // 2. Canon plural AFAreaXPositions / AFPointsInFocus
        let canon_json: serde_json::Map<String, serde_json::Value> = serde_json::from_value(serde_json::json!({
            "Make": "Canon",
            "Orientation": 1,
            "AFImageWidth": 6000,
            "AFImageHeight": 4000,
            "AFAreaWidths": "300 300",
            "AFAreaHeights": "300 300",
            "AFAreaXPositions": "0 1500",
            "AFAreaYPositions": "0 1000",
            "AFPointsInFocus": 1
        }))
        .unwrap();
        let canon_res = parse_exiftool_json_focus(&canon_json, None).unwrap();
        assert_eq!(canon_res.boxes.len(), 1);
        let ccx = canon_res.boxes[0].x + canon_res.boxes[0].w * 0.5;
        let ccy = canon_res.boxes[0].y + canon_res.boxes[0].h * 0.5;
        assert!((ccx - 0.75).abs() < 0.01);
        assert!((ccy - 0.25).abs() < 0.01);
    }

    #[test]
    fn test_orient_norm_rect_edge_boxes_all_orientations() {
        let edge_cases = [
            (0.0, 0.0, 0.001, 0.001),
            (0.997, 0.0, 0.003, 0.003),
            (0.0, 0.998, 0.02, 0.002),
            (0.997, 0.998, 0.003, 0.002),
            (1.0, 1.0, 0.01, 0.01),
            (0.999, 0.999, 0.0, 0.0),
            (0.995, 0.995, 0.005, 0.005),
            (f32::NAN, 0.999, f32::NAN, 0.001),
        ];
        for orient in 1..=8 {
            for &(x, y, w, h) in &edge_cases {
                let (ox, oy, ow, oh) = orient_norm_rect(x, y, w, h, orient);
                assert!(ox.is_finite() && (0.0..=0.995).contains(&ox), "orient={orient} ox={ox}");
                assert!(oy.is_finite() && (0.0..=0.995).contains(&oy), "orient={orient} oy={oy}");
                assert!(ow.is_finite() && (0.005..=1.0).contains(&ow), "orient={orient} ow={ow}");
                assert!(oh.is_finite() && (0.005..=1.0).contains(&oh), "orient={orient} oh={oh}");
                assert!(ox + ow <= 1.0 + 1e-5, "orient={orient} ox+ow={}", ox + ow);
                assert!(oy + oh <= 1.0 + 1e-5, "orient={orient} oy+oh={}", oy + oh);
            }

            let sony_edge_json: serde_json::Map<String, serde_json::Value> =
                serde_json::from_value(serde_json::json!({
                    "Make": "SONY",
                    "ImageWidth": 6000,
                    "ImageHeight": 4000,
                    "FacesDetected": 2,
                    "Face1Position": "0 997 3 3",
                    "Face2Position": "998 1000 2 2"
                }))
                .unwrap();
            let res = parse_exiftool_json_focus(&sony_edge_json, Some(orient)).unwrap();
            assert_eq!(res.boxes.len(), 2);
            for b in &res.boxes {
                assert!((0.0..=0.995).contains(&b.x));
                assert!((0.0..=0.995).contains(&b.y));
                assert!(b.w >= 0.005 && b.x + b.w <= 1.0 + 1e-5);
                assert!(b.h >= 0.005 && b.y + b.h <= 1.0 + 1e-5);
            }
        }
    }
}
