use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static XMP_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Default)]
pub struct XmpData {
    pub status: Option<String>,
    pub rating: Option<u8>,
    pub color_label: Option<String>,
    pub tags: Vec<String>,
    pub description: Option<String>,
}

pub fn find_existing_xmp_sidecar(base: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        // Probe directly, but retain the actual spelling of existing sidecars.
        let candidate = base.with_extension("xmp");
        if let Ok(real) = fs::canonicalize(&candidate) {
            if let Some(name) = real.file_name().filter(|n| {
                n.eq_ignore_ascii_case(candidate.file_name().unwrap_or_default())
            }) {
                if candidate.is_file() {
                    return Some(candidate.with_file_name(name));
                }
            }
        } else if !base.with_extension("XMP").is_file() {
            return None;
        }
    }
    let stem = base.file_stem()?;
    let stem_lower = stem.to_string_lossy().to_lowercase();
    let parent = match base.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    if let Ok(entries) = fs::read_dir(parent) {
        let mut exact_candidates: Vec<PathBuf> = Vec::new();
        let mut ci_candidates: Vec<PathBuf> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let ext_ok = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("xmp"));
            if !ext_ok || !path.is_file() {
                continue;
            }
            let Some(s) = path.file_stem() else {
                continue;
            };
            if s == stem {
                exact_candidates.push(path);
            } else if s.to_string_lossy().to_lowercase() == stem_lower {
                ci_candidates.push(path);
            }
        }
        let mut candidates = if !exact_candidates.is_empty() {
            exact_candidates
        } else {
            ci_candidates
        };
        if !candidates.is_empty() {
            candidates.sort_by(|a, b| {
                let a_lower = a.extension().and_then(|e| e.to_str()) == Some("xmp");
                let b_lower = b.extension().and_then(|e| e.to_str()) == Some("xmp");
                b_lower.cmp(&a_lower).then_with(|| a.cmp(b))
            });
            return candidates.into_iter().next();
        }
    }
    let lower = base.with_extension("xmp");
    if lower.is_file() {
        return Some(lower);
    }
    let upper = base.with_extension("XMP");
    if upper.is_file() {
        return Some(upper);
    }
    None
}

pub fn find_existing_xmp_for(
    jpg_path: Option<&str>,
    raw_path: Option<&str>,
    video_path: Option<&str>,
) -> Option<PathBuf> {
    for base in [raw_path, jpg_path, video_path].into_iter().flatten() {
        if let Some(found) = find_existing_xmp_sidecar(Path::new(base)) {
            return Some(found);
        }
    }
    None
}

pub fn is_alternate(id: &str) -> bool {
    id.rsplit('|').next().is_some_and(|part| part.starts_with("alt:"))
}

// Keep a same-stem video's review separate from a photo or another clip.
// A legacy unqualified sidecar is unambiguous only when the video stands alone.
pub(crate) fn video_shares_stem(video: &Path) -> bool {
    let Some(stem) = video.file_stem() else { return false };
    let current = video.extension().unwrap_or_default().to_string_lossy();
    let Some(dir) = video.parent() else { return false };
    let Ok(entries) = fs::read_dir(dir) else { return true };
    let stem = stem.to_string_lossy().to_lowercase();
    entries.flatten().any(|entry| {
        let other = entry.path();
        let Some(ext) = other.extension().and_then(|e| e.to_str()) else { return false };
        !ext.eq_ignore_ascii_case(&current)
            && [crate::IMAGE_EXTS, crate::RAW_EXTS, crate::VIDEO_EXTS]
                .iter().any(|exts| crate::is_ext_in(ext, exts))
            && other.file_stem().is_some_and(|s| s.to_string_lossy().to_lowercase() == stem)
            && other.is_file()
    })
}

fn named_sidecar(base: &str) -> PathBuf {
    let path = PathBuf::from(format!("{base}.xmp"));
    find_existing_xmp_sidecar(&path).unwrap_or(path)
}

pub fn item_sidecar(
    id: &str,
    jpg: Option<&str>,
    raw: Option<&str>,
    video: Option<&str>,
) -> Option<PathBuf> {
    if is_alternate(id) {
        return Some(named_sidecar(raw.or(jpg)?));
    }
    if let Some(v) = video {
        let named = named_sidecar(v);
        if named.is_file() || video_shares_stem(Path::new(v)) {
            return Some(named);
        }
    }
    let standard = xmp_path_for(jpg, raw, video)?;
    if !standard.is_file() && video.is_none() {
        // An alternate may have become the only file after a move.
        if let Some(named) = [raw, jpg].into_iter().flatten().map(named_sidecar).find(|p| p.is_file()) {
            return Some(named);
        }
    }
    Some(standard)
}

pub fn xmp_path_for(
    jpg_path: Option<&str>,
    raw_path: Option<&str>,
    video_path: Option<&str>,
) -> Option<PathBuf> {
    if let Some(existing) = find_existing_xmp_for(jpg_path, raw_path, video_path) {
        return Some(existing);
    }
    let base = raw_path.or(jpg_path).or(video_path)?;
    Some(Path::new(base).with_extension("xmp"))
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn unescape_xml(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

struct XmlAttrSpan {
    name_start: usize,
    val_start: usize,
    val_end: usize,
    span_end: usize,
}

fn find_xml_attr_span(attrs: &str, attr_name: &str) -> Option<XmlAttrSpan> {
    let mut i = 0usize;
    while i < attrs.len() {
        while let Some(ch) = attrs[i..].chars().next() {
            if !ch.is_whitespace() {
                break;
            }
            i += ch.len_utf8();
        }
        if i >= attrs.len() {
            break;
        }
        let name_start = i;
        while let Some(ch) = attrs[i..].chars().next() {
            if ch.is_whitespace() || ch == '=' || ch == '"' || ch == '\'' || ch == '/' || ch == '>' {
                break;
            }
            i += ch.len_utf8();
        }
        if i == name_start {
            if let Some(ch) = attrs[i..].chars().next() {
                i += ch.len_utf8();
            }
            continue;
        }
        let name = &attrs[name_start..i];
        let mut j = i;
        while let Some(ch) = attrs[j..].chars().next() {
            if !ch.is_whitespace() {
                break;
            }
            j += ch.len_utf8();
        }
        if let Some(after_eq) = attrs[j..].strip_prefix('=') {
            let eq_pos = j + 1;
            let ws_after_eq = after_eq.len() - after_eq.trim_start().len();
            let quote_pos = eq_pos + ws_after_eq;
            if let Some(quote) = attrs[quote_pos..]
                .chars()
                .next()
                .filter(|&q| q == '"' || q == '\'')
            {
                let val_start = quote_pos + quote.len_utf8();
                if let Some(end_rel) = attrs[val_start..].find(quote) {
                    let val_end = val_start + end_rel;
                    let span_end = val_end + quote.len_utf8();
                    if name == attr_name {
                        return Some(XmlAttrSpan {
                            name_start,
                            val_start,
                            val_end,
                            span_end,
                        });
                    }
                    i = span_end;
                    continue;
                }
                break;
            }
            i = quote_pos;
        }
    }
    None
}

fn skip_non_element_tag(after_lt: &str) -> Option<usize> {
    if after_lt.starts_with("!--") {
        return Some(after_lt.find("-->").map_or(after_lt.len(), |end| end + 3));
    }
    if after_lt.starts_with("![CDATA[") {
        return Some(after_lt.find("]]>").map_or(after_lt.len(), |end| end + 3));
    }
    if after_lt.starts_with('?') {
        return Some(after_lt.find("?>").map_or(after_lt.len(), |end| end + 2));
    }
    if after_lt.starts_with('!') {
        return Some(find_tag_open_end(after_lt).map_or(after_lt.len(), |(gt, _)| gt + 1));
    }
    None
}

fn read_attr_any(content: &str, names: &[&str]) -> Option<String> {
    for name in names {
        let mut rest = content;
        while let Some(lt) = rest.find('<') {
            let after_lt = &rest[lt + 1..];
            if let Some(skip) = skip_non_element_tag(after_lt) {
                rest = &after_lt[skip..];
                continue;
            }
            if after_lt.starts_with('/') {
                if let Some((gt_rel, _)) = find_tag_open_end(after_lt) {
                    rest = &after_lt[gt_rel + 1..];
                    continue;
                }
                break;
            }
            let Some((gt_rel, self_closing)) = find_tag_open_end(after_lt) else {
                break;
            };
            let tag_end = if self_closing {
                gt_rel.saturating_sub(1)
            } else {
                gt_rel
            };
            let tag_content = &after_lt[..tag_end];
            if let Some(ws_idx) = tag_content.find(char::is_whitespace) {
                if let Some(span) = find_xml_attr_span(&tag_content[ws_idx..], name) {
                    let raw_val = &tag_content[ws_idx..][span.val_start..span.val_end];
                    return Some(unescape_xml(raw_val.trim()));
                }
            }
            rest = &after_lt[gt_rel + 1..];
        }
    }
    None
}

fn find_tag_open_end(s: &str) -> Option<(usize, bool)> {
    let mut in_quote: Option<char> = None;
    let mut prev_char = '\0';
    for (idx, ch) in s.char_indices() {
        match in_quote {
            Some(q) => {
                if ch == q {
                    in_quote = None;
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    in_quote = Some(ch);
                } else if ch == '>' {
                    return Some((idx, prev_char == '/'));
                }
            }
        }
        prev_char = ch;
    }
    None
}

fn read_elem_any<'a>(content: &'a str, names: &[&str]) -> Option<&'a str> {
    for name in names {
        let open = format!("<{}", name);
        let close = format!("</{}>", name);
        let mut search_start = 0usize;
        while let Some(rel) = content[search_start..].find(&open) {
            let idx = search_start + rel;
            let after_name = &content[idx + open.len()..];
            if after_name
                .chars()
                .next()
                .is_some_and(|c| c == '>' || c == '/' || c.is_whitespace())
            {
                if let Some((gt_rel, self_closing)) = find_tag_open_end(after_name) {
                    if !self_closing {
                        let inner_start = &after_name[gt_rel + 1..];
                        if let Some(end_rel) = inner_start.find(&close) {
                            return Some(&inner_start[..end_rel]);
                        }
                    }
                    search_start = idx + open.len() + gt_rel + 1;
                    continue;
                }
            }
            search_start = idx + open.len();
        }
    }
    None
}

