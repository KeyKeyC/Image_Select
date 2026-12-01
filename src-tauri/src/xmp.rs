use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub struct XmpData {
    pub status: Option<String>,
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
        data.status = match r.as_str() {
            "5" | "4" | "3" => Some("keep".to_string()),
            "-1" => Some("reject".to_string()),
            _ => None,
        };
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

pub fn write_xmp(
    path: &Path,
    status: &str,
    tags: &[String],
    description: &str,
) -> Result<(), String> {
    let rating = match status {
        "keep" => "5",
        "reject" => "-1",
        _ => "0",
    };
    let label = match status {
        "keep" => "Green",
        "reject" => "Red",
        _ => "",
    };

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
      xmp:Rating=\"{}\"{}>\n\
{}{}\
    </rdf:Description>\n\
  </rdf:RDF>\n\
</x:xmpmeta>\n\
<?xpacket end=\"w\"?>\n",
        rating, label_attr, subject_xml, desc_xml
    );

    fs::write(path, xml).map_err(|e| format!("写入 XMP 失败: {}", e))
}
