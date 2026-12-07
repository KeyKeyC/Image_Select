use image::{imageops::FilterType, ImageEncoder};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::async_runtime::spawn_blocking;
use tauri::{AppHandle, Emitter};
use tokio::sync::Semaphore;

use crate::library::AiConfig;
use crate::media;
use crate::video_ai;

pub static AI_CANCELLED: AtomicBool = AtomicBool::new(false);

fn default_media_type() -> String {
    "image".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiReviewInputItem {
    pub id: String,
    pub base_name: String,
    #[serde(default = "default_media_type")]
    pub media_type: String,
    pub jpg_path: Option<String>,
    pub raw_path: Option<String>,
    #[serde(default)]
    pub video_path: Option<String>,
    #[serde(default)]
    pub sharpness_score: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiReviewItemResult {
    pub id: String,
    pub rating: u8,
    pub recommended_status: String,
    pub issues: Vec<String>,
    pub tags: Vec<String>,
    pub summary: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AiProgress {
    pub current: usize,
    pub total: usize,
    pub file_name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AiBatchResult {
    pub results: Vec<AiReviewItemResult>,
    pub cancelled: bool,
    pub succeeded: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiBurstRankItem {
    pub id: String,
    pub score: u8,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiBurstPickResult {
    pub best_id: String,
    pub reason: String,
    pub rankings: Vec<AiBurstRankItem>,
}

/// Standard RFC 4648 base64 encoder (avoids extra crate dependency).
pub(crate) fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = if chunk.len() > 1 { chunk[1] as usize } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as usize } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(triple >> 18) & 0x3F] as char);
        out.push(TABLE[(triple >> 12) & 0x3F] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(triple >> 6) & 0x3F] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[triple & 0x3F] as char
        } else {
            '='
        });
    }
    out
}

/// Resolves image source (JPG or extracted RAW preview), orients, downsamples to `max_dim`,
/// encodes light JPEG (q82), and returns base64 string for token-efficient VLM requests.
pub(crate) fn prepare_ai_jpeg_base64(
    jpg_path: Option<&str>,
    raw_path: Option<&str>,
    max_dim: u32,
) -> Result<String, String> {
    let source_path = if let Some(jpg) = jpg_path.filter(|p| Path::new(p).exists()) {
        jpg.to_string()
    } else if let Some(raw) = raw_path.filter(|p| Path::new(p).exists()) {
        crate::ensure_raw_preview_sync(raw)?
    } else {
        return Err("找不到可读取的图片或 RAW 预览文件".to_string());
    };

    let raw_bytes = fs::read(&source_path).map_err(|e| format!("读取图像失败: {}", e))?;
    let decoded =
        image::load_from_memory(&raw_bytes).map_err(|e| format!("解码图像失败: {}", e))?;
    let oriented = media::apply_exif_orientation(decoded, &raw_bytes);

    let limit = max_dim.clamp(512, 2048);
    let resized = if oriented.width() > limit || oriented.height() > limit {
        oriented.resize(limit, limit, FilterType::Triangle)
    } else {
        oriented
    };

    let rgb = resized.to_rgb8();
    let mut out = Cursor::new(Vec::with_capacity(65_536));
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82);
    encoder
        .write_image(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|e| format!("压缩 AI 上传预览失败: {}", e))?;

    Ok(encode_base64(&out.into_inner()))
}

fn validate_config(cfg: &AiConfig) -> Result<(), String> {
    if cfg.model.trim().is_empty() {
        return Err("请先填写模型名称（例如 Qwen/Qwen2.5-VL-7B-Instruct 或 gemini-2.5-flash）".to_string());
    }
    if cfg.protocol != "ollama" && cfg.api_key.trim().is_empty() {
        let base = cfg.base_url.trim().to_ascii_lowercase();
        let is_local = base.contains("127.0.0.1") || base.contains("localhost");
        if !is_local {
            return Err("当前使用云端接口，请先填写 API Key".to_string());
        }
    }
    Ok(())
}

fn gemini_api_root(cfg: &AiConfig) -> String {
    let base = cfg.base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return "https://generativelanguage.googleapis.com".to_string();
    }
    if let Some(idx) = base.find("/v1beta") {
        return base[..idx].trim_end_matches('/').to_string();
    }
    if let Some(idx) = base.find("/v1") {
        return base[..idx].trim_end_matches('/').to_string();
    }
    base.to_string()
}

fn append_gemini_key(url: String, key: &str) -> String {
    let k = key.trim();
    if k.is_empty() || url.contains("key=") {
        url
    } else if url.contains('?') {
        format!("{}&key={}", url, k)
    } else {
        format!("{}?key={}", url, k)
    }
}

fn gemini_media_resolution(cfg: &AiConfig) -> &'static str {
    match cfg.gemini_media_resolution.trim().to_ascii_lowercase().as_str() {
        "high" => "MEDIA_RESOLUTION_HIGH",
        "medium" => "MEDIA_RESOLUTION_MEDIUM",
        _ => "MEDIA_RESOLUTION_LOW",
    }
}

fn build_gemini_body(
    parts: Vec<Value>,
    expect_json: bool,
    media_resolution: Option<&str>,
) -> Value {
    let mut gen_cfg = if expect_json {
        json!({ "temperature": 0.2, "responseMimeType": "application/json" })
    } else {
        json!({ "temperature": 0.1, "maxOutputTokens": 64 })
    };
    if let Some(res) = media_resolution {
        gen_cfg["mediaResolution"] = Value::String(res.to_string());
    }
    json!({
        "contents": [{ "parts": parts }],
        "generationConfig": gen_cfg
    })
}