fn extract_li_values(block: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut rest = block;
    while let Some(open_idx) = rest.find("<rdf:li") {
        let after_open = &rest[open_idx..];
        let Some((gt_idx, self_closing)) = find_tag_open_end(after_open) else {
            break;
        };
        if self_closing {
            rest = &after_open[gt_idx + 1..];
            continue;
        }
        let content_start = &after_open[gt_idx + 1..];
        let Some(close_idx) = content_start.find("</rdf:li>") else {
            break;
        };
        let val = unescape_xml(content_start[..close_idx].trim());
        if !val.is_empty() {
            result.push(val);
        }
        rest = &content_start[close_idx + "</rdf:li>".len()..];
    }
    result
}

struct RdfLiEntry {
    lang: Option<String>,
    text: String,
    elem_start: usize,
    elem_end: usize,
    inner_start: Option<usize>,
    inner_end: Option<usize>,
    has_other_attrs: bool,
}

struct RdfAltSpan<'a> {
    alt_start: usize,
    alt_attrs: &'a str,
    alt_end: usize,
    close_start: Option<usize>,
    self_closing: bool,
    entries: Vec<RdfLiEntry>,
}

struct XmlElemSpan {
    open_start: usize,
    attrs_start: usize,
    attrs_end: usize,
    inner_start: usize,
    inner_end: usize,
    close_end: usize,
    self_closing: bool,
}

fn has_attrs_other_than_xml_lang(raw_attrs: &str) -> bool {
    let Some(lang_span) = find_xml_attr_span(raw_attrs, "xml:lang") else {
        return !raw_attrs.trim().is_empty();
    };
    let before = raw_attrs[..lang_span.name_start].trim();
    let after = raw_attrs[lang_span.span_end..].trim();
    !before.is_empty() || !after.is_empty()
}

fn extract_alt_li_span(block: &str) -> Option<RdfAltSpan<'_>> {
    let lead_ws = block.len() - block.trim_start().len();
    let trimmed = block.trim();
    if trimmed.is_empty() {
        return None;
    }
    let alt_open = "<rdf:Alt";
    let alt_pos_rel = trimmed.find(alt_open)?;
    if !trimmed[..alt_pos_rel].trim().is_empty()
        || !is_xml_tag_boundary(&trimmed[alt_pos_rel + alt_open.len()..])
    {
        return None;
    }
    let alt_start = lead_ws + alt_pos_rel;
    let alt_attrs_start = alt_start + alt_open.len();
    let (gt_rel, self_closing) = find_tag_open_end(&block[alt_attrs_start..])?;
    let alt_attrs_end = if self_closing {
        alt_attrs_start + gt_rel.saturating_sub(1)
    } else {
        alt_attrs_start + gt_rel
    };
    let alt_attrs = &block[alt_attrs_start..alt_attrs_end];
    let after_open_idx = alt_attrs_start + gt_rel + 1;
    if self_closing {
        if !block[after_open_idx..].trim().is_empty() {
            return None;
        }
        return Some(RdfAltSpan {
            alt_start,
            alt_attrs,
            alt_end: after_open_idx,
            close_start: None,
            self_closing: true,
            entries: Vec::new(),
        });
    }
    let close_alt = "</rdf:Alt>";
    let close_rel = block[after_open_idx..].rfind(close_alt)?;
    let close_start = after_open_idx + close_rel;
    let alt_end = close_start + close_alt.len();
    if !block[alt_end..].trim().is_empty() {
        return None;
    }
    let mut entries = Vec::new();
    let mut cursor = after_open_idx;
    while cursor < close_start {
        let ws = block[cursor..close_start].len() - block[cursor..close_start].trim_start().len();
        let elem_start = cursor + ws;
        if elem_start >= close_start {
            break;
        }
        let rest_trimmed = &block[elem_start..close_start];
        if !rest_trimmed.starts_with("<rdf:li")
            || !is_xml_tag_boundary(&rest_trimmed["<rdf:li".len()..])
        {
            return None;
        }
        let attrs_start = "<rdf:li".len();
        let (li_gt_rel, li_sc) = find_tag_open_end(&rest_trimmed[attrs_start..])?;
        let attrs_end = if li_sc {
            attrs_start + li_gt_rel.saturating_sub(1)
        } else {
            attrs_start + li_gt_rel
        };
        let raw_li_attrs = &rest_trimmed[attrs_start..attrs_end];
        let lang = find_xml_attr_span(raw_li_attrs, "xml:lang")
            .map(|span| unescape_xml(&raw_li_attrs[span.val_start..span.val_end]));
        let has_other_attrs = has_attrs_other_than_xml_lang(raw_li_attrs);
        if li_sc {
            let elem_len = attrs_start + li_gt_rel + 1;
            entries.push(RdfLiEntry {
                lang,
                text: String::new(),
                elem_start,
                elem_end: elem_start + elem_len,
                inner_start: None,
                inner_end: None,
                has_other_attrs,
            });
            cursor = elem_start + elem_len;
        } else {
            let content_start_rel = attrs_start + li_gt_rel + 1;
            let close_li = "</rdf:li>";
            let li_close_rel = rest_trimmed[content_start_rel..].find(close_li)?;
            let inner_text = &rest_trimmed[content_start_rel..content_start_rel + li_close_rel];
            if inner_text.contains('<') {
                return None;
            }
            let elem_len = content_start_rel + li_close_rel + close_li.len();
            entries.push(RdfLiEntry {
                lang,
                text: unescape_xml(inner_text.trim()),
                elem_start,
                elem_end: elem_start + elem_len,
                inner_start: Some(elem_start + content_start_rel),
                inner_end: Some(elem_start + content_start_rel + li_close_rel),
                has_other_attrs,
            });
            cursor = elem_start + elem_len;
        }
    }
    Some(RdfAltSpan {
        alt_start,
        alt_attrs,
        alt_end,
        close_start: Some(close_start),
        self_closing: false,
        entries,
    })
}

fn extract_alt_li_entries(block: &str) -> Option<Vec<RdfLiEntry>> {
    if block.trim().is_empty() {
        return Some(Vec::new());
    }
    extract_alt_li_span(block).map(|s| s.entries)
}

fn is_standard_color_label(val: &str) -> bool {
    matches!(
        val.trim().to_ascii_lowercase().as_str(),
        "red" | "yellow" | "green" | "blue" | "purple"
    )
}

fn is_x_default_lang(lang: Option<&str>) -> bool {
    lang.is_some_and(|l| l.trim().eq_ignore_ascii_case("x-default"))
}

fn collect_xml_elem_spans(body: &str, tag_name: &str) -> Vec<XmlElemSpan> {
    let open = format!("<{}", tag_name);
    let close = format!("</{}>", tag_name);
    let mut out = Vec::new();
    let mut search_from = 0usize;
    while search_from < body.len() {
        let Some(rel) = body[search_from..].find(&open) else {
            break;
        };
        let idx = search_from + rel;
        let attrs_start = idx + open.len();
        let after_name = &body[attrs_start..];
        if !is_xml_tag_boundary(after_name) {
            search_from = attrs_start;
            continue;
        }
        let Some((gt_rel, self_closing)) = find_tag_open_end(after_name) else {
            break;
        };
        if self_closing {
            let attrs_end = attrs_start + gt_rel.saturating_sub(1);
            let close_end = attrs_start + gt_rel + 1;
            out.push(XmlElemSpan {
                open_start: idx,
                attrs_start,
                attrs_end,
                inner_start: close_end,
                inner_end: close_end,
                close_end,
                self_closing: true,
            });
            search_from = close_end;
            continue;
        }
        let attrs_end = attrs_start + gt_rel;
        let inner_start = attrs_start + gt_rel + 1;
        let Some(close_rel) = body[inner_start..].find(&close) else {
            break;
        };
        let inner_end = inner_start + close_rel;
        let close_end = inner_end + close.len();
        out.push(XmlElemSpan {
            open_start: idx,
            attrs_start,
            attrs_end,
            inner_start,
            inner_end,
            close_end,
            self_closing: false,
        });
        search_from = close_end;
    }
    out
}

fn collect_xml_elem_inners<'a>(body: &'a str, tag_name: &str) -> Vec<&'a str> {
    collect_xml_elem_spans(body, tag_name)
        .into_iter()
        .filter(|s| !s.self_closing)
        .map(|s| &body[s.inner_start..s.inner_end])
        .collect()
}

fn strip_element_line_range(s: &str, start: usize, end: usize) -> (usize, usize) {
    let mut cut_start = start;
    while cut_start > 0 {
        let b = s.as_bytes()[cut_start - 1];
        if b == b' ' || b == b'\t' {
            cut_start -= 1;
        } else {
            break;
        }
    }
    let at_line_start = cut_start == 0 || s.as_bytes()[cut_start - 1] == b'\n';
    let mut cut_end = end;
    if at_line_start {
        if s[cut_end..].starts_with("\r\n") {
            cut_end += 2;
        } else if s[cut_end..].starts_with('\n') {
            cut_end += 1;
        } else {
            cut_start = start;
        }
    } else {
        cut_start = start;
    }
    (cut_start, cut_end)
}

