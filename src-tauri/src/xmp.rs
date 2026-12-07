use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub struct XmpData {
    pub status: Option<String>,
    pub rating: Option<u8>,
    pub color_label: Option<String>,
    pub tags: Vec<String>,
    pub description: Option<String>,
}

pub fn xmp_path_for(
    jpg_path: Option<&str>,
    raw_path: Option<&str>,
    video_path: Option<&str>,
) -> Option<PathBuf> {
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

fn extract_between<'a>(text: &'a str, start_tag: &str, end_tag: &str) -> Option<&'a str> {
    let s = text.find(start_tag)? + start_tag.len();
    let rest = &text[s..];
    let e = rest.find(end_tag)?;
    Some(&rest[..e])
}

fn extract_li_values(block: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut rest = block;
    while let Some(open_idx) = rest.find("<rdf:li") {
        let after_open = &rest[open_idx..];
        let Some(gt_idx) = after_open.find('>') else {
            break;
        };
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

pub fn read_xmp(path: &Path) -> Option<XmpData> {
    let content = fs::read_to_string(path).ok()?;
    let mut data = XmpData::default();

    // Rating: attribute xmp:Rating="5" or element <xmp:Rating>5</xmp:Rating>
    let rating = if let Some(idx) = content.find("xmp:Rating=\"") {
        let rest = &content[idx + "xmp:Rating=\"".len()..];
        rest.find('"').map(|end| rest[..end].trim().to_string())
    } else {
        extract_between(&content, "<xmp:Rating>", "</xmp:Rating>").map(|s| s.trim().to_string())
    };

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

    let label = if let Some(idx) = content.find("xmp:Label=\"") {
        let rest = &content[idx + "xmp:Label=\"".len()..];
        rest.find('"').map(|end| rest[..end].trim().to_string())
    } else {
        extract_between(&content, "<xmp:Label>", "</xmp:Label>").map(|s| s.trim().to_string())
    };
    if let Some(lb) = label {
        let low = lb.to_lowercase();
        if matches!(low.as_str(), "red" | "yellow" | "green" | "blue" | "purple") {
            data.color_label = Some(low);
        }
    }

    if let Some(subject_block) = extract_between(&content, "<dc:subject>", "</dc:subject>") {
        data.tags = extract_li_values(subject_block);
    }

    if let Some(desc_block) = extract_between(&content, "<dc:description>", "</dc:description>") {
        let vals = extract_li_values(desc_block);
        if let Some(first) = vals.into_iter().next() {
            data.description = Some(first);
        }
    }

    Some(data)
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

    let creator_xml = creator
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            format!(
                "      <dc:creator>\n        <rdf:Seq>\n          <rdf:li>{}</rdf:li>\n        </rdf:Seq>\n      </dc:creator>\n",
                escape_xml(s)
            )
        })
        .unwrap_or_default();

    let rights_xml = rights
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            format!(
                "      <dc:rights>\n        <rdf:Alt>\n          <rdf:li xml:lang=\"x-default\">{}</rdf:li>\n        </rdf:Alt>\n      </dc:rights>\n",
                escape_xml(s)
            )
        })
        .unwrap_or_default();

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

    let xml = format!(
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
    );

    fs::write(path, xml).map_err(|e| format!("写入 XMP 失败: {}", e))
}