/// Builds `(endpoint_url, request_body)` uniformly for OpenAI-compatible, Gemini, or Ollama APIs.
pub(crate) fn build_request_spec(
    cfg: &AiConfig,
    prompt: &str,
    images_b64: &[String],
    expect_json: bool,
) -> Result<(String, Value), String> {
    let model = cfg.model.trim();
    let base = cfg.base_url.trim().trim_end_matches('/');

    match cfg.protocol.as_str() {
        "gemini" => {
            let root = if base.is_empty() {
                "https://generativelanguage.googleapis.com"
            } else {
                base
            };
            let base_ep = if root.contains(":generateContent") {
                root.to_string()
            } else if root.ends_with("/v1beta") || root.ends_with("/v1") {
                format!("{}/models/{}:generateContent", root, model)
            } else {
                format!("{}/v1beta/models/{}:generateContent", root, model)
            };
            let url = append_gemini_key(base_ep, &cfg.api_key);

            let mut parts = vec![json!({ "text": prompt })];
            for b64 in images_b64 {
                parts.push(json!({
                    "inline_data": {
                        "mime_type": "image/jpeg",
                        "data": b64
                    }
                }));
            }
            Ok((url, build_gemini_body(parts, expect_json, None)))
        }
        "ollama" => {
            let root = if base.is_empty() {
                "http://127.0.0.1:11434"
            } else {
                base
            };
            let url = if root.ends_with("/api/chat") {
                root.to_string()
            } else {
                format!("{}/api/chat", root)
            };
            let mut msg = json!({
                "role": "user",
                "content": prompt
            });
            if !images_b64.is_empty() {
                msg["images"] = Value::Array(
                    images_b64.iter().map(|b| Value::String(b.clone())).collect(),
                );
            }
            let mut body = json!({
                "model": model,
                "stream": false,
                "messages": [msg]
            });
            if expect_json {
                body["format"] = Value::String("json".to_string());
            }
            Ok((url, body))
        }
        _ => {
            // OpenAI-compatible multimodal `/v1/chat/completions`
            let root = if base.is_empty() {
                "https://api.openai.com/v1"
            } else {
                base
            };
            let url = if root.ends_with("/chat/completions") {
                root.to_string()
            } else {
                format!("{}/chat/completions", root)
            };
            let content = if images_b64.is_empty() {
                Value::String(prompt.to_string())
            } else {
                let mut blocks = vec![json!({ "type": "text", "text": prompt })];
                for b64 in images_b64 {
                    let img_url = if b64.starts_with("data:") {
                        b64.clone()
                    } else {
                        format!("data:image/jpeg;base64,{}", b64)
                    };
                    blocks.push(json!({
                        "type": "image_url",
                        "image_url": {
                            "url": img_url
                        }
                    }));
                }
                Value::Array(blocks)
            };
            Ok((
                url,
                json!({
                    "model": model,
                    "temperature": 0.2,
                    "max_tokens": if expect_json { 700 } else { 64 },
                    "messages": [{ "role": "user", "content": content }]
                }),
            ))
        }
    }
}

/// Extracts model text response from OpenAI-compat, Gemini, or Ollama JSON payloads.
pub(crate) fn extract_text_from_response(protocol: &str, v: &Value) -> Result<String, String> {
    if let Some(err_msg) = v
        .pointer("/error/message")
        .and_then(|m| m.as_str())
        .or_else(|| v.get("error").and_then(|e| e.as_str()))
    {
        return Err(format!("模型返回错误: {}", err_msg));
    }

    let text = match protocol {
        "gemini" => v
            .pointer("/candidates/0/content/parts")
            .and_then(|p| p.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| item.get("text").and_then(|t| t.as_str()))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default(),
        "ollama" => v
            .pointer("/message/content")
            .and_then(|s| s.as_str())
            .or_else(|| v.get("response").and_then(|s| s.as_str()))
            .unwrap_or("")
            .to_string(),
        _ => match v.pointer("/choices/0/message/content") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(arr)) => arr
                .iter()
                .filter_map(|blk| blk.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        },
    };

    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        Err("模型返回为空，请检查模型是否支持视觉输入及参数格式".to_string())
    } else {
        Ok(trimmed)
    }
}