fn patch_dc_description_elem_in_place(elem_xml: &str, span: &XmlElemSpan, new_desc: &str) -> Option<String> {
    let desc_attrs = &elem_xml[span.attrs_start..span.attrs_end];
    if span.self_closing {
        if !desc_attrs.trim().is_empty() {
            // Refuse to discard attributes on a self-closing <dc:description .../>
            return None;
        }
        return if new_desc.trim().is_empty() {
            Some(elem_xml[span.open_start..span.close_end].to_string())
        } else {
            Some(format!(
                "<dc:description>\n        <rdf:Alt>\n          <rdf:li xml:lang=\"x-default\">{}</rdf:li>\n        </rdf:Alt>\n      </dc:description>",
                escape_xml(new_desc)
            ))
        };
    }

    let inner = &elem_xml[span.inner_start..span.inner_end];
    let alt = extract_alt_li_span(inner)?;
    let default_indices: Vec<usize> = alt
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| is_x_default_lang(e.lang.as_deref()))
        .map(|(i, _)| i)
        .collect();
    if default_indices.len() > 1 {
        // Refuse to silently drop duplicate x-default entries.
        return None;
    }

    let mut next_inner = inner.to_string();
    if let Some(&def_i) = default_indices.first() {
        let entry = &alt.entries[def_i];
        if entry.has_other_attrs {
            // Refuse to drop custom attributes attached to the x-default <rdf:li>.
            return None;
        }
        if new_desc.trim().is_empty() {
            let remaining = alt.entries.len() - 1;
            if remaining == 0 && desc_attrs.trim().is_empty() && alt.alt_attrs.trim().is_empty() {
                return Some(String::new());
            }
            let (cut_s, cut_e) = strip_element_line_range(inner, entry.elem_start, entry.elem_end);
            next_inner.replace_range(cut_s..cut_e, "");
        } else if let (Some(is), Some(ie)) = (entry.inner_start, entry.inner_end) {
            next_inner.replace_range(is..ie, &escape_xml(new_desc));
        } else {
            let repl = format!(
                "<rdf:li xml:lang=\"x-default\">{}</rdf:li>",
                escape_xml(new_desc)
            );
            next_inner.replace_range(entry.elem_start..entry.elem_end, &repl);
        }
    } else if new_desc.trim().is_empty() {
        return Some(elem_xml[span.open_start..span.close_end].to_string());
    } else {
        let new_li = format!("          <rdf:li xml:lang=\"x-default\">{}</rdf:li>\n", escape_xml(new_desc));
        if alt.self_closing {
            let expanded = format!("<rdf:Alt{}>\n{}        </rdf:Alt>", alt.alt_attrs, new_li);
            next_inner.replace_range(alt.alt_start..alt.alt_end, &expanded);
        } else {
            let close_start = alt.close_start?;
            let insert_at = if close_start > 0 && inner.as_bytes()[close_start - 1] != b'\n' {
                let prefix_nl = format!("\n{}", new_li);
                next_inner.insert_str(close_start, &prefix_nl);
                None
            } else {
                Some(close_start)
            };
            if let Some(at) = insert_at {
                // Keep indentation right before </rdf:Alt>
                let line_start = inner[..at].rfind('\n').map(|p| p + 1).unwrap_or(0);
                let before_close = &inner[line_start..at];
                if before_close.bytes().all(|b| b == b' ' || b == b'\t') {
                    next_inner.insert_str(line_start, &new_li);
                } else {
                    next_inner.insert_str(at, &new_li);
                }
            }
        }
    }

    let mut out = String::with_capacity(elem_xml.len() + 64);
    out.push_str(&elem_xml[span.open_start..span.inner_start]);
    out.push_str(&next_inner);
    out.push_str(&elem_xml[span.inner_end..span.close_end]);
    Some(out)
}

fn read_x_default_from_desc_spans(body: &str, spans: &[XmlElemSpan]) -> Option<Option<String>> {
    let mut found: Option<String> = None;
    for sp in spans {
        if sp.self_closing {
            continue;
        }
        let inner = &body[sp.inner_start..sp.inner_end];
        let alt = extract_alt_li_span(inner)?;
        for entry in alt.entries {
            if is_x_default_lang(entry.lang.as_deref()) {
                if found.is_some() {
                    return None;
                }
                found = Some(entry.text);
            }
        }
    }
    Some(found)
}

fn format_creator_xml(creator: Option<&str>) -> String {
    creator
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            format!(
                "      <dc:creator>\n        <rdf:Seq>\n          <rdf:li>{}</rdf:li>\n        </rdf:Seq>\n      </dc:creator>\n",
                escape_xml(s)
            )
        })
        .unwrap_or_default()
}

fn format_rights_xml(rights: Option<&str>) -> String {
    rights
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            format!(
                "      <dc:rights>\n        <rdf:Alt>\n          <rdf:li xml:lang=\"x-default\">{}</rdf:li>\n        </rdf:Alt>\n      </dc:rights>\n",
                escape_xml(s)
            )
        })
        .unwrap_or_default()
}

fn patch_xmp_stamp_only(
    existing_xml: &str,
    creator_xml: &str,
    rights_xml: &str,
    headline: Option<&str>,
) -> Option<String> {
    let clean_headline = headline.map(str::trim).filter(|s| !s.is_empty());
    if creator_xml.is_empty() && rights_xml.is_empty() && clean_headline.is_none() {
        return Some(existing_xml.to_string());
    }
    let first_span = find_rdf_description_span(existing_xml, 0)?;

    let before_desc = &existing_xml[..first_span.open_start];
    let mut attrs = existing_xml[first_span.attrs_start..first_span.attrs_end].to_string();
    let mut body = existing_xml[first_span.body_start..first_span.body_end].to_string();

    if let Some(hl) = clean_headline {
        ensure_xmlns(
            &mut attrs,
            before_desc,
            "xmlns:photoshop",
            "http://ns.adobe.com/photoshop/1.0/",
        );
        remove_xml_elem(&mut body, "photoshop:Headline");
        set_xml_attr(&mut attrs, "photoshop:Headline", hl);
    }
    if !creator_xml.is_empty() {
        ensure_xmlns(&mut attrs, before_desc, "xmlns:dc", "http://purl.org/dc/elements/1.1/");
        remove_xml_attr(&mut attrs, "dc:creator");
        replace_or_append_xml_elem(&mut body, "dc:creator", creator_xml);
    }
    if !rights_xml.is_empty() {
        ensure_xmlns(&mut attrs, before_desc, "xmlns:dc", "http://purl.org/dc/elements/1.1/");
        remove_xml_attr(&mut attrs, "dc:rights");
        replace_or_append_xml_elem(&mut body, "dc:rights", rights_xml);
    }

    let mut out = String::with_capacity(existing_xml.len() + 256);
    out.push_str(before_desc);
    out.push_str("<rdf:Description");
    out.push_str(&attrs);
    if body.trim().is_empty() && first_span.self_closing {
        out.push_str("/>");
    } else {
        out.push('>');
        if !body.is_empty() && !body.starts_with('\n') && !body.starts_with("\r\n") {
            out.push('\n');
        }
        out.push_str(&body);
        if !body.is_empty() && !body.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("    </rdf:Description>");
    }

    let rdf_end_limit = find_rdf_end_limit(existing_xml, first_span.close_end);
    let mut cursor = first_span.close_end;
    while cursor < rdf_end_limit {
        let Some(sib) = find_rdf_description_span(&existing_xml[..rdf_end_limit], cursor) else {
            break;
        };
        out.push_str(&existing_xml[cursor..sib.open_start]);

        let mut sib_attrs = existing_xml[sib.attrs_start..sib.attrs_end].to_string();
        let mut sib_body = existing_xml[sib.body_start..sib.body_end].to_string();

        if clean_headline.is_some() {
            remove_xml_elem(&mut sib_body, "photoshop:Headline");
            remove_xml_attr(&mut sib_attrs, "photoshop:Headline");
        }
        if !creator_xml.is_empty() {
            remove_xml_elem(&mut sib_body, "dc:creator");
            remove_xml_attr(&mut sib_attrs, "dc:creator");
        }
        if !rights_xml.is_empty() {
            remove_xml_elem(&mut sib_body, "dc:rights");
            remove_xml_attr(&mut sib_attrs, "dc:rights");
        }

        out.push_str("<rdf:Description");
        out.push_str(&sib_attrs);
        if sib.self_closing || sib_body.trim().is_empty() {
            out.push_str("/>");
        } else {
            out.push('>');
            out.push_str(&sib_body);
            out.push_str("</rdf:Description>");
        }
        cursor = sib.close_end;
    }

    out.push_str(&existing_xml[cursor..]);
    Some(out)
}

pub fn read_xmp_str(content: &str) -> XmpData {
    let mut data = XmpData::default();

    let rating = read_attr_any(content, &["xmp:Rating", "xap:Rating"]).or_else(|| {
        read_elem_any(content, &["xmp:Rating", "xap:Rating"]).map(|s| unescape_xml(s.trim()))
    });

    if let Some(r) = rating {
        match r.as_str() {
            "5" | "4" | "3" | "2" | "1" => {
                if let Ok(num) = r.parse::<u8>() {
                    data.rating = Some(num);
                }
                data.status = Some("keep".to_string());
            }
            "-1" => data.status = Some("reject".to_string()),
            _ => {}
        }
    }

    let label = read_attr_any(content, &["xmp:Label", "xap:Label"]).or_else(|| {
        read_elem_any(content, &["xmp:Label", "xap:Label"]).map(|s| unescape_xml(s.trim()))
    });
    if let Some(lb) = label {
        let low = lb.to_lowercase();
        if matches!(low.as_str(), "red" | "yellow" | "green" | "blue" | "purple") {
            data.color_label = Some(low);
        }
    }

    if let Some(subject_block) = read_elem_any(content, &["dc:subject"]) {
        data.tags = extract_li_values(subject_block);
    }

    if let Some(desc_block) = read_elem_any(content, &["dc:description"]) {
        if let Some(entries) = extract_alt_li_entries(desc_block) {
            let chosen = entries
                .iter()
                .find(|e| is_x_default_lang(e.lang.as_deref()) && !e.text.is_empty())
                .or_else(|| entries.iter().find(|e| !e.text.is_empty()));
            if let Some(entry) = chosen {
                data.description = Some(entry.text.clone());
            }
        } else {
            let vals = extract_li_values(desc_block);
            if let Some(first) = vals.into_iter().next() {
                data.description = Some(first);
            }
        }
    }

    data
}

pub fn read_xmp(path: &Path) -> Option<XmpData> {
    let content = fs::read_to_string(path).ok()?;
    Some(read_xmp_str(&content))
}

fn capitalize_color_label(color: &str) -> &'static str {
    match color.trim().to_lowercase().as_str() {
        "red" => "Red",
        "yellow" => "Yellow",
        "green" => "Green",
        "blue" => "Blue",
        "purple" => "Purple",
        _ => "",
    }
}

pub fn write_xmp(
    path: &Path,
    status: &str,
    rating: u8,
    color_label: &str,
    tags: &[String],
    description: &str,
) -> Result<(), String> {
    write_xmp_with_meta(path, status, rating, color_label, tags, description, None, None, None)
}

fn remove_xml_attr(attrs: &mut String, attr_name: &str) {
    while let Some(span) = find_xml_attr_span(attrs, attr_name) {
        let cut_start = attrs[..span.name_start]
            .trim_end_matches(char::is_whitespace)
            .len();
        attrs.replace_range(cut_start..span.span_end, "");
    }
}

fn set_xml_attr(attrs: &mut String, attr_name: &str, val: &str) {
    remove_xml_attr(attrs, attr_name);
    if !attrs.ends_with(char::is_whitespace) {
        attrs.push(' ');
    }
    attrs.push_str(&format!("{}=\"{}\"", attr_name, escape_xml(val)));
}

fn has_xmlns(attrs: &str, before: &str, xmlns_name: &str) -> bool {
    if find_xml_attr_span(attrs, xmlns_name).is_some() {
        return true;
    }
    let mut rest = before;
    while let Some(lt) = rest.find('<') {
        let after_lt = &rest[lt + 1..];
        if let Some(skip) = skip_non_element_tag(after_lt) {
            rest = &after_lt[skip..];
            continue;
        }
        if after_lt.starts_with('/') {
            if let Some((gt_rel, _)) = find_tag_open_end(after_lt) {
                rest = &after_lt[gt_rel + 1..];
                continue;
            }
            break;
        }
        let Some((gt_rel, self_closing)) = find_tag_open_end(after_lt) else {
            break;
        };
        if !self_closing {
            let tag_content = &after_lt[..gt_rel];
            if let Some(ws_idx) = tag_content.find(char::is_whitespace) {
                if find_xml_attr_span(&tag_content[ws_idx..], xmlns_name).is_some() {
                    return true;
                }
            }
        }
        rest = &after_lt[gt_rel + 1..];
    }
    false
}

fn ensure_xmlns(attrs: &mut String, before: &str, xmlns_name: &str, uri: &str) {
    if !has_xmlns(attrs, before, xmlns_name) {
        if !attrs.ends_with(char::is_whitespace) {
            attrs.push(' ');
        }
        attrs.push_str(&format!("{}=\"{}\"", xmlns_name, uri));
    }
}

fn remove_xml_elem(body: &mut String, tag_name: &str) {
    let open = format!("<{}", tag_name);
    let close = format!("</{}>", tag_name);
    let mut search_from = 0usize;
    while search_from < body.len() {
        let Some(rel) = body[search_from..].find(&open) else {
            break;
        };
        let idx = search_from + rel;
        let after_name = &body[idx + open.len()..];
        let valid_boundary = after_name
            .chars()
            .next()
            .is_some_and(|c| c == '>' || c == '/' || c.is_whitespace());
        if !valid_boundary {
            search_from = idx + open.len();
            continue;
        }
        let Some((gt_rel, self_closing)) = find_tag_open_end(after_name) else {
            break;
        };
        let remove_end = if self_closing {
            idx + open.len() + gt_rel + 1
        } else {
            let inner_start = idx + open.len() + gt_rel + 1;
            let Some(close_rel) = body[inner_start..].find(&close) else {
                break;
            };
            inner_start + close_rel + close.len()
        };
        // Trim leading horizontal spaces on the opening line and single trailing newline
        let line_start = body[..idx]
            .rfind('\n')
            .map(|p| p + 1)
            .unwrap_or(0);
        let cut_start = if body[line_start..idx].chars().all(|c| c == ' ' || c == '\t') {
            line_start
        } else {
            idx
        };
        let mut cut_end = remove_end;
        if body[cut_end..].starts_with("\r\n") {
            cut_end += 2;
        } else if body[cut_end..].starts_with('\n') {
            cut_end += 1;
        }
        body.replace_range(cut_start..cut_end, "");
        search_from = cut_start;
    }
}

fn replace_or_append_xml_elem(body: &mut String, tag_name: &str, new_block: &str) {
    remove_xml_elem(body, tag_name);
    if !new_block.is_empty() {
        if !body.is_empty() && !body.ends_with('\n') {
            body.push('\n');
        }
        body.push_str(new_block);
    }
}

struct RdfDescSpan {
    open_start: usize,
    attrs_start: usize,
    attrs_end: usize,
    body_start: usize,
    body_end: usize,
    close_end: usize,
    self_closing: bool,
}

fn is_xml_tag_boundary(after_name: &str) -> bool {
    after_name
        .chars()
        .next()
        .is_some_and(|c| c == '>' || c == '/' || c.is_whitespace())
}

fn find_rdf_description_span(xml: &str, start_from: usize) -> Option<RdfDescSpan> {
    let open_kw = "<rdf:Description";
    let close_kw = "</rdf:Description";
    let mut pos = start_from;
    let mut found_open: Option<(usize, usize, usize, bool)> = None;

    while pos < xml.len() {
        let Some(rel) = xml[pos..].find('<') else {
            break;
        };
        let lt = pos + rel;
        let after_lt = &xml[lt + 1..];
        if let Some(skip) = skip_non_element_tag(after_lt) {
            pos = lt + 1 + skip;
            continue;
        }
        if after_lt.starts_with('/') {
            let (gt_rel, _) = find_tag_open_end(after_lt)?;
            pos = lt + 1 + gt_rel + 1;
            continue;
        }
        if xml[lt..].starts_with(open_kw) && is_xml_tag_boundary(&xml[lt + open_kw.len()..]) {
            let attrs_start = lt + open_kw.len();
            let (gt_rel, self_closing) = find_tag_open_end(&xml[attrs_start..])?;
            let gt_abs = attrs_start + gt_rel;
            found_open = Some((lt, attrs_start, gt_abs, self_closing));
            break;
        }
        let (gt_rel, _) = find_tag_open_end(after_lt)?;
        pos = lt + 1 + gt_rel + 1;
    }

    let (open_start, attrs_start, gt_abs, self_closing) = found_open?;
    if self_closing {
        return Some(RdfDescSpan {
            open_start,
            attrs_start,
            attrs_end: gt_abs.saturating_sub(1),
            body_start: gt_abs + 1,
            body_end: gt_abs + 1,
            close_end: gt_abs + 1,
            self_closing: true,
        });
    }

    let attrs_end = gt_abs;
    let body_start = gt_abs + 1;
    let mut depth = 1usize;
    let mut scan = body_start;
    while scan < xml.len() {
        let Some(rel) = xml[scan..].find('<') else {
            break;
        };
        let lt = scan + rel;
        let after_lt = &xml[lt + 1..];
        if let Some(skip) = skip_non_element_tag(after_lt) {
            scan = lt + 1 + skip;
            continue;
        }
        if xml[lt..].starts_with(close_kw)
            && xml[lt + close_kw.len()..]
                .chars()
                .next()
                .is_some_and(|c| c == '>' || c.is_whitespace())
        {
            let (gt_rel, _) = find_tag_open_end(&xml[lt + close_kw.len()..])?;
            let close_end = lt + close_kw.len() + gt_rel + 1;
            depth -= 1;
            if depth == 0 {
                return Some(RdfDescSpan {
                    open_start,
                    attrs_start,
                    attrs_end,
                    body_start,
                    body_end: lt,
                    close_end,
                    self_closing: false,
                });
            }
            scan = close_end;
            continue;
        }
        if xml[lt..].starts_with(open_kw) && is_xml_tag_boundary(&xml[lt + open_kw.len()..]) {
            let nested_attrs_start = lt + open_kw.len();
            let (gt_rel, nested_sc) = find_tag_open_end(&xml[nested_attrs_start..])?;
            if !nested_sc {
                depth += 1;
            }
            scan = nested_attrs_start + gt_rel + 1;
            continue;
        }
        let (gt_rel, _) = find_tag_open_end(after_lt)?;
        scan = lt + 1 + gt_rel + 1;
    }
    None
}