/// Extracts the first balanced JSON object from raw model output (strips markdown fences / prose).
pub(crate) fn extract_json_value(raw: &str) -> Result<Value, String> {
    let cleaned = raw
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```JSON")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();

    if let Ok(v) = serde_json::from_str::<Value>(cleaned) {
        if v.is_object() {
            return Ok(v);
        }
    }

    let start = cleaned
        .find('{')
        .ok_or_else(|| format!("未在回复中找到有效 JSON：{}", cleaned.chars().take(120).collect::<String>()))?;

    let mut depth = 0i32;
    let mut in_string = false;
    let mut escape = false;
    for (offset, ch) in cleaned[start..].char_indices() {
        if escape {
            escape = false;
            continue;
        }
        if in_string {
            if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    let slice = &cleaned[start..=start + offset];
                    return serde_json::from_str::<Value>(slice)
                        .map_err(|e| format!("解析模型 JSON 失败: {}", e));
                }
            }
            _ => {}
        }
    }

    Err("模型返回的 JSON 结构不完整".to_string())
}

async fn send_vision_request(
    client: &Client,
    cfg: &AiConfig,
    prompt: &str,
    images_b64: &[String],
    expect_json: bool,
) -> Result<String, String> {
    validate_config(cfg)?;
    let (url, body) = build_request_spec(cfg, prompt, images_b64, expect_json)?;

    let mut req = client.post(&url).json(&body);
    if cfg.protocol != "gemini" && !cfg.api_key.trim().is_empty() {
        req = req.bearer_auth(cfg.api_key.trim());
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("网络请求失败: {}", e))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取响应内容失败: {}", e))?;

    if !status.is_success() {
        let snippet: String = text.chars().take(260).collect();
        return Err(format!("HTTP {} : {}", status.as_u16(), snippet));
    }

    let val: Value = serde_json::from_str(&text)
        .map_err(|e| format!("接口返回非 JSON 格式 ({}): {}", e, text.chars().take(120).collect::<String>()))?;
    extract_text_from_response(&cfg.protocol, &val)
}

async fn send_gemini_parts(
    client: &Client,
    cfg: &AiConfig,
    parts: Vec<Value>,
    expect_json: bool,
    media_resolution: Option<&str>,
) -> Result<String, String> {
    validate_config(cfg)?;
    let (url, _) = build_request_spec(cfg, "probe", &[], expect_json)?;
    let body = build_gemini_body(parts, expect_json, media_resolution);
    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Gemini 网络请求失败: {}", e))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取 Gemini 响应失败: {}", e))?;
    if !status.is_success() {
        let snippet: String = text.chars().take(280).collect();
        return Err(format!("HTTP {} : {}", status.as_u16(), snippet));
    }
    let val: Value = serde_json::from_str(&text)
        .map_err(|e| format!("Gemini 返回非 JSON ({}): {}", e, text.chars().take(120).collect::<String>()))?;
    extract_text_from_response("gemini", &val)
}

async fn upload_gemini_file(
    client: &Client,
    cfg: &AiConfig,
    bytes: &[u8],
    mime_type: &str,
    display_name: &str,
) -> Result<(String, String), String> {
    let root = gemini_api_root(cfg);
    let start_url = append_gemini_key(format!("{}/upload/v1beta/files", root), &cfg.api_key);
    let init_resp = client
        .post(&start_url)
        .header("X-Goog-Upload-Protocol", "resumable")
        .header("X-Goog-Upload-Command", "start")
        .header("X-Goog-Upload-Header-Content-Length", bytes.len().to_string())
        .header("X-Goog-Upload-Header-Content-Type", mime_type)
        .json(&json!({ "file": { "display_name": display_name } }))
        .send()
        .await
        .map_err(|e| format!("发起 Gemini Files 上传失败: {}", e))?;

    let init_status = init_resp.status();
    let upload_url = init_resp
        .headers()
        .get("x-goog-upload-url")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    if !init_status.is_success() {
        let err_body = init_resp.text().await.unwrap_or_default();
        return Err(format!(
            "Gemini Files 初始化失败 HTTP {}: {}",
            init_status.as_u16(),
            err_body.chars().take(200).collect::<String>()
        ));
    }
    let upload_url = upload_url
        .filter(|u| !u.is_empty())
        .ok_or_else(|| "Gemini Files 未返回 x-goog-upload-url 上传地址".to_string())?;

    let upload_resp = client
        .post(&upload_url)
        .header("X-Goog-Upload-Offset", "0")
        .header("X-Goog-Upload-Command", "upload, finalize")
        .header("Content-Type", mime_type)
        .body(bytes.to_vec())
        .send()
        .await
        .map_err(|e| format!("上传视频到 Gemini Files 失败: {}", e))?;

    let up_status = upload_resp.status();
    let up_text = upload_resp
        .text()
        .await
        .map_err(|e| format!("读取 Gemini Files 上传响应失败: {}", e))?;
    if !up_status.is_success() {
        return Err(format!(
            "Gemini Files 上传失败 HTTP {}: {}",
            up_status.as_u16(),
            up_text.chars().take(240).collect::<String>()
        ));
    }

    let meta: Value = serde_json::from_str(&up_text)
        .map_err(|e| format!("解析 Gemini Files 元数据失败: {}", e))?;
    let file_obj = meta.get("file").unwrap_or(&meta);
    let file_name = file_obj
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let file_uri = file_obj
        .get("uri")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let mut state = file_obj
        .get("state")
        .and_then(|v| v.as_str())
        .unwrap_or("ACTIVE")
        .to_ascii_uppercase();

    if file_uri.is_empty() || file_name.is_empty() {
        return Err("Gemini Files 上传成功但缺少 file.uri/name".to_string());
    }

    // Poll remote processing state until ACTIVE
    if state == "PROCESSING" {
        let poll_url = append_gemini_key(
            format!("{}/v1beta/{}", root, file_name.trim_start_matches('/')),
            &cfg.api_key,
        );
        for _ in 0..45 {
            tokio::time::sleep(Duration::from_millis(800)).await;
            if AI_CANCELLED.load(Ordering::SeqCst) {
                return Err("已取消视频上传".to_string());
            }
            if let Ok(poll_resp) = client.get(&poll_url).send().await {
                if let Ok(poll_json) = poll_resp.json::<Value>().await {
                    let obj = poll_json.get("file").unwrap_or(&poll_json);
                    if let Some(st) = obj.get("state").and_then(|v| v.as_str()) {
                        state = st.to_ascii_uppercase();
                        if state == "ACTIVE" {
                            break;
                        }
                        if state == "FAILED" {
                            return Err("Gemini 服务端视频解析失败 (state=FAILED)".to_string());
                        }
                    }
                }
            }
        }
        if state != "ACTIVE" {
            return Err("Gemini 视频转码超时，未能进入 ACTIVE 状态".to_string());
        }
    } else if state == "FAILED" {
        return Err("Gemini 服务端拒绝该视频文件 (state=FAILED)".to_string());
    }

    Ok((file_name, file_uri))
}

async fn delete_gemini_file(client: &Client, cfg: &AiConfig, file_name: &str) {
    if file_name.is_empty() {
        return;
    }
    let root = gemini_api_root(cfg);
    let del_url = append_gemini_key(
        format!("{}/v1beta/{}", root, file_name.trim_start_matches('/')),
        &cfg.api_key,
    );
    let _ = client.delete(&del_url).send().await;
}

fn build_tag_scope_instruction(cfg: &AiConfig) -> (usize, String) {
    let max_tags = cfg.tag_count.clamp(1, 15);
    let min_tags = if max_tags <= 2 { 1 } else { 2.min(max_tags) };
    let scope_text = cfg.tag_scope_text.trim();
    if scope_text.is_empty() {
        return (
            max_tags,
            format!("请提供 {} 到 {} 个简短中文标签（结合场景/主体/光影/情绪/景别等）", min_tags, max_tags),
        );
    }

    match cfg.tag_scope_mode.as_str() {
        "strict_list" => (
            max_tags,
            format!(
                "【严格标签范围约束】你的 tags 字段必须严格遵循用户指定的词库或自然语言规则，挑选 {} 到 {} 个最贴合的标签，禁止擅自编造范围之外的新标签。\n标签范围如下：\n{}",
                min_tags, max_tags, scope_text
            ),
        ),
        "prefer_list" => (
            max_tags,
            format!(
                "【优先标签范围参考】请优先从用户指定的标签词库/规则中匹配 {} 到 {} 个标签；仅在明显缺失核心信息时适当补充简短中文标签。\n标签范围如下：\n{}",
                min_tags, max_tags, scope_text
            ),
        ),
        _ => (
            max_tags,
            format!(
                "请提供 {} 到 {} 个简短中文标签，可适当参考以下关键词与说明：\n{}",
                min_tags, max_tags, scope_text
            ),
        ),
    }
}

fn build_single_review_prompt(
    cfg: &AiConfig,
    is_video: bool,
    frame_labels: Option<&[String]>,
    fallback_cover_only: bool,
) -> String {
    let extra = if cfg.custom_prompt.trim().is_empty() {
        String::new()
    } else {
        format!("\n摄影师额外审片偏好：{}", cfg.custom_prompt.trim())
    };
    let (max_tags, tag_rule) = build_tag_scope_instruction(cfg);
    let min_tags = if max_tags <= 2 { 1 } else { 2.min(max_tags) };

    if is_video {
        let visual_source_note = if let Some(labels) = frame_labels {
            let cover_note = if fallback_cover_only {
                "（注意：当前仅取到封面代表帧，请结合有限画面客观评估）"
            } else {
                ""
            };
            format!(
                "\n以下按时间顺序提供了同一视频的 {} 张抽帧画面：{}{}",
                labels.len(),
                labels.join("、"),
                cover_note
            )
        } else {
            "\n以下是压缩后的原生视频片段，请观看全片画面变化、运镜与内容节奏后作答。".to_string()
        };

        format!(
            "你是专业视频后期与摄影审片助手。请客观评估这段视频的画面清晰度/对焦、运镜防抖与节奏、人物动作神态、曝光白平衡与剪辑可用性。{}{}\n{}\n\
请严格只输出一个 JSON 对象，不要包含额外解释，字段格式如下：\n\
{{\n\
  \"rating\": 1到5的整数（5=极佳必留，4=优秀可用，3=普通备选，2=瑕疵较多，1=明显废片）,\n\
  \"recommended_status\": \"keep\" 或 \"pending\" 或 \"reject\",\n\
  \"issues\": [\"如有明显问题从 剧烈抖动/跑焦虚焦/过曝死白/严重欠曝/穿帮遮挡/节奏拖沓 中挑简短词，无明显缺陷则返回 []\"],\n\
  \"tags\": [\"{}到{}个简短中文标签，需严格遵守上文标签范围规则\"],\n\
  \"summary\": \"一句话中文简评，说明画面内容与可用性，不超过42个字\"\n\
}}",
            visual_source_note, extra, tag_rule, min_tags, max_tags
        )
    } else {
        format!(
            "你是专业摄影审片助手。请客观评估这张照片的画质（清晰/跑焦/运动模糊）、人物睁闭眼与表情、曝光（过曝死白/严重欠曝）与构图。{}\n{}\n\
请严格只输出一个 JSON 对象，不要包含额外解释，字段格式如下：\n\
{{\n\
  \"rating\": 1到5的整数（5=惊艳精选，4=优秀保留，3=普通可用，2=瑕疵较多，1=明显废片）,\n\
  \"recommended_status\": \"keep\" 或 \"pending\" 或 \"reject\",\n\
  \"issues\": [\"如有明显问题从 闭眼/跑焦模糊/过曝死白/严重欠曝/构图裁切 中挑简短词，无明显缺陷则返回 []\"],\n\
  \"tags\": [\"{}到{}个简短中文标签，需严格遵守上文标签范围规则\"],\n\
  \"summary\": \"一句话中文简评，不超过38个字\"\n\
}}",
            extra, tag_rule, min_tags, max_tags
        )
    }
}

fn parse_single_review_json(id: &str, v: &Value, max_tags: usize) -> AiReviewItemResult {
    let rating = v
        .get("rating")
        .and_then(|r| r.as_u64())
        .unwrap_or(3)
        .clamp(1, 5) as u8;

    let raw_status = v
        .get("recommended_status")
        .and_then(|s| s.as_str())
        .unwrap_or("pending")
        .trim()
        .to_ascii_lowercase();
    let recommended_status = match raw_status.as_str() {
        "keep" | "reject" | "pending" => raw_status,
        _ => {
            if rating >= 4 {
                "keep".to_string()
            } else if rating <= 1 {
                "reject".to_string()
            } else {
                "pending".to_string()
            }
        }
    };

    let str_list = |key: &str, max_items: usize, strip_hash: bool| -> Vec<String> {
        let mut seen = Vec::new();
        if let Some(arr) = v.get(key).and_then(|a| a.as_array()) {
            for x in arr {
                if let Some(raw) = x.as_str() {
                    let s = if strip_hash {
                        raw.trim().trim_start_matches('#').trim()
                    } else {
                        raw.trim()
                    };
                    if !s.is_empty() && !seen.iter().any(|existing: &String| existing == s) {
                        seen.push(s.to_string());
                        if seen.len() >= max_items {
                            break;
                        }
                    }
                }
            }
        }
        seen
    };

    let summary = v
        .get("summary")
        .and_then(|s| s.as_str())
        .unwrap_or("AI 已完成评估")
        .trim()
        .to_string();

    AiReviewItemResult {
        id: id.to_string(),
        rating,
        recommended_status,
        issues: str_list("issues", 5, false),
        tags: str_list("tags", max_tags.clamp(1, 15), true),
        summary,
        error: None,
    }
}

fn make_http_client(base_or_url: &str) -> Result<Client, String> {
    let lower = base_or_url.to_ascii_lowercase();
    let is_local = lower.contains("127.0.0.1")
        || lower.contains("localhost")
        || lower.contains("[::1]");
    let mut builder = Client::builder()
        .timeout(Duration::from_secs(180))
        .connect_timeout(Duration::from_secs(12));
    if is_local {
        builder = builder.no_proxy();
    }
    builder
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败: {}", e))
}

#[tauri::command]
pub async fn test_ai_connection(config: AiConfig) -> Result<String, String> {
    let (probe_url, _) = build_request_spec(&config, "ping", &[], false)?;
    let client = make_http_client(&probe_url)?;
    let started = Instant::now();
    let reply = send_vision_request(
        &client,
        &config,
        "连接测试：请仅回复 OK",
        &[],
        false,
    )
    .await?;
    let ms = started.elapsed().as_millis();
    let preview: String = reply.chars().take(60).collect();
    Ok(format!("连接成功 ({} ms) · 模型回复: {}", ms, preview))
}

#[tauri::command]
pub fn cancel_ai_review() {
    AI_CANCELLED.store(true, Ordering::SeqCst);
}

fn ai_error_result(id: String, err: String) -> AiReviewItemResult {
    AiReviewItemResult {
        id,
        rating: 0,
        recommended_status: "pending".to_string(),
        issues: Vec::new(),
        tags: Vec::new(),
        summary: String::new(),
        error: Some(err),
    }
}

fn parse_ai_text_to_result(id: &str, raw_text: &str, max_tags: usize) -> AiReviewItemResult {
    match extract_json_value(raw_text) {
        Ok(json_val) => parse_single_review_json(id, &json_val, max_tags),
        Err(e) => ai_error_result(id.to_string(), e),
    }
}

async fn review_single_video_item(
    client: &Client,
    cfg: &AiConfig,
    item: &AiReviewInputItem,
) -> AiReviewItemResult {
    let Some(video_path_str) = item
        .video_path
        .as_deref()
        .or(item.jpg_path.as_deref())
        .or(item.raw_path.as_deref())
        .map(|s| s.to_string())
    else {
        return ai_error_result(item.id.clone(), "缺少可读的视频文件路径".to_string());
    };

    let want_gemini_native = cfg.protocol == "gemini" && cfg.video_mode != "keyframes";
    let force_gemini_native = cfg.protocol == "gemini" && cfg.video_mode == "gemini_native";
    let max_tags = cfg.tag_count.clamp(1, 15);

    if want_gemini_native {
        let vp_clone = video_path_str.clone();
        let target_h = cfg.video_max_dim;
        let proxy_res = spawn_blocking(move || {
            video_ai::prepare_gemini_video_proxy(Path::new(&vp_clone), target_h)
        })
        .await
        .map_err(|e| format!("视频压制任务异常: {}", e))
        .and_then(|r| r);

        match proxy_res {
            Ok(proxy) => {
                let prompt = build_single_review_prompt(cfg, true, None, false);
                let media_res = gemini_media_resolution(cfg);
                // Inline <= 10MB compressed proxy skips extra Files API roundtrips; larger files stream via Gemini Files API
                let send_res = if proxy.bytes.len() <= 10 * 1024 * 1024 {
                    let b64 = encode_base64(&proxy.bytes);
                    let parts = vec![
                        json!({ "text": prompt }),
                        json!({
                            "inline_data": {
                                "mime_type": proxy.mime_type,
                                "data": b64
                            }
                        }),
                    ];
                    send_gemini_parts(client, cfg, parts, true, Some(media_res)).await
                } else {
                    match upload_gemini_file(
                        client,
                        cfg,
                        &proxy.bytes,
                        &proxy.mime_type,
                        &item.base_name,
                    )
                    .await
                    {
                        Ok((remote_name, remote_uri)) => {
                            let parts = vec![
                                json!({ "text": prompt }),
                                json!({
                                    "file_data": {
                                        "mime_type": proxy.mime_type,
                                        "file_uri": remote_uri
                                    }
                                }),
                            ];
                            let res =
                                send_gemini_parts(client, cfg, parts, true, Some(media_res)).await;
                            delete_gemini_file(client, cfg, &remote_name).await;
                            res
                        }
                        Err(e) => Err(e),
                    }
                };
                return match send_res {
                    Ok(raw_text) => parse_ai_text_to_result(&item.id, &raw_text, max_tags),
                    Err(e) => ai_error_result(item.id.clone(), e),
                };
            }
            Err(proxy_err) => {
                if force_gemini_native {
                    return ai_error_result(item.id.clone(), proxy_err);
                }
                // In "auto" mode cleanly fall through to keyframe extraction below
            }
        }
    }

    // Universal keyframe extraction mode (OpenAI-compat / Ollama / Gemini keyframe fallback)
    let vp_clone = video_path_str;
    let frame_count = cfg.video_frame_count.clamp(2, 12);
    let max_frame_dim = cfg.max_image_dim.clamp(256, 1024);
    let kf_res = spawn_blocking(move || {
        video_ai::extract_video_keyframes_base64(Path::new(&vp_clone), frame_count, max_frame_dim)
    })
    .await
    .map_err(|e| format!("视频抽帧任务异常: {}", e))
    .and_then(|r| r);

    match kf_res {
        Ok((frames, _dur, cover_only)) => {
            let labels: Vec<String> = frames.iter().map(|(l, _)| l.clone()).collect();
            let b64s: Vec<String> = frames.into_iter().map(|(_, b)| b).collect();
            let prompt = build_single_review_prompt(cfg, true, Some(&labels), cover_only);
            let res = if cfg.protocol == "gemini" {
                let mut parts = vec![json!({ "text": prompt })];
                for b64 in &b64s {
                    parts.push(json!({
                        "inline_data": {
                            "mime_type": "image/jpeg",
                            "data": b64
                        }
                    }));
                }
                send_gemini_parts(
                    client,
                    cfg,
                    parts,
                    true,
                    Some(gemini_media_resolution(cfg)),
                )
                .await
            } else {
                send_vision_request(client, cfg, &prompt, &b64s, true).await
            };
            match res {
                Ok(raw_text) => parse_ai_text_to_result(&item.id, &raw_text, max_tags),
                Err(e) => ai_error_result(item.id.clone(), e),
            }
        }
        Err(e) => ai_error_result(item.id.clone(), e),
    }
}

#[tauri::command]
pub async fn ai_review_batch(
    app: AppHandle,
    config: AiConfig,
    items: Vec<AiReviewInputItem>,
) -> Result<AiBatchResult, String> {
    validate_config(&config)?;
    AI_CANCELLED.store(false, Ordering::SeqCst);

    let limit = config.max_batch_count.clamp(1, 100);
    let capped_items: Vec<AiReviewInputItem> = items.into_iter().take(limit).collect();
    let total = capped_items.len();
    if total == 0 {
        return Ok(AiBatchResult {
            results: Vec::new(),
            cancelled: false,
            succeeded: 0,
            failed: 0,
        });
    }

    let (probe_url, _) = build_request_spec(&config, "ping", &[], true)?;
    let client = make_http_client(&probe_url)?;
    let sem = Arc::new(Semaphore::new(2));
    let photo_prompt = Arc::new(build_single_review_prompt(&config, false, None, false));
    let max_tags = config.tag_count.clamp(1, 15);
    let cfg_arc = Arc::new(config);
    let mut results = Vec::with_capacity(total);
    let mut cancelled = false;

    for (idx, item) in capped_items.into_iter().enumerate() {
        if AI_CANCELLED.load(Ordering::SeqCst) {
            cancelled = true;
            break;
        }
        let _ = app.emit(
            "ai-review-progress",
            AiProgress {
                current: idx + 1,
                total,
                file_name: item.base_name.clone(),
            },
        );

        let _permit = sem.clone().acquire_owned().await.map_err(|e| e.to_string())?;
        if AI_CANCELLED.load(Ordering::SeqCst) {
            cancelled = true;
            break;
        }

        if item.media_type == "video" {
            let video_res = review_single_video_item(&client, &cfg_arc, &item).await;
            results.push(video_res);
            continue;
        }

        let jpg_opt = item.jpg_path.clone();
        let raw_opt = item.raw_path.clone();
        let max_dim = cfg_arc.max_image_dim;
        let b64_res = spawn_blocking(move || {
            prepare_ai_jpeg_base64(jpg_opt.as_deref(), raw_opt.as_deref(), max_dim)
        })
        .await
        .map_err(|e| format!("图像预处理异常: {}", e))?;

        let item_result = match b64_res {
            Ok(b64) => match send_vision_request(&client, &cfg_arc, &photo_prompt, &[b64], true).await {
                Ok(raw_text) => parse_ai_text_to_result(&item.id, &raw_text, max_tags),
                Err(e) => ai_error_result(item.id, e),
            },
            Err(e) => ai_error_result(item.id, e),
        };
        results.push(item_result);
    }

    let succeeded = results.iter().filter(|r| r.error.is_none()).count();
    let failed = results.len() - succeeded;
    Ok(AiBatchResult {
        results,
        cancelled,
        succeeded,
        failed,
    })
}

#[tauri::command]
pub async fn ai_pick_best_in_burst(
    config: AiConfig,
    items: Vec<AiReviewInputItem>,
) -> Result<AiBurstPickResult, String> {
    validate_config(&config)?;
    if items.len() < 2 {
        return Err("连拍优选至少需要 2 张照片".to_string());
    }

    let candidates: Vec<AiReviewInputItem> = items.into_iter().take(6).collect();
    let mut b64_list = Vec::with_capacity(candidates.len());
    let mut manifest = Vec::with_capacity(candidates.len());

    for (idx, it) in candidates.iter().enumerate() {
        let jpg_opt = it.jpg_path.clone();
        let raw_opt = it.raw_path.clone();
        let max_dim = config.max_image_dim.min(1024);
        let b64 = spawn_blocking(move || {
            prepare_ai_jpeg_base64(jpg_opt.as_deref(), raw_opt.as_deref(), max_dim)
        })
        .await
        .map_err(|e| format!("连拍图预处理异常: {}", e))??;
        b64_list.push(b64);
        let sharp_note = it
            .sharpness_score
            .map(|s| format!("（算法对焦清晰度分: {:.1}）", s))
            .unwrap_or_default();
        manifest.push(format!(
            "第 {} 张：文件名={}，id=\"{}\"{}",
            idx + 1,
            it.base_name,
            it.id,
            sharp_note
        ));
    }

    let extra = if config.custom_prompt.trim().is_empty() {
        String::new()
    } else {
        format!("\n摄影师选片要求：{}", config.custom_prompt.trim())
    };
    let prompt = format!(
        "你正在从同一组连拍照片中选出最佳 1 张成片。请综合对焦清晰度、人物是否睁眼及表情自然度、姿态构图与高光曝光（参考已给出的算法清晰度分数）。{}\n\
候选列表：\n{}\n\
请严格只输出一个 JSON 对象：\n\
{{\n\
  \"best_id\": \"必须精确填入胜出照片列表中的 id 字符串\",\n\
  \"reason\": \"一句话中文解释为何这张胜出（如表情自然+眼睛合焦锐利）\",\n\
  \"rankings\": [\n\
    {{ \"id\": \"候选id\", \"score\": 1到100整数, \"note\": \"简短评价如 轻微闭眼 / 最佳瞬间\" }}\n\
  ]\n\
}}",
        extra,
        manifest.join("\n")
    );

    let (probe_url, _) = build_request_spec(&config, "pick", &[], true)?;
    let client = make_http_client(&probe_url)?;
    let raw_text = send_vision_request(&client, &config, &prompt, &b64_list, true).await?;
    let val = extract_json_value(&raw_text)?;

    let fallback_id = candidates[0].id.clone();
    let best_id_raw = val
        .get("best_id")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .trim();
    let best_id = if candidates.iter().any(|c| c.id == best_id_raw) {
        best_id_raw.to_string()
    } else {
        fallback_id
    };

    let reason = val
        .get("reason")
        .and_then(|s| s.as_str())
        .unwrap_or("综合表情、构图与清晰度推荐此帧")
        .trim()
        .to_string();

    let rankings = val
        .get("rankings")
        .and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|row| {
                    let id = row.get("id")?.as_str()?.trim().to_string();
                    if !candidates.iter().any(|c| c.id == id) {
                        return None;
                    }
                    let score = row.get("score").and_then(|n| n.as_u64()).unwrap_or(70).clamp(0, 100) as u8;
                    let note = row
                        .get("note")
                        .and_then(|s| s.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    Some(AiBurstRankItem { id, score, note })
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(AiBurstPickResult {
        best_id,
        reason,
        rankings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn test_extract_json_strips_fences_and_prose() {
        let raw = "好的，分析如下：\n```json\n{\"rating\": 5, \"recommended_status\": \"keep\", \"issues\": [], \"tags\": [\"人像\", \"逆光\"], \"summary\": \"光影柔和且眼神合焦锐利\"}\n```\n希望有帮助。";
        let v = extract_json_value(raw).unwrap();
        let res = parse_single_review_json("item_1", &v, 5);
        assert_eq!(res.rating, 5);
        assert_eq!(res.recommended_status, "keep");
        assert_eq!(res.tags, vec!["人像", "逆光"]);
        assert!(res.error.is_none());
    }

    #[test]
    fn test_build_request_specs_all_three_protocols() {
        let cfg_oai = AiConfig {
            protocol: "openai_compat".into(),
            base_url: "https://api.example.com/v1/".into(),
            api_key: "sk-test".into(),
            model: "gpt-4o-mini".into(),
            ..Default::default()
        };
        let (url_oai, body_oai) = build_request_spec(&cfg_oai, "hi", &["AAA".into()], true).unwrap();
        assert_eq!(url_oai, "https://api.example.com/v1/chat/completions");
        assert_eq!(body_oai["messages"][0]["content"][1]["type"], "image_url");

        let cfg_gem = AiConfig {
            protocol: "gemini".into(),
            base_url: "".into(),
            api_key: "AIza-test".into(),
            model: "gemini-2.5-flash".into(),
            ..Default::default()
        };
        let (url_gem, body_gem) = build_request_spec(&cfg_gem, "hi", &["BBB".into()], true).unwrap();
        assert_eq!(
            url_gem,
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:generateContent?key=AIza-test"
        );
        assert_eq!(body_gem["contents"][0]["parts"][1]["inline_data"]["data"], "BBB");

        let cfg_oll = AiConfig {
            protocol: "ollama".into(),
            base_url: "http://127.0.0.1:11434".into(),
            api_key: "".into(),
            model: "qwen2.5vl:7b".into(),
            ..Default::default()
        };
        let (url_oll, body_oll) = build_request_spec(&cfg_oll, "hi", &["CCC".into()], true).unwrap();
        assert_eq!(url_oll, "http://127.0.0.1:11434/api/chat");
        assert_eq!(body_oll["messages"][0]["images"][0], "CCC");
        assert_eq!(body_oll["format"], "json");
    }

    #[test]
    fn test_prepare_ai_jpeg_and_mock_openai_http_roundtrip() {
        let tmp_dir = std::env::temp_dir().join("image_select_ai_unit_test");
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();
        let img_path = tmp_dir.join("sample.jpg");
        let img = image::RgbImage::from_pixel(1600, 1200, image::Rgb([180, 110, 75]));
        image::DynamicImage::ImageRgb8(img).save(&img_path).unwrap();

        let b64 = prepare_ai_jpeg_base64(Some(img_path.to_str().unwrap()), None, 768).unwrap();
        assert!(!b64.is_empty());

        // Start one-shot local mock OpenAI HTTP server
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut raw_req = Vec::new();
                let mut buf = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                while let Ok(n) = stream.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    raw_req.extend_from_slice(&buf[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = raw_req.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            let hdr = String::from_utf8_lossy(&raw_req[..pos]);
                            for line in hdr.lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.trim().eq_ignore_ascii_case("Content-Length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(hend) = header_end {
                        if raw_req.len() >= hend + content_len {
                            break;
                        }
                    }
                }
                let payload = serde_json::json!({
                    "choices": [{
                        "message": {
                            "content": "{\"rating\":4,\"recommended_status\":\"keep\",\"issues\":[],\"tags\":[\"人像\",\"暖调\"],\"summary\":\"画面干净色彩自然\"}"
                        }
                    }]
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let cfg = AiConfig {
            enabled: true,
            protocol: "openai_compat".into(),
            base_url: format!("http://{}/v1", addr),
            api_key: "local-mock-key".into(),
            model: "mock-vl".into(),
            ..Default::default()
        };
        let res = rt.block_on(async {
            let client = make_http_client(&cfg.base_url).unwrap();
            let raw = send_vision_request(&client, &cfg, "review", &[b64], true).await?;
            let val = extract_json_value(&raw)?;
            Ok::<AiReviewItemResult, String>(parse_single_review_json("mock_1", &val, 5))
        })
        .unwrap();

        assert_eq!(res.rating, 4);
        assert_eq!(res.recommended_status, "keep");
        assert_eq!(res.tags, vec!["人像", "暖调"]);
        assert_eq!(res.summary, "画面干净色彩自然");

        let _ = handle.join();
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_validation_and_multi_protocol_response_extraction() {
        let missing_key = AiConfig {
            protocol: "openai_compat".into(),
            base_url: "https://api.siliconflow.cn/v1".into(),
            api_key: "".into(),
            model: "Qwen/Qwen2.5-VL-7B-Instruct".into(),
            ..Default::default()
        };
        assert!(validate_config(&missing_key).is_err());

        let local_ollama = AiConfig {
            protocol: "ollama".into(),
            base_url: "http://127.0.0.1:11434".into(),
            api_key: "".into(),
            model: "qwen2.5vl:7b".into(),
            ..Default::default()
        };
        assert!(validate_config(&local_ollama).is_ok());

        let gem_json = json!({
            "candidates": [{ "content": { "parts": [{ "text": "{\"rating\":5}" }] } }]
        });
        assert_eq!(extract_text_from_response("gemini", &gem_json).unwrap(), "{\"rating\":5}");

        let ollama_json = json!({ "message": { "content": "{\"rating\":3}" } });
        assert_eq!(extract_text_from_response("ollama", &ollama_json).unwrap(), "{\"rating\":3}");
    }

    #[test]
    fn test_ai_pick_best_in_burst_roundtrip_and_fallback() {
        let tmp_dir = std::env::temp_dir().join("image_select_ai_burst_unit_test");
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();
        let p1 = tmp_dir.join("burst1.jpg");
        let p2 = tmp_dir.join("burst2.jpg");
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(640, 480, image::Rgb([80, 90, 100])))
            .save(&p1)
            .unwrap();
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(640, 480, image::Rgb([120, 140, 160])))
            .save(&p2)
            .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut raw_req = Vec::new();
                let mut buf = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                while let Ok(n) = stream.read(&mut buf) {
                    if n == 0 { break; }
                    raw_req.extend_from_slice(&buf[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = raw_req.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            let hdr = String::from_utf8_lossy(&raw_req[..pos]);
                            for line in hdr.lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.trim().eq_ignore_ascii_case("Content-Length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(hend) = header_end {
                        if raw_req.len() >= hend + content_len { break; }
                    }
                }
                let payload = json!({
                    "choices": [{
                        "message": {
                            "content": "{\"best_id\":\"b2\",\"reason\":\"第2张眼神睁开且锐度最高\",\"rankings\":[{\"id\":\"b2\",\"score\":94,\"note\":\"最佳瞬间\"},{\"id\":\"b1\",\"score\":72,\"note\":\"轻微眨眼\"}]}"
                        }
                    }]
                }).to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let cfg = AiConfig {
            enabled: true,
            protocol: "openai_compat".into(),
            base_url: format!("http://{}/v1", addr),
            api_key: "".into(),
            model: "mock-vl".into(),
            ..Default::default()
        };
        let picked = rt.block_on(ai_pick_best_in_burst(
            cfg,
            vec![
                AiReviewInputItem {
                    id: "b1".into(),
                    base_name: "burst1".into(),
                    media_type: "image".into(),
                    jpg_path: Some(p1.to_string_lossy().into()),
                    raw_path: None,
                    video_path: None,
                    sharpness_score: Some(42.0),
                },
                AiReviewInputItem {
                    id: "b2".into(),
                    base_name: "burst2".into(),
                    media_type: "image".into(),
                    jpg_path: Some(p2.to_string_lossy().into()),
                    raw_path: None,
                    video_path: None,
                    sharpness_score: Some(91.5),
                },
            ],
        )).unwrap();

        assert_eq!(picked.best_id, "b2");
        assert!(picked.reason.contains("眼神"));
        assert_eq!(picked.rankings.len(), 2);

        let _ = handle.join();
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_tag_scope_prompt_and_custom_tag_count() {
        let cfg = AiConfig {
            tag_count: 8,
            tag_scope_mode: "strict_list".into(),
            tag_scope_text: "人像, 逆光, 微笑, 婚礼现场".into(),
            ..Default::default()
        };
        let prompt = build_single_review_prompt(&cfg, true, Some(&["第 1/2 帧 (00:02)".into(), "第 2/2 帧 (00:08)".into()]), false);
        assert!(prompt.contains("严格标签范围约束"));
        assert!(prompt.contains("人像, 逆光, 微笑, 婚礼现场"));
        assert!(prompt.contains("2到8个简短中文标签"));
        assert!(prompt.contains("第 1/2 帧 (00:02)"));

        let prefer_cfg = AiConfig {
            tag_count: 10,
            tag_scope_mode: "prefer_list".into(),
            tag_scope_text: "请根据场景、情绪和光线打标签".into(),
            ..Default::default()
        };
        let prefer_prompt = build_single_review_prompt(&prefer_cfg, true, None, false);
        assert!(prefer_prompt.contains("优先标签范围参考"));
        assert!(prefer_prompt.contains("请根据场景、情绪和光线打标签"));
        assert!(prefer_prompt.contains("2到10个简短中文标签"));

        let val = json!({
            "rating": 5,
            "recommended_status": "keep",
            "issues": [],
            "tags": ["#人像", "逆光", "人像", "微笑", "婚礼现场", "航拍", "街头", "夜景", "室内"],
            "summary": "构图流畅"
        });
        let parsed = parse_single_review_json("vid_1", &val, 7);
        assert_eq!(parsed.tags.len(), 7);
        assert_eq!(parsed.tags[0], "人像");
        assert_eq!(parsed.tags.iter().filter(|t| *t == "人像").count(), 1);
    }

    #[test]
    fn test_gemini_native_resumable_upload_and_media_resolution_mock() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let mut seen_requests = Vec::new();
            for _ in 0..4 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut raw_req = Vec::new();
                let mut buf = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                while let Ok(n) = stream.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    raw_req.extend_from_slice(&buf[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = raw_req.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            let hdr = String::from_utf8_lossy(&raw_req[..pos]);
                            for line in hdr.lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.trim().eq_ignore_ascii_case("Content-Length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(hend) = header_end {
                        if raw_req.len() >= hend + content_len {
                            break;
                        }
                    }
                }
                let hend = header_end.unwrap_or(raw_req.len());
                let req_head = String::from_utf8_lossy(&raw_req[..hend]).to_string();
                let req_body = String::from_utf8_lossy(&raw_req[hend..]).to_string();
                let first_line = req_head.lines().next().unwrap_or("").to_string();
                seen_requests.push((first_line.clone(), req_body.clone()));

                let resp = if first_line.starts_with("POST /upload/v1beta/files") {
                    let up_url = format!("http://{}/upload_session/1", addr);
                    format!(
                        "HTTP/1.1 200 OK\r\nx-goog-upload-url: {}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}",
                        up_url
                    )
                } else if first_line.starts_with("POST /upload_session/1") {
                    let body = json!({
                        "file": {
                            "name": "files/mock123",
                            "uri": "https://generativelanguage.googleapis.com/v1beta/files/mock123",
                            "state": "ACTIVE"
                        }
                    })
                    .to_string();
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                } else if first_line.contains(":generateContent") {
                    let body = json!({
                        "candidates": [{
                            "content": {
                                "parts": [{
                                    "text": "{\"rating\":5,\"recommended_status\":\"keep\",\"issues\":[],\"tags\":[\"海边日落\",\"逆光\"],\"summary\":\"视频稳定顺滑\"}"
                                }]
                            }
                        }]
                    })
                    .to_string();
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_string()
                };
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
            seen_requests
        });

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let cfg = AiConfig {
            enabled: true,
            protocol: "gemini".into(),
            base_url: format!("http://{}", addr),
            api_key: "AIzaMockKey".into(),
            model: "gemini-3.5-flash-lite".into(),
            gemini_media_resolution: "low".into(),
            ..Default::default()
        };

        let result = rt.block_on(async {
            let client = make_http_client(&cfg.base_url).unwrap();
            let (name, uri) = upload_gemini_file(&client, &cfg, b"MOCK_MP4_BYTES", "video/mp4", "clip.mp4").await?;
            let parts = vec![
                json!({ "text": "review video" }),
                json!({ "file_data": { "mime_type": "video/mp4", "file_uri": uri } }),
            ];
            let raw = send_gemini_parts(&client, &cfg, parts, true, Some(gemini_media_resolution(&cfg))).await?;
            delete_gemini_file(&client, &cfg, &name).await;
            extract_json_value(&raw)
        }).unwrap();

        let parsed = parse_single_review_json("v1", &result, 5);
        assert_eq!(parsed.rating, 5);
        assert_eq!(parsed.tags, vec!["海边日落", "逆光"]);

        let reqs = handle.join().unwrap();
        assert_eq!(reqs.len(), 4);
        assert!(reqs[0].0.starts_with("POST /upload/v1beta/files"));
        assert!(reqs[1].0.starts_with("POST /upload_session/1"));
        assert!(reqs[2].1.contains("MEDIA_RESOLUTION_LOW"));
        assert!(reqs[3].0.starts_with("DELETE /v1beta/files/mock123"));
    }
}