fn find_rdf_end_limit(xml: &str, start_from: usize) -> usize {
    let mut pos = start_from;
    let mut depth = 1usize;
    while pos < xml.len() {
        let Some(rel) = xml[pos..].find('<') else {
            break;
        };
        let lt = pos + rel;
        let after_lt = &xml[lt + 1..];
        if let Some(skip) = skip_non_element_tag(after_lt) {
            pos = lt + 1 + skip;
            continue;
        }
        if xml[lt..].starts_with("</rdf:RDF")
            && xml[lt + "</rdf:RDF".len()..]
                .chars()
                .next()
                .is_some_and(|c| c == '>' || c.is_whitespace())
        {
            depth -= 1;
            if depth == 0 {
                return lt;
            }
            if let Some((gt_rel, _)) = find_tag_open_end(after_lt) {
                pos = lt + 1 + gt_rel + 1;
                continue;
            }
            break;
        }
        if xml[lt..].starts_with("<rdf:RDF") && is_xml_tag_boundary(&xml[lt + "<rdf:RDF".len()..]) {
            if let Some((gt_rel, sc)) = find_tag_open_end(&xml[lt + "<rdf:RDF".len()..]) {
                if !sc {
                    depth += 1;
                }
                pos = lt + "<rdf:RDF".len() + gt_rel + 1;
                continue;
            }
            break;
        }
        if let Some((gt_rel, _)) = find_tag_open_end(after_lt) {
            pos = lt + 1 + gt_rel + 1;
        } else {
            break;
        }
    }
    xml.len()
}

#[allow(clippy::too_many_arguments)]
fn patch_existing_xmp(
    existing_xml: &str,
    rating_str: &str,
    label: &str,
    subject_xml: &str,
    description: &str,
    creator_xml: &str,
    rights_xml: &str,
    headline: Option<&str>,
) -> Option<String> {
    let first_span = find_rdf_description_span(existing_xml, 0)?;

    let before_desc = &existing_xml[..first_span.open_start];
    let mut attrs = existing_xml[first_span.attrs_start..first_span.attrs_end].to_string();
    let mut body = existing_xml[first_span.body_start..first_span.body_end].to_string();

    // Refuse to silently drop non-standard dc:description attributes.
    if find_xml_attr_span(&attrs, "dc:description").is_some() {
        return None;
    }

    let rdf_end_limit = find_rdf_end_limit(existing_xml, first_span.close_end);
    let mut sibling_spans = Vec::new();
    let mut scan_cur = first_span.close_end;
    while scan_cur < rdf_end_limit {
        let Some(sib) = find_rdf_description_span(&existing_xml[..rdf_end_limit], scan_cur) else {
            break;
        };
        if find_xml_attr_span(&existing_xml[sib.attrs_start..sib.attrs_end], "dc:description").is_some() {
            return None;
        }
        scan_cur = sib.close_end;
        sibling_spans.push(sib);
    }

    // Patch dc:description strictly in place so attributes, local xmlns, self-closing elements,
    // and non-x-default translations survive verbatim; abort if unsafe to modify.
    let first_desc_spans = collect_xml_elem_spans(&body, "dc:description");
    let sib_desc_spans: Vec<Vec<XmlElemSpan>> = sibling_spans
        .iter()
        .map(|sib| collect_xml_elem_spans(&existing_xml[sib.body_start..sib.body_end], "dc:description"))
        .collect();
    let total_desc_elems: usize =
        first_desc_spans.len() + sib_desc_spans.iter().map(|v| v.len()).sum::<usize>();
    let mut desc_insert_new = false;
    let mut sib_desc_patch: Option<(usize, String)> = None;
    let mut preserve_existing_desc = false;

    if total_desc_elems == 0 {
        if !description.trim().is_empty() {
            desc_insert_new = true;
        }
    } else {
        // Check whether existing x-default already matches requested description.
        let mut combined_default: Option<String> = None;
        let mut parse_ok = true;
        if let Some(d1) = read_x_default_from_desc_spans(&body, &first_desc_spans) {
            combined_default = d1;
        } else {
            parse_ok = false;
        }
        if parse_ok {
            for (sib, spans) in sibling_spans.iter().zip(sib_desc_spans.iter()) {
                let sib_body_str = &existing_xml[sib.body_start..sib.body_end];
                match read_x_default_from_desc_spans(sib_body_str, spans) {
                    Some(Some(val)) => {
                        if combined_default.is_some() {
                            parse_ok = false;
                            break;
                        }
                        combined_default = Some(val);
                    }
                    Some(None) => {}
                    None => {
                        parse_ok = false;
                        break;
                    }
                }
            }
        }
        let cur_desc_matches = parse_ok && match combined_default.as_deref() {
            Some(existing_def) => existing_def == description.trim(),
            None => description.trim().is_empty(),
        };
        if cur_desc_matches {
            // Unchanged description: leave every <dc:description> element byte-for-byte untouched!
            preserve_existing_desc = true;
        } else if total_desc_elems > 1 {
            // Refuse to collapse or guess across multiple <dc:description> blocks.
            return None;
        } else if let Some(sp) = first_desc_spans.first() {
            let patched = patch_dc_description_elem_in_place(&body, sp, description)?;
            if patched.is_empty() {
                let (cut_s, cut_e) = strip_element_line_range(&body, sp.open_start, sp.close_end);
                body.replace_range(cut_s..cut_e, "");
            } else {
                body.replace_range(sp.open_start..sp.close_end, &patched);
            }
            preserve_existing_desc = true;
        } else {
            let (sib_idx, sp) = sib_desc_spans
                .iter()
                .enumerate()
                .find_map(|(i, v)| v.first().map(|sp| (i, sp)))?;
            let sib_body_str = &existing_xml[sibling_spans[sib_idx].body_start..sibling_spans[sib_idx].body_end];
            let patched = patch_dc_description_elem_in_place(sib_body_str, sp, description)?;
            let mut next_sib_body = sib_body_str.to_string();
            if patched.is_empty() {
                let (cut_s, cut_e) = strip_element_line_range(sib_body_str, sp.open_start, sp.close_end);
                next_sib_body.replace_range(cut_s..cut_e, "");
            } else {
                next_sib_body.replace_range(sp.open_start..sp.close_end, &patched);
            }
            sib_desc_patch = Some((sib_idx, next_sib_body));
            preserve_existing_desc = true;
        }
    }

    ensure_xmlns(&mut attrs, before_desc, "xmlns:xmp", "http://ns.adobe.com/xap/1.0/");
    remove_xml_elem(&mut body, "xmp:Rating");
    remove_xml_elem(&mut body, "xap:Rating");
    remove_xml_attr(&mut attrs, "xap:Rating");
    set_xml_attr(&mut attrs, "xmp:Rating", rating_str);

    // Preserve unrecognized custom xmp:Label / xap:Label (e.g. "ClientChoice") when UI has no standard color.
    let has_custom_label = |a: &str, b: &str| -> bool {
        for tag in ["xmp:Label", "xap:Label"] {
            if let Some(span) = find_xml_attr_span(a, tag) {
                let v = unescape_xml(&a[span.val_start..span.val_end]);
                if !v.trim().is_empty() && !is_standard_color_label(&v) {
                    return true;
                }
            }
            for inner in collect_xml_elem_inners(b, tag) {
                let v = unescape_xml(inner.trim());
                if !v.is_empty() && !is_standard_color_label(&v) {
                    return true;
                }
            }
        }
        false
    };
    let keep_custom_label = label.is_empty()
        && (has_custom_label(&attrs, &body)
            || sibling_spans.iter().any(|s| {
                has_custom_label(
                    &existing_xml[s.attrs_start..s.attrs_end],
                    &existing_xml[s.body_start..s.body_end],
                )
            }));

    if !keep_custom_label {
        remove_xml_elem(&mut body, "xmp:Label");
        remove_xml_elem(&mut body, "xap:Label");
        remove_xml_attr(&mut attrs, "xap:Label");
        if label.is_empty() {
            remove_xml_attr(&mut attrs, "xmp:Label");
        } else {
            set_xml_attr(&mut attrs, "xmp:Label", label);
        }
    }

    let clean_headline = headline.map(str::trim).filter(|s| !s.is_empty());
    if let Some(hl) = clean_headline {
        ensure_xmlns(
            &mut attrs,
            before_desc,
            "xmlns:photoshop",
            "http://ns.adobe.com/photoshop/1.0/",
        );
        remove_xml_elem(&mut body, "photoshop:Headline");
        set_xml_attr(&mut attrs, "photoshop:Headline", hl);
    }

    if !subject_xml.is_empty() {
        ensure_xmlns(&mut attrs, before_desc, "xmlns:dc", "http://purl.org/dc/elements/1.1/");
    }
    replace_or_append_xml_elem(&mut body, "dc:subject", subject_xml);

    if desc_insert_new {
        let new_desc_xml = format!(
            "      <dc:description>\n        <rdf:Alt>\n          <rdf:li xml:lang=\"x-default\">{}</rdf:li>\n        </rdf:Alt>\n      </dc:description>\n",
            escape_xml(description)
        );
        ensure_xmlns(&mut attrs, before_desc, "xmlns:dc", "http://purl.org/dc/elements/1.1/");
        replace_or_append_xml_elem(&mut body, "dc:description", &new_desc_xml);
    }

    if !creator_xml.is_empty() {
        ensure_xmlns(&mut attrs, before_desc, "xmlns:dc", "http://purl.org/dc/elements/1.1/");
        replace_or_append_xml_elem(&mut body, "dc:creator", creator_xml);
    }
    if !rights_xml.is_empty() {
        ensure_xmlns(&mut attrs, before_desc, "xmlns:dc", "http://purl.org/dc/elements/1.1/");
        replace_or_append_xml_elem(&mut body, "dc:rights", rights_xml);
    }

    let mut out = String::with_capacity(existing_xml.len() + 256);
    out.push_str(before_desc);
    out.push_str("<rdf:Description");
    out.push_str(&attrs);
    if body.trim().is_empty() && first_span.self_closing {
        out.push_str("/>");
    } else {
        out.push('>');
        if !body.is_empty() && !body.starts_with('\n') && !body.starts_with("\r\n") {
            out.push('\n');
        }
        out.push_str(&body);
        if !body.is_empty() && !body.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("    </rdf:Description>");
    }

    let mut cursor = first_span.close_end;
    for (sib_idx, sib) in sibling_spans.into_iter().enumerate() {
        out.push_str(&existing_xml[cursor..sib.open_start]);

        let mut sib_attrs = existing_xml[sib.attrs_start..sib.attrs_end].to_string();
        let mut sib_body = if let Some((patched_idx, ref patched_body)) = sib_desc_patch {
            if patched_idx == sib_idx {
                patched_body.clone()
            } else {
                existing_xml[sib.body_start..sib.body_end].to_string()
            }
        } else {
            existing_xml[sib.body_start..sib.body_end].to_string()
        };

        remove_xml_elem(&mut sib_body, "xmp:Rating");
        remove_xml_elem(&mut sib_body, "xap:Rating");
        remove_xml_attr(&mut sib_attrs, "xmp:Rating");
        remove_xml_attr(&mut sib_attrs, "xap:Rating");

        if !keep_custom_label {
            remove_xml_elem(&mut sib_body, "xmp:Label");
            remove_xml_elem(&mut sib_body, "xap:Label");
            remove_xml_attr(&mut sib_attrs, "xmp:Label");
            remove_xml_attr(&mut sib_attrs, "xap:Label");
        }

        if clean_headline.is_some() {
            remove_xml_elem(&mut sib_body, "photoshop:Headline");
            remove_xml_attr(&mut sib_attrs, "photoshop:Headline");
        }

        remove_xml_elem(&mut sib_body, "dc:subject");
        remove_xml_attr(&mut sib_attrs, "dc:subject");
        if !preserve_existing_desc {
            remove_xml_elem(&mut sib_body, "dc:description");
            remove_xml_attr(&mut sib_attrs, "dc:description");
        }

        if !creator_xml.is_empty() {
            remove_xml_elem(&mut sib_body, "dc:creator");
            remove_xml_attr(&mut sib_attrs, "dc:creator");
        }
        if !rights_xml.is_empty() {
            remove_xml_elem(&mut sib_body, "dc:rights");
            remove_xml_attr(&mut sib_attrs, "dc:rights");
        }

        out.push_str("<rdf:Description");
        out.push_str(&sib_attrs);
        if sib.self_closing || sib_body.trim().is_empty() {
            out.push_str("/>");
        } else {
            out.push('>');
            out.push_str(&sib_body);
            out.push_str("</rdf:Description>");
        }
        cursor = sib.close_end;
    }
    if cursor < existing_xml.len() {
        out.push_str(&existing_xml[cursor..]);
    }
    Some(out)
}

// Existing sidecars must be readable and structurally complete before patching.
fn load_sidecar(path: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(xml) => Ok(Some(xml)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("读取 XMP 失败，已保留原文件 {}: {}", path.display(), e)),
    }
}

fn validate_xml(xml: &str) -> Result<(), String> {
    use quick_xml::{Reader, events::Event};
    let mut reader = Reader::from_str(xml);
    let mut depth = 0usize;
    let mut roots = 0;
    loop {
        let event = reader.read_event().map_err(|e| format!("XMP 格式错误: {e}"))?;
        match &event {
            Event::Start(tag) | Event::Empty(tag) => {
                for attr in tag.attributes() {
                    attr.map_err(|e| format!("XMP 属性错误: {e}"))?;
                }
                if depth == 0 { roots += 1; }
                if matches!(event, Event::Start(_)) { depth += 1; }
            }
            Event::End(_) => depth = depth.checked_sub(1).ok_or("XMP 标签不匹配")?,
            Event::Text(t) if depth == 0 && !t.as_ref().trim().is_empty() =>
                return Err("XMP 根节点外有异常内容".into()),
            Event::Eof => break,
            _ => {}
        }
    }
    if depth != 0 || roots != 1 { return Err("XMP 文档不完整".into()); }
    Ok(())
}

fn atomic_write_xmp(path: &Path, xml: &str, previous: Option<&str>) -> Result<(), String> {
    validate_xml(xml)?;
    if let Ok(meta) = fs::symlink_metadata(path) {
        if !meta.is_file() || crate::is_reparse_or_symlink(&meta) {
            return Err(format!("XMP 目标是链接或非普通文件，已取消写入。{}", path.display()));
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建 XMP 目录失败: {}", e))?;
    }
    let seq = XMP_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("sidecar");
    let tmp_name = format!(".xmp_tmp_{}_{}_{}.tmp", stem, std::process::id(), seq);
    let tmp_path = path.with_file_name(tmp_name);

    let file = fs::File::create_new(&tmp_path).map_err(|e| format!("创建临时 XMP 失败: {e}"))?;
    let write_res = (|| -> Result<(), String> {
        let mut f = file;
        f.write_all(xml.as_bytes())
            .map_err(|e| format!("写入 XMP 失败: {}", e))?;
        f.flush().map_err(|e| format!("刷新 XMP 失败: {}", e))?;
        f.sync_all().map_err(|e| format!("同步 XMP 失败: {}", e))?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    let mut last_err = None;
    for attempt in 0..6 {
        let commit = if let Some(expected) = previous {
            // Refuse stale patches if another editor saved in the meantime.
            if !matches!(fs::read_to_string(path), Ok(ref current) if current == expected) {
                let _ = fs::remove_file(&tmp_path);
                return Err(format!("XMP 在保存期间已变更，已保留外部修改，请重新加载 {}", path.display()));
            }
            fs::rename(&tmp_path, path)
        } else {
            crate::rename_new(&tmp_path, path)
        };
        match commit {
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
        return Err(format!("写入 XMP 失败: {}", e));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn build_xmp_content(
    existing_xml: Option<&str>,
    status: &str,
    rating: u8,
    color_label: &str,
    tags: &[String],
    description: &str,
    creator: Option<&str>,
    rights: Option<&str>,
    headline: Option<&str>,
) -> Result<String, String> {
    let rating_str = if status == "reject" {
        "-1".to_string()
    } else if (1..=5).contains(&rating) {
        rating.to_string()
    } else if status == "keep" {
        "5".to_string()
    } else {
        "0".to_string()
    };
    let label = capitalize_color_label(color_label);

    let subject_xml = if tags.is_empty() {
        String::new()
    } else {
        let items: String = tags
            .iter()
            .map(|t| format!("          <rdf:li>{}</rdf:li>\n", escape_xml(t)))
            .collect();
        format!(
            "      <dc:subject>\n        <rdf:Bag>\n{}        </rdf:Bag>\n      </dc:subject>\n",
            items
        )
    };

    let desc_xml = if description.trim().is_empty() {
        String::new()
    } else {
        format!(
            "      <dc:description>\n        <rdf:Alt>\n          <rdf:li xml:lang=\"x-default\">{}</rdf:li>\n        </rdf:Alt>\n      </dc:description>\n",
            escape_xml(description)
        )
    };

    let creator_xml = format_creator_xml(creator);
    let rights_xml = format_rights_xml(rights);

    if let Some(xml) = existing_xml {
        validate_xml(xml)?;
        return patch_existing_xmp(
            xml,
            &rating_str,
            label,
            &subject_xml,
            description,
            &creator_xml,
            &rights_xml,
            headline,
        ).ok_or_else(|| "无法安全合并 XMP，已保留原文件".into());
    }

    let headline_attr = headline
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!(" photoshop:Headline=\"{}\"", escape_xml(s)))
        .unwrap_or_default();

    let label_attr = if label.is_empty() {
        String::new()
    } else {
        format!(" xmp:Label=\"{}\"", label)
    };

    Ok(format!(
        "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
  <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
    <rdf:Description rdf:about=\"\"\n\
      xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n\
      xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n\
      xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\"\n\
      xmp:Rating=\"{}\"{}{}>\n\
{}{}{}{}\
    </rdf:Description>\n\
  </rdf:RDF>\n\
</x:xmpmeta>\n\
<?xpacket end=\"w\"?>\n",
        rating_str, label_attr, headline_attr, subject_xml, desc_xml, creator_xml, rights_xml
    ))
}

#[allow(clippy::too_many_arguments)]
pub fn write_xmp_with_meta(
    path: &Path,
    status: &str,
    rating: u8,
    color_label: &str,
    tags: &[String],
    description: &str,
    creator: Option<&str>,
    rights: Option<&str>,
    headline: Option<&str>,
) -> Result<(), String> {
    let existing_xml = load_sidecar(path)?;
    let xml = build_xmp_content(
        existing_xml.as_deref(),
        status,
        rating,
        color_label,
        tags,
        description,
        creator,
        rights,
        headline,
    )?;
    atomic_write_xmp(path, &xml, existing_xml.as_deref())
}

pub(crate) fn stamp_xmp_from_template(
    template_src: Option<&Path>,
    dest_path: &Path,
    creator: Option<&str>,
    rights: Option<&str>,
    headline: Option<&str>,
) -> Result<(), String> {
    let previous = load_sidecar(dest_path)?;
    let template = match (previous.as_ref(), template_src) {
        (None, Some(src)) => Some(load_sidecar(src)?.ok_or("源 XMP 文件已不存在")?),
        _ => None,
    };
    let existing_xml = previous.as_ref().or(template.as_ref());
    let xml = if let Some(src_xml) = existing_xml {
        // Stamp-only MUST preserve all existing review fields, custom labels, multi-lang
        // descriptions, and third-party/unknown namespaces byte-for-byte.
        validate_xml(src_xml)?;
        let creator_xml = format_creator_xml(creator);
        let rights_xml = format_rights_xml(rights);
        patch_xmp_stamp_only(src_xml, &creator_xml, &rights_xml, headline)
            .ok_or_else(|| "无法安全合并 XMP，已保留原文件".to_string())?
    } else {
        build_xmp_content(
            None,
            "pending",
            0,
            "",
            &[],
            "",
            creator,
            rights,
            headline,
        )?
    };
    atomic_write_xmp(dest_path, &xml, previous.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidecar_created_or_changed_while_saving_is_preserved() {
        let dir = std::env::temp_dir().join(format!("xmp_late_change_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("A.xmp");
        fs::write(&path, "<external/>").unwrap();
        for expected in [None, Some("<previous/>")] {
            assert!(atomic_write_xmp(&path, "<patch/>", expected).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), "<external/>");
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn preserve_unreadable_or_unpatchable_sidecar() {
        let path = std::env::temp_dir().join(format!("unpatchable_{}.xmp", std::process::id()));
        for input in [b"\xff\xfeX\0".as_slice(), b"<unrecognized/>", b"<rdf:RDF><rdf:Description/>"] {
            fs::write(&path, input).unwrap();
            assert!(write_xmp(&path, "keep", 4, "", &[], "").is_err());
            assert!(stamp_xmp_from_template(None, &path, Some("a"), None, None).is_err());
            assert_eq!(fs::read(&path).unwrap(), input);
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn test_xmp_read_single_quotes_xap_and_preserve_foreign_namespaces() {
        let dir = std::env::temp_dir().join(format!("image_select_xmp_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let jpg_path = dir.join("DSC001.JPG");
        fs::write(&jpg_path, b"jpg").unwrap();
        let upper_xmp = dir.join("DSC001.XMP");
        let lr_xmp = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description rdf:about=""
      xmlns:xap='http://ns.adobe.com/xap/1.0/'
      xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
      xap:Rating='4'
      xap:Label='Green'
      crs:Exposure2012="+0.75">
      <crs:ToneCurvePV2012>
        <rdf:Seq><rdf:li>0, 0</rdf:li><rdf:li>255, 255</rdf:li></rdf:Seq>
      </crs:ToneCurvePV2012>
    </rdf:Description>
  </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;
        fs::write(&upper_xmp, lr_xmp).unwrap();

        let found = xmp_path_for(Some(jpg_path.to_str().unwrap()), None, None).unwrap();
        assert_eq!(
            found.file_name().and_then(|n| n.to_str()),
            Some("DSC001.XMP")
        );

        let parsed = read_xmp(&found).unwrap();
        assert_eq!(parsed.rating, Some(4));
        assert_eq!(parsed.status.as_deref(), Some("keep"));
        assert_eq!(parsed.color_label.as_deref(), Some("green"));

        write_xmp_with_meta(
            &found,
            "keep",
            5,
            "purple",
            &["人像".to_string()],
            "保留LR调色",
            Some("Studio"),
            None,
            None,
        )
        .unwrap();

        let updated = fs::read_to_string(&found).unwrap();
        assert!(updated.contains("crs:Exposure2012=\"+0.75\""));
        assert!(updated.contains("<crs:ToneCurvePV2012>"));
        assert!(updated.contains("xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\""));
        let reparsed = read_xmp(&found).unwrap();
        assert_eq!(reparsed.rating, Some(5));
        assert_eq!(reparsed.color_label.as_deref(), Some("purple"));
        assert_eq!(reparsed.tags, vec!["人像".to_string()]);
        assert_eq!(reparsed.description.as_deref(), Some("保留LR调色"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_find_existing_xmp_sidecar_case_mismatched_stem_and_exact_preference() {
        let dir = std::env::temp_dir().join(format!(
            "image_select_xmp_case_stem_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let jpg_path = dir.join("DSC0001.JPG");
        let lower_xmp = dir.join("dsc0001.xmp");
        fs::write(&jpg_path, b"jpg").unwrap();
        fs::write(&lower_xmp, b"<xmp/>").unwrap();

        let found = find_existing_xmp_sidecar(&jpg_path).expect("must find case-mismatched sidecar");
        assert_eq!(
            found.file_name().and_then(|n| n.to_str()),
            Some("dsc0001.xmp")
        );

        // On case-sensitive filesystems where both exact and lowercase stems can coexist, exact stem wins
        let exact_dir = dir.join("exact_pref");
        fs::create_dir_all(&exact_dir).unwrap();
        let jpg2 = exact_dir.join("DSC0002.JPG");
        let exact_xmp = exact_dir.join("DSC0002.XMP");
        let lower_stem_xmp = exact_dir.join("dsc0002.xmp");
        fs::write(&jpg2, b"jpg").unwrap();
        fs::write(&lower_stem_xmp, b"<lower/>").unwrap();
        fs::write(&exact_xmp, b"<exact/>").unwrap();
        let xmp_count = fs::read_dir(&exact_dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.path()
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("xmp"))
            })
            .count();
        if xmp_count == 2 {
            let preferred = find_existing_xmp_sidecar(&jpg2).unwrap();
            assert_eq!(
                preferred.file_name().and_then(|n| n.to_str()),
                Some("DSC0002.XMP")
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_xmp_xmlns_whitespace_quote_aware_nested_desc_and_siblings() {
        let dir = std::env::temp_dir().join(format!(
            "image_select_xmp_xml_patch_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // 1. Whitespace around '=' in xmlns, quote-aware attr matching, and nested <rdf:Description>
        let nested_path = dir.join("NESTED.xmp");
        let nested_xmp = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x = "adobe:ns:meta/">
  <rdf:RDF xmlns:rdf = "http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description rdf:about=""
      xmlns:xmp = "http://ns.adobe.com/xap/1.0/"
      xmlns:dc = "http://purl.org/dc/elements/1.1/"
      xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
      xmlns:xmpMM="http://ns.adobe.com/xap/1.0/mm/"
      xmlns:stEvt="http://ns.adobe.com/xap/1.0/sType/ResourceEvent#"
      xmlns:mwg-rs="http://www.metadataworkinggroup.com/schemas/regions/"
      photoshop:Headline="see xmp:Rating='1' xmp:Label='Red' xmlns:xmp='fake'"
      xmp:Rating = "4"
      xmp:Label = "Green">
      <xmpMM:History>
        <rdf:Seq>
          <rdf:li>
            <rdf:Description stEvt:action="saved">
              <stEvt:when>2026-12-01</stEvt:when>
            </rdf:Description>
          </rdf:li>
        </rdf:Seq>
      </xmpMM:History>
      <mwg-rs:Regions>
        <rdf:Description mwg-rs:Name="SubjectA"/>
      </mwg-rs:Regions>
    </rdf:Description>
  </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;
        fs::write(&nested_path, nested_xmp).unwrap();

        let initial = read_xmp(&nested_path).unwrap();
        assert_eq!(initial.rating, Some(4));
        assert_eq!(initial.color_label.as_deref(), Some("green"));

        write_xmp_with_meta(
            &nested_path,
            "keep",
            5,
            "blue",
            &["夜景".to_string()],
            "嵌套描述测试",
            None,
            None,
            None,
        )
        .unwrap();

        let patched = fs::read_to_string(&nested_path).unwrap();
        assert_eq!(
            patched.matches("xmlns:xmp = \"http://ns.adobe.com/xap/1.0/\"").count(),
            1
        );
        assert!(!patched.contains("xmlns:xmp=\"http://"));
        assert_eq!(
            patched.matches("xmlns:dc = \"http://purl.org/dc/elements/1.1/\"").count(),
            1
        );
        assert!(!patched.contains("xmlns:dc=\"http://"));
        assert!(patched.contains(r#"photoshop:Headline="see xmp:Rating='1' xmp:Label='Red' xmlns:xmp='fake'""#));
        assert!(patched.contains("<xmpMM:History>"));
        assert!(patched.contains("<stEvt:when>2026-12-01</stEvt:when>"));
        assert!(patched.contains(r#"<rdf:Description mwg-rs:Name="SubjectA"/>"#));
        assert_eq!(
            patched.matches("<rdf:Description").count(),
            patched.matches("</rdf:Description>").count() + 1, // +1 self-closing mwg-rs:Regions
            "patched XML must keep balanced rdf:Description tags: {}",
            patched
        );

        let after_nested = read_xmp(&nested_path).unwrap();
        assert_eq!(after_nested.rating, Some(5));
        assert_eq!(after_nested.color_label.as_deref(), Some("blue"));
        assert_eq!(after_nested.tags, vec!["夜景".to_string()]);
        assert_eq!(after_nested.description.as_deref(), Some("嵌套描述测试"));

        // 2. Sibling <rdf:Description> blocks: stale target tags cleaned across all sibling blocks
        let sibling_path = dir.join("SIBLINGS.xmp");
        let sibling_xmp = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description rdf:about=""
      xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
      crs:Exposure2012="+0.50"/>
    <rdf:Description rdf:about=""
      xmlns:xmp="http://ns.adobe.com/xap/1.0/"
      xmlns:aux="http://ns.adobe.com/exif/1.0/aux/"
      aux:Lens="35mm F1.4"
      xmp:Rating="2"
      xmp:Label="Red"/>
    <rdf:Description rdf:about=""
      xmlns:dc="http://purl.org/dc/elements/1.1/">
      <dc:subject><rdf:Bag><rdf:li>stale_tag</rdf:li></rdf:Bag></dc:subject>
      <dc:description><rdf:Alt><rdf:li xml:lang="x-default">stale_desc</rdf:li></rdf:Alt></dc:description>
    </rdf:Description>
  </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;
        fs::write(&sibling_path, sibling_xmp).unwrap();

        write_xmp_with_meta(
            &sibling_path,
            "keep",
            5,
            "",
            &["fresh_tag".to_string()],
            "",
            None,
            None,
            None,
        )
        .unwrap();

        let sib_updated = fs::read_to_string(&sibling_path).unwrap();
        assert!(sib_updated.contains("crs:Exposure2012=\"+0.50\""));
        assert!(sib_updated.contains("aux:Lens=\"35mm F1.4\""));
        assert!(!sib_updated.contains("stale_tag"));
        assert!(!sib_updated.contains("stale_desc"));
        assert!(!sib_updated.contains("xmp:Label"));
        assert!(!sib_updated.contains("xmp:Rating=\"2\""));

        let sib_parsed = read_xmp(&sibling_path).unwrap();
        assert_eq!(sib_parsed.rating, Some(5));
        assert_eq!(sib_parsed.color_label, None);
        assert_eq!(sib_parsed.tags, vec!["fresh_tag".to_string()]);
        assert_eq!(sib_parsed.description, None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn b7_stamp_and_edit_preserve_custom_label_multilang_and_unknown_ns() {
        let dir = std::env::temp_dir().join(format!("image_select_xmp_b7_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let tpl = dir.join("tpl.xmp");
        let dst = dir.join("dst.xmp");

        let rich = concat!(
            "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n",
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n",
            "  <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n",
            "    <rdf:Description rdf:about=\"\"\n",
            "      xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n",
            "      xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n",
            "      xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\"\n",
            "      xmlns:custom=\"https://example.com/custom/1.0/\"\n",
            "      xmp:Rating=\"4\" xmp:Label=\"ClientChoice\" crs:Exposure2012=\"+0.75\" custom:ShotNote=\"keepme\">\n",
            "      <dc:subject><rdf:Bag><rdf:li>人像</rdf:li></rdf:Bag></dc:subject>\n",
            "      <dc:description><rdf:Alt>\n",
            "        <rdf:li xml:lang=\"zh-CN\">中文说明</rdf:li>\n",
            "        <rdf:li xml:lang=\"x-default\">Default English</rdf:li>\n",
            "      </rdf:Alt></dc:description>\n",
            "    </rdf:Description>\n",
            "  </rdf:RDF>\n",
            "</x:xmpmeta>\n",
            "<?xpacket end=\"w\"?>\n"
        );
        fs::write(&tpl, rich).unwrap();

        // Read must pick x-default even when it is NOT first.
        let parsed = read_xmp_str(rich);
        assert_eq!(parsed.description.as_deref(), Some("Default English"));

        // Stamp-only creator must keep custom label, rating, tags, both languages, crs, and custom ns.
        stamp_xmp_from_template(Some(&tpl), &dst, Some("Studio A"), None, None).unwrap();
        let stamped = fs::read_to_string(&dst).unwrap();
        assert!(stamped.contains("Studio A"));
        assert!(stamped.contains("xmp:Label=\"ClientChoice\""));
        assert!(stamped.contains("xmp:Rating=\"4\""));
        assert!(stamped.contains("中文说明"));
        assert!(stamped.contains("Default English"));
        assert!(stamped.contains("crs:Exposure2012=\"+0.75\""));
        assert!(stamped.contains("custom:ShotNote=\"keepme\""));
        assert!(stamped.contains("<rdf:li>人像</rdf:li>"));

        // Normal rating-only edit (color_label="") must keep ClientChoice and zh-CN translation.
        write_xmp(&dst, "keep", 5, "", &["人像".into()], "Default English").unwrap();
        let edited = fs::read_to_string(&dst).unwrap();
        assert!(edited.contains("xmp:Rating=\"5\""));
        assert!(edited.contains("xmp:Label=\"ClientChoice\""));
        assert!(edited.contains("xml:lang=\"zh-CN\">中文说明</rdf:li>"));
        assert!(edited.contains("xml:lang=\"x-default\">Default English</rdf:li>"));

        // Clearing default description removes only x-default and keeps zh-CN.
        write_xmp(&dst, "keep", 5, "", &["人像".into()], "").unwrap();
        let cleared = fs::read_to_string(&dst).unwrap();
        assert!(cleared.contains("xml:lang=\"zh-CN\">中文说明</rdf:li>"));
        assert!(!cleared.contains("Default English"));

        // Standard label can still be cleared normally.
        let std_path = dir.join("std.xmp");
        write_xmp(&std_path, "keep", 4, "red", &[], "").unwrap();
        assert!(fs::read_to_string(&std_path).unwrap().contains("xmp:Label=\"Red\""));
        write_xmp(&std_path, "keep", 4, "", &[], "").unwrap();
        assert!(!fs::read_to_string(&std_path).unwrap().contains("xmp:Label"));

        // Unsupported dc:description structure aborts and preserves original file.
        let weird = dir.join("weird.xmp");
        let weird_xml = "<x:xmpmeta><rdf:RDF><rdf:Description xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:description>bare text</dc:description></rdf:Description></rdf:RDF></x:xmpmeta>";
        fs::write(&weird, weird_xml).unwrap();
        assert!(write_xmp(&weird, "keep", 5, "", &[], "new").is_err());
        assert_eq!(fs::read_to_string(&weird).unwrap(), weird_xml);

        // dc:description with custom attribute + local xmlns must survive rating-only & desc edits verbatim.
        let attr_desc = dir.join("attr_desc.xmp");
        let attr_desc_xml = concat!(
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">",
            "<rdf:Description xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmp:Rating=\"2\">\n",
            "      <dc:description custom:note=\"keep\" xmlns:custom=\"https://example.com/c/\"><rdf:Alt custom:alt=\"ok\"><rdf:li xml:lang=\"zh-CN\">中文</rdf:li><rdf:li xml:lang=\"x-default\">Orig</rdf:li></rdf:Alt></dc:description>\n",
            "    </rdf:Description></rdf:RDF></x:xmpmeta>"
        );
        fs::write(&attr_desc, attr_desc_xml).unwrap();
        write_xmp(&attr_desc, "keep", 5, "", &[], "Orig").unwrap();
        let after_rating = fs::read_to_string(&attr_desc).unwrap();
        assert!(
            after_rating.contains("<dc:description custom:note=\"keep\" xmlns:custom=\"https://example.com/c/\"><rdf:Alt custom:alt=\"ok\"><rdf:li xml:lang=\"zh-CN\">中文</rdf:li><rdf:li xml:lang=\"x-default\">Orig</rdf:li></rdf:Alt></dc:description>"),
            "after_rating={after_rating}"
        );
        write_xmp(&attr_desc, "keep", 5, "", &[], "Updated").unwrap();
        let after_edit = fs::read_to_string(&attr_desc).unwrap();
        assert!(
            after_edit.contains("<dc:description custom:note=\"keep\" xmlns:custom=\"https://example.com/c/\"><rdf:Alt custom:alt=\"ok\"><rdf:li xml:lang=\"zh-CN\">中文</rdf:li><rdf:li xml:lang=\"x-default\">Updated</rdf:li></rdf:Alt></dc:description>"),
            "after_edit={after_edit}"
        );

        // Self-closing <dc:description custom:note="keep"/> survives unchanged write, refuses desc edit.
        let sc_desc = dir.join("sc_desc.xmp");
        let sc_xml = "<x:xmpmeta><rdf:RDF><rdf:Description xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmp:Rating=\"1\"><dc:description custom:note=\"keep\"/></rdf:Description></rdf:RDF></x:xmpmeta>";
        fs::write(&sc_desc, sc_xml).unwrap();
        write_xmp(&sc_desc, "keep", 4, "", &[], "").unwrap();
        let sc_after = fs::read_to_string(&sc_desc).unwrap();
        assert!(sc_after.contains("<dc:description custom:note=\"keep\"/>"), "sc_after={sc_after}");
        assert!(write_xmp(&sc_desc, "keep", 4, "", &[], "new").is_err());
        assert_eq!(fs::read_to_string(&sc_desc).unwrap(), sc_after);

        // Duplicate x-default entries must refuse desc mutation without dropping either entry.
        let dup_desc = dir.join("dup_desc.xmp");
        let dup_xml = "<x:xmpmeta><rdf:RDF><rdf:Description xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">A</rdf:li><rdf:li xml:lang=\"x-default\">B</rdf:li></rdf:Alt></dc:description></rdf:Description></rdf:RDF></x:xmpmeta>";
        fs::write(&dup_desc, dup_xml).unwrap();
        assert!(write_xmp(&dup_desc, "keep", 4, "", &[], "C").is_err());
        assert_eq!(fs::read_to_string(&dup_desc).unwrap(), dup_xml);

        let _ = fs::remove_dir_all(&dir);
    }
}
