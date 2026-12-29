use image::{imageops::FilterType, ImageEncoder};
use reqwest::{Client, RequestBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::async_runtime::spawn_blocking;
use tauri::{AppHandle, Emitter};
use tokio::sync::{watch, Semaphore};

use crate::library::AiConfig;
use crate::media;
use crate::video_ai;

#[derive(Clone)]
struct BatchCancel {
    flag: Arc<AtomicBool>,
    rx: watch::Receiver<bool>,
    tx: Arc<watch::Sender<bool>>,
}

impl BatchCancel {
    fn new() -> Self {
        let (tx, rx) = watch::channel(false);
        Self {
            flag: Arc::new(AtomicBool::new(false)),
            rx,
            tx: Arc::new(tx),
        }
    }

    fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        let _ = self.tx.send(true);
    }

    async fn cancelled(&self) {
        let mut rx = self.rx.clone();
        if *rx.borrow_and_update() || self.is_cancelled() {
            return;
        }
        let _ = rx.changed().await;
    }
}

static ACTIVE_CANCEL_SEQ: AtomicU64 = AtomicU64::new(1);

fn active_cancel_registry() -> &'static Mutex<Vec<(u64, BatchCancel)>> {
    static REGISTRY: OnceLock<Mutex<Vec<(u64, BatchCancel)>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Vec::new()))
}

struct ActiveCancelGuard(u64);
impl Drop for ActiveCancelGuard {
    fn drop(&mut self) {
        let mut reg = active_cancel_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        reg.retain(|(id, _)| *id != self.0);
    }
}

fn register_batch_cancel() -> (BatchCancel, ActiveCancelGuard) {
    let id = ACTIVE_CANCEL_SEQ.fetch_add(1, Ordering::SeqCst);
    let cancel = BatchCancel::new();
    let mut reg = active_cancel_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    reg.push((id, cancel.clone()));
    (cancel, ActiveCancelGuard(id))
}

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

fn scrub_secret(text: &str, api_key: &str) -> String {
    let key = api_key.trim();
    if key.is_empty() {
        text.to_string()
    } else {
        text.replace(key, "[REDACTED]")
    }
}

fn format_reqwest_error(prefix: &str, err: reqwest::Error, api_key: &str) -> String {
    let clean = err.without_url();
    scrub_secret(&format!("{}: {}", prefix, clean), api_key)
}

fn apply_gemini_auth(req: RequestBuilder, cfg: &AiConfig) -> RequestBuilder {
    let k = cfg.api_key.trim();
    if k.is_empty() {
        req
    } else {
        req.header("x-goog-api-key", k)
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
        json!({ "temperature": 0.1, "maxOutputTokens": 1024 })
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
            let url = if root.contains(":generateContent") {
                root.to_string()
            } else if root.ends_with("/v1beta") || root.ends_with("/v1") {
                format!("{}/models/{}:generateContent", root, model)
            } else {
                format!("{}/v1beta/models/{}:generateContent", root, model)
            };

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
                    .filter(|item| item.get("thought").and_then(|b| b.as_bool()) != Some(true))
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
        if protocol == "gemini" {
            let block_reason = v
                .pointer("/promptFeedback/blockReason")
                .and_then(|r| r.as_str())
                .filter(|s| !s.trim().is_empty());
            let finish_reason = v
                .pointer("/candidates/0/finishReason")
                .and_then(|r| r.as_str())
                .filter(|s| !s.trim().is_empty());
            if block_reason.is_some() || finish_reason.is_some() {
                let mut reasons = Vec::new();
                if let Some(br) = block_reason {
                    reasons.push(format!("blockReason={}", br));
                }
                if let Some(fr) = finish_reason {
                    reasons.push(format!("finishReason={}", fr));
                }
                return Err(format!("Gemini 返回为空（{}）", reasons.join(", ")));
            }
        }
        Err("模型返回为空，请检查模型是否支持视觉输入及参数格式".to_string())
    } else {
        Ok(trimmed)
    }
}

/// Extracts the first valid balanced JSON object from raw model output (strips markdown fences / prose).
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

    if !cleaned.contains('{') {
        return Err(format!(
            "未在回复中找到有效 JSON：{}",
            cleaned.chars().take(120).collect::<String>()
        ));
    }

    let mut scan_from = 0usize;
    let mut saw_balanced = false;
    let mut last_parse_err: Option<String> = None;

    while let Some(rel_start) = cleaned[scan_from..].find('{') {
        let start = scan_from + rel_start;
        let mut depth = 0i32;
        let mut in_string = false;
        let mut escape = false;
        let mut found_end: Option<usize> = None;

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
                        found_end = Some(start + offset);
                        break;
                    }
                }
                _ => {}
            }
        }

        if let Some(end_idx) = found_end {
            saw_balanced = true;
            let slice = &cleaned[start..=end_idx];
            match serde_json::from_str::<Value>(slice) {
                Ok(v) if v.is_object() => return Ok(v),
                Ok(_) => {}
                Err(e) => {
                    last_parse_err = Some(format!("解析模型 JSON 失败: {}", e));
                }
            }
        }

        scan_from = start + 1;
    }

    if let Some(err) = last_parse_err {
        Err(err)
    } else if saw_balanced {
        Err("未在回复中找到有效 JSON 对象".to_string())
    } else {
        Err("模型返回的 JSON 结构不完整".to_string())
    }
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
    if cfg.protocol == "gemini" {
        req = apply_gemini_auth(req, cfg);
    } else if !cfg.api_key.trim().is_empty() {
        req = req.bearer_auth(cfg.api_key.trim());
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format_reqwest_error("网络请求失败", e, &cfg.api_key))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format_reqwest_error("读取响应内容失败", e, &cfg.api_key))?;

    if !status.is_success() {
        let snippet: String = scrub_secret(&text, &cfg.api_key).chars().take(260).collect();
        return Err(format!("HTTP {} : {}", status.as_u16(), snippet));
    }

    let val: Value = serde_json::from_str(&text).map_err(|e| {
        let clean_snip: String = scrub_secret(&text, &cfg.api_key).chars().take(120).collect();
        format!("接口返回非 JSON 格式 ({}): {}", e, clean_snip)
    })?;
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
    let resp = apply_gemini_auth(client.post(&url), cfg)
        .json(&body)
        .send()
        .await
        .map_err(|e| format_reqwest_error("Gemini 网络请求失败", e, &cfg.api_key))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format_reqwest_error("读取 Gemini 响应失败", e, &cfg.api_key))?;
    if !status.is_success() {
        let snippet: String = scrub_secret(&text, &cfg.api_key).chars().take(280).collect();
        return Err(format!("HTTP {} : {}", status.as_u16(), snippet));
    }
    let val: Value = serde_json::from_str(&text).map_err(|e| {
        let clean_snip: String = scrub_secret(&text, &cfg.api_key).chars().take(120).collect();
        format!("Gemini 返回非 JSON ({}): {}", e, clean_snip)
    })?;
    extract_text_from_response("gemini", &val)
}

async fn upload_gemini_file(
    client: &Client,
    cfg: &AiConfig,
    video: video_ai::GeminiPreparedVideo,
    display_name: &str,
    cancel: Option<&BatchCancel>,
) -> Result<(String, String), String> {
    let is_cancelled = || cancel.is_some_and(|c| c.is_cancelled());
    if is_cancelled() {
        return Err("已取消视频上传".to_string());
    }

    let root = gemini_api_root(cfg);
    let start_url = format!("{}/upload/v1beta/files", root);
    let init_req = apply_gemini_auth(client.post(&start_url), cfg)
        .header("X-Goog-Upload-Protocol", "resumable")
        .header("X-Goog-Upload-Command", "start")
        .header("X-Goog-Upload-Header-Content-Length", video.byte_len.to_string())
        .header("X-Goog-Upload-Header-Content-Type", video.mime_type)
        .json(&json!({ "file": { "display_name": display_name } }));

    let init_resp = if let Some(c) = cancel {
        tokio::select! {
            biased;
            _ = c.cancelled() => return Err("已取消视频上传".to_string()),
            r = init_req.send() => r,
        }
    } else {
        init_req.send().await
    }
    .map_err(|e| format_reqwest_error("发起 Gemini Files 上传失败", e, &cfg.api_key))?;

    let init_status = init_resp.status();
    let upload_url = init_resp
        .headers()
        .get("x-goog-upload-url")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    if !init_status.is_success() {
        let err_body = init_resp.text().await.unwrap_or_default();
        let snippet: String = scrub_secret(&err_body, &cfg.api_key).chars().take(200).collect();
        return Err(format!(
            "Gemini Files 初始化失败 HTTP {}: {}",
            init_status.as_u16(),
            snippet
        ));
    }
    let upload_url = upload_url
        .filter(|u| !u.is_empty())
        .ok_or_else(|| "Gemini Files 未返回 x-goog-upload-url 上传地址".to_string())?;

    let up_req = client
        .post(&upload_url)
        .header("X-Goog-Upload-Offset", "0")
        .header("X-Goog-Upload-Command", "upload, finalize")
        .header("Content-Type", video.mime_type)
        .header(reqwest::header::CONTENT_LENGTH, video.byte_len)
        .body(tokio::fs::File::from_std(video.file));

    let upload_resp = if let Some(c) = cancel {
        tokio::select! {
            biased;
            _ = c.cancelled() => return Err("已取消视频上传".to_string()),
            r = up_req.send() => r,
        }
    } else {
        up_req.send().await
    }
    .map_err(|e| format_reqwest_error("上传视频到 Gemini Files 失败", e, &cfg.api_key))?;

    let up_status = upload_resp.status();
    let up_text = upload_resp
        .text()
        .await
        .map_err(|e| format_reqwest_error("读取 Gemini Files 上传响应失败", e, &cfg.api_key))?;
    if !up_status.is_success() {
        let snippet: String = scrub_secret(&up_text, &cfg.api_key).chars().take(240).collect();
        return Err(format!(
            "Gemini Files 上传失败 HTTP {}: {}",
            up_status.as_u16(),
            snippet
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
        if !file_name.is_empty() {
            delete_gemini_file(client, cfg, &file_name).await;
        }
        return Err("Gemini Files 上传成功但缺少 file.uri/name".to_string());
    }

    if is_cancelled() {
        delete_gemini_file(client, cfg, &file_name).await;
        return Err("已取消视频上传".to_string());
    }

    // Poll remote processing state until ACTIVE
    if state == "PROCESSING" {
        let poll_url = format!("{}/v1beta/{}", root, file_name.trim_start_matches('/'));
        for _ in 0..45 {
            if let Some(c) = cancel {
                tokio::select! {
                    biased;
                    _ = c.cancelled() => {
                        delete_gemini_file(client, cfg, &file_name).await;
                        return Err("已取消视频上传".to_string());
                    }
                    _ = tokio::time::sleep(Duration::from_millis(800)) => {}
                }
            } else {
                tokio::time::sleep(Duration::from_millis(800)).await;
            }
            if is_cancelled() {
                delete_gemini_file(client, cfg, &file_name).await;
                return Err("已取消视频上传".to_string());
            }

            let poll_send = apply_gemini_auth(client.get(&poll_url), cfg).send();
            let poll_res = if let Some(c) = cancel {
                tokio::select! {
                    biased;
                    _ = c.cancelled() => {
                        delete_gemini_file(client, cfg, &file_name).await;
                        return Err("已取消视频上传".to_string());
                    }
                    r = poll_send => r,
                }
            } else {
                poll_send.await
            };

            if let Ok(poll_resp) = poll_res {
                let poll_status = poll_resp.status();
                if !poll_status.is_success() {
                    let err_body = poll_resp.text().await.unwrap_or_default();
                    if poll_status.is_client_error() && poll_status.as_u16() != 429 {
                        delete_gemini_file(client, cfg, &file_name).await;
                        let snippet: String =
                            scrub_secret(&err_body, &cfg.api_key).chars().take(200).collect();
                        return Err(format!(
                            "Gemini Files 状态查询失败 HTTP {}: {}",
                            poll_status.as_u16(),
                            snippet
                        ));
                    }
                    continue;
                }
                if let Ok(poll_json) = poll_resp.json::<Value>().await {
                    let obj = poll_json.get("file").unwrap_or(&poll_json);
                    if let Some(st) = obj.get("state").and_then(|v| v.as_str()) {
                        state = st.to_ascii_uppercase();
                        if state == "ACTIVE" {
                            break;
                        }
                        if state == "FAILED" {
                            delete_gemini_file(client, cfg, &file_name).await;
                            return Err("Gemini 服务端视频解析失败 (state=FAILED)".to_string());
                        }
                    }
                }
            }
        }
        if state != "ACTIVE" {
            delete_gemini_file(client, cfg, &file_name).await;
            return Err("Gemini 视频转码超时，未能进入 ACTIVE 状态".to_string());
        }
    } else if state == "FAILED" {
        delete_gemini_file(client, cfg, &file_name).await;
        return Err("Gemini 服务端拒绝该视频文件 (state=FAILED)".to_string());
    }

    Ok((file_name, file_uri))
}

async fn delete_gemini_file(client: &Client, cfg: &AiConfig, file_name: &str) {
    if file_name.is_empty() {
        return;
    }
    let root = gemini_api_root(cfg);
    let del_url = format!("{}/v1beta/{}", root, file_name.trim_start_matches('/'));
    let _ = tokio::time::timeout(
        Duration::from_secs(8),
        apply_gemini_auth(client.delete(&del_url), cfg).send(),
    )
    .await;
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

fn parse_single_review_json(id: &str, v: &Value, max_tags: usize) -> Result<AiReviewItemResult, String> {
    if !v.is_object() {
        return Err("模型返回 JSON 不是对象".to_string());
    }
    if let Some(err_val) = v.get("error").filter(|e| !e.is_null()) {
        return Err(format!("模型返回错误: {}", err_val));
    }

    let rating_i64 = v
        .get("rating")
        .and_then(|r| r.as_i64())
        .ok_or_else(|| "模型返回缺少有效的 rating 整数（1..=5）".to_string())?;
    if !(1..=5).contains(&rating_i64) {
        return Err(format!("模型返回 rating 超出 1..=5 范围: {}", rating_i64));
    }
    let rating = rating_i64 as u8;

    let recommended_status = v
        .get("recommended_status")
        .and_then(|s| s.as_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| matches!(s.as_str(), "keep" | "reject" | "pending"))
        .ok_or_else(|| "模型返回缺少有效的 recommended_status（keep/pending/reject）".to_string())?;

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

    let summary = match v.get("summary") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(_) => return Err("模型返回 summary 不是字符串".to_string()),
    };

    Ok(AiReviewItemResult {
        id: id.to_string(),
        rating,
        recommended_status,
        issues: str_list("issues", 5, false),
        tags: str_list("tags", max_tags.clamp(1, 15), true),
        summary,
        error: None,
    })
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
    let reg = active_cancel_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    for (_, cancel) in reg.iter() {
        cancel.cancel();
    }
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
    match extract_json_value(raw_text).and_then(|json_val| parse_single_review_json(id, &json_val, max_tags)) {
        Ok(res) => res,
        Err(e) => ai_error_result(id.to_string(), e),
    }
}

async fn review_single_video_item(
    client: &Client,
    cfg: &AiConfig,
    item: &AiReviewInputItem,
    cancel: &BatchCancel,
) -> Option<AiReviewItemResult> {
    if cancel.is_cancelled() {
        return None;
    }
    let Some(video_path_str) = item
        .video_path
        .as_deref()
        .or(item.jpg_path.as_deref())
        .or(item.raw_path.as_deref())
        .map(|s| s.to_string())
    else {
        return Some(ai_error_result(
            item.id.clone(),
            "缺少可读的视频文件路径".to_string(),
        ));
    };

    let want_gemini_native = cfg.protocol == "gemini" && cfg.video_mode != "keyframes";
    let force_gemini_native = cfg.protocol == "gemini" && cfg.video_mode == "gemini_native";
    let max_tags = cfg.tag_count.clamp(1, 15);

    if want_gemini_native {
        let vp_clone = video_path_str.clone();
        let target_h = cfg.video_max_dim;
        let cancel_flag = Arc::clone(&cancel.flag);
        let proxy_res = spawn_blocking(move || {
            video_ai::prepare_gemini_video_proxy_cancellable(
                Path::new(&vp_clone),
                target_h,
                Some(&cancel_flag),
            )
        })
        .await
        .map_err(|e| format!("视频压制任务异常: {}", e))
        .and_then(|r| r);

        if cancel.is_cancelled() {
            return None;
        }

        match proxy_res {
            Ok(proxy) => {
                let prompt = build_single_review_prompt(cfg, true, None, false);
                let media_res = gemini_media_resolution(cfg);
                // Inline <= 10MB compressed proxy skips extra Files API roundtrips; larger files stream via Gemini Files API
                let mime_type = proxy.mime_type;
                let send_res = if proxy.fits_inline() {
                    let bytes = tokio::select! {
                        biased;
                        _ = cancel.cancelled() => return None,
                        r = proxy.read_inline() => match r {
                            Ok(data) => data,
                            Err(e) => return Some(ai_error_result(item.id.clone(), e)),
                        },
                    };
                    let b64 = encode_base64(&bytes);
                    drop(bytes);
                    let parts = vec![
                        json!({ "text": prompt }),
                        json!({
                            "inline_data": {
                                "mime_type": mime_type,
                                "data": b64
                            }
                        }),
                    ];
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => return None,
                        r = send_gemini_parts(client, cfg, parts, true, Some(media_res)) => r,
                    }
                } else {
                    match upload_gemini_file(
                        client,
                        cfg,
                        proxy,
                        &item.base_name,
                        Some(cancel),
                    )
                    .await
                    {
                        Ok((remote_name, remote_uri)) => {
                            let parts = vec![
                                json!({ "text": prompt }),
                                json!({
                                    "file_data": {
                                        "mime_type": mime_type,
                                        "file_uri": remote_uri
                                    }
                                }),
                            ];
                            let (was_cancelled, res) = tokio::select! {
                                biased;
                                _ = cancel.cancelled() => (true, Err("已取消视频审片".to_string())),
                                r = send_gemini_parts(client, cfg, parts, true, Some(media_res)) => (false, r),
                            };
                            delete_gemini_file(client, cfg, &remote_name).await;
                            if was_cancelled {
                                return None;
                            }
                            res
                        }
                        Err(e) => {
                            if cancel.is_cancelled() {
                                return None;
                            }
                            Err(e)
                        }
                    }
                };
                return Some(match send_res {
                    Ok(raw_text) => parse_ai_text_to_result(&item.id, &raw_text, max_tags),
                    Err(e) => ai_error_result(item.id.clone(), e),
                });
            }
            Err(proxy_err) => {
                if force_gemini_native {
                    return Some(ai_error_result(item.id.clone(), proxy_err));
                }
                // In "auto" mode cleanly fall through to keyframe extraction below
            }
        }
    }

    if cancel.is_cancelled() {
        return None;
    }

    // Universal keyframe extraction mode (OpenAI-compat / Ollama / Gemini keyframe fallback)
    let vp_clone = video_path_str;
    let frame_count = cfg.video_frame_count.clamp(2, 12);
    let max_frame_dim = cfg.max_image_dim.clamp(256, 1024);
    let cancel_flag = Arc::clone(&cancel.flag);
    let kf_res = spawn_blocking(move || {
        video_ai::extract_video_keyframes_base64_cancellable(
            Path::new(&vp_clone),
            frame_count,
            max_frame_dim,
            Some(&cancel_flag),
        )
    })
    .await
    .map_err(|e| format!("视频抽帧任务异常: {}", e))
    .and_then(|r| r);

    if cancel.is_cancelled() {
        return None;
    }

    Some(match kf_res {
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
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return None,
                    r = send_gemini_parts(
                        client,
                        cfg,
                        parts,
                        true,
                        Some(gemini_media_resolution(cfg)),
                    ) => r,
                }
            } else {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return None,
                    r = send_vision_request(client, cfg, &prompt, &b64s, true) => r,
                }
            };
            match res {
                Ok(raw_text) => parse_ai_text_to_result(&item.id, &raw_text, max_tags),
                Err(e) => ai_error_result(item.id.clone(), e),
            }
        }
        Err(e) => ai_error_result(item.id.clone(), e),
    })
}

struct MonotonicProgressTracker<F> {
    completed: Mutex<usize>,
    total: usize,
    emit_fn: F,
}

impl<F> MonotonicProgressTracker<F>
where
    F: Fn(AiProgress),
{
    fn new(total: usize, emit_fn: F) -> Self {
        Self {
            completed: Mutex::new(0),
            total,
            emit_fn,
        }
    }

    fn record_completion(&self, file_name: &str) {
        let mut guard = self.completed.lock().unwrap_or_else(|e| e.into_inner());
        let next = (*guard + 1).min(self.total);
        *guard = next;
        (self.emit_fn)(AiProgress {
            current: next,
            total: self.total,
            file_name: file_name.to_string(),
        });
    }
}

async fn run_ai_review_batch_inner<F>(
    config: AiConfig,
    items: Vec<AiReviewInputItem>,
    batch_cancel: BatchCancel,
    emit_progress: F,
) -> Result<AiBatchResult, String>
where
    F: Fn(AiProgress) + Send + Sync + 'static,
{
    validate_config(&config)?;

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
    let client = Arc::new(make_http_client(&probe_url)?);
    let sem = Arc::new(Semaphore::new(2));
    let photo_prompt = Arc::new(build_single_review_prompt(&config, false, None, false));
    let max_tags = config.tag_count.clamp(1, 15);
    let cfg_arc = Arc::new(config);
    let progress_tracker = Arc::new(MonotonicProgressTracker::new(total, emit_progress));

    let mut handles = Vec::with_capacity(total);
    for (idx, item) in capped_items.into_iter().enumerate() {
        let sem = Arc::clone(&sem);
        let cancel = batch_cancel.clone();
        let client = Arc::clone(&client);
        let cfg_arc = Arc::clone(&cfg_arc);
        let photo_prompt = Arc::clone(&photo_prompt);
        let progress_tracker = Arc::clone(&progress_tracker);

        handles.push(tokio::spawn(async move {
            let permit = tokio::select! {
                biased;
                _ = cancel.cancelled() => return (idx, None),
                p = sem.acquire_owned() => match p {
                    Ok(permit) => permit,
                    Err(_) => return (idx, None),
                }
            };
            let _permit = permit;
            if cancel.is_cancelled() {
                return (idx, None);
            }

            let maybe_result = if item.media_type == "video" {
                review_single_video_item(&client, &cfg_arc, &item, &cancel).await
            } else {
                let jpg_opt = item.jpg_path.clone();
                let raw_opt = item.raw_path.clone();
                let max_dim = cfg_arc.max_image_dim;
                let b64_res = match spawn_blocking(move || {
                    prepare_ai_jpeg_base64(jpg_opt.as_deref(), raw_opt.as_deref(), max_dim)
                })
                .await
                {
                    Ok(r) => r,
                    Err(e) => Err(format!("图像预处理异常: {}", e)),
                };

                if cancel.is_cancelled() {
                    None
                } else {
                    match b64_res {
                        Ok(b64) => {
                            let b64_imgs = [b64];
                            let net_res = tokio::select! {
                                biased;
                                _ = cancel.cancelled() => None,
                                r = send_vision_request(&client, &cfg_arc, &photo_prompt, &b64_imgs, true) => Some(r),
                            };
                            match net_res {
                                Some(Ok(raw_text)) => {
                                    Some(parse_ai_text_to_result(&item.id, &raw_text, max_tags))
                                }
                                Some(Err(e)) => Some(ai_error_result(item.id, e)),
                                None => None,
                            }
                        }
                        Err(e) => Some(ai_error_result(item.id, e)),
                    }
                }
            };

            if maybe_result.is_some() {
                progress_tracker.record_completion(&item.base_name);
            }
            (idx, maybe_result)
        }));
    }

    let mut ordered: Vec<Option<AiReviewItemResult>> = vec![None; total];
    let mut cancelled = false;
    for handle in handles {
        match handle.await {
            Ok((idx, Some(res))) => {
                if idx < ordered.len() {
                    ordered[idx] = Some(res);
                }
            }
            Ok((_, None)) => {
                cancelled = true;
            }
            Err(_) => {
                cancelled = true;
            }
        }
    }

    let results: Vec<AiReviewItemResult> = ordered.into_iter().flatten().collect();
    let succeeded = results.iter().filter(|r| r.error.is_none()).count();
    let failed = results.len() - succeeded;
    Ok(AiBatchResult {
        results,
        // A late cancel may arrive after all workers produced valid suggestions.
        cancelled: cancelled || batch_cancel.is_cancelled(),
        succeeded,
        failed,
    })
}

#[tauri::command]
pub async fn ai_review_batch(
    app: AppHandle,
    config: AiConfig,
    items: Vec<AiReviewInputItem>,
) -> Result<AiBatchResult, String> {
    let (batch_cancel, _cancel_guard) = register_batch_cancel();
    run_ai_review_batch_inner(config, items, batch_cancel, move |progress| {
        let _ = app.emit("ai-review-progress", progress);
    })
    .await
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
    let (cancel, _cancel_guard) = register_batch_cancel();

    let candidates: Vec<AiReviewInputItem> = items.into_iter().take(6).collect();
    let mut b64_list = Vec::with_capacity(candidates.len());
    let mut manifest = Vec::with_capacity(candidates.len());

    for (idx, it) in candidates.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err("已取消连拍优选".to_string());
        }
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
    let raw_text = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err("已取消连拍优选".to_string()),
        r = send_vision_request(&client, &config, &prompt, &b64_list, true) => r?,
    };
    let val = extract_json_value(&raw_text)?;

    if let Some(err_val) = val.get("error").filter(|e| !e.is_null()) {
        return Err(format!("连拍优选模型返回错误: {}", err_val));
    }
    let best_id_raw = val
        .get("best_id")
        .and_then(|s| s.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "连拍优选返回缺少有效的 best_id".to_string())?;
    if !candidates.iter().any(|c| c.id == best_id_raw) {
        return Err(format!(
            "连拍优选返回了不在候选列表中的 best_id: {}",
            best_id_raw
        ));
    }
    let best_id = best_id_raw.to_string();

    let reason = match val.get("reason") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(_) => return Err("连拍优选返回 reason 不是字符串".to_string()),
    };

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
        let res = parse_single_review_json("item_1", &v, 5).unwrap();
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
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:generateContent"
        );
        assert!(!url_gem.contains("key="));
        assert!(!url_gem.contains("AIza-test"));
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
            parse_single_review_json("mock_1", &val, 5)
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
        let parsed = parse_single_review_json("vid_1", &val, 7).unwrap();
        assert_eq!(parsed.tags.len(), 7);
        assert_eq!(parsed.tags[0], "人像");
        assert_eq!(parsed.tags.iter().filter(|t| *t == "人像").count(), 1);
    }

    #[test]
    fn test_gemini_native_resumable_upload_and_media_resolution_mock() {
        const PAYLOAD_LEN: usize = 11 * 1024 * 1024 + 357;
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
                let req_body = if req_head.starts_with("POST /upload_session/1") {
                    assert_eq!(content_len, PAYLOAD_LEN);
                    assert_eq!(raw_req.len() - hend, PAYLOAD_LEN);
                    assert!(raw_req[hend..].iter().all(|byte| *byte == 0xa5));
                    "complete binary payload".to_owned()
                } else {
                    String::from_utf8_lossy(&raw_req[hend..]).to_string()
                };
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
            let video = video_ai::GeminiPreparedVideo::mock_proxy(&vec![0xa5; PAYLOAD_LEN]);
            assert!(!video.fits_inline());
            let (name, uri) = upload_gemini_file(&client, &cfg, video, "clip.mp4", None).await?;
            let parts = vec![
                json!({ "text": "review video" }),
                json!({ "file_data": { "mime_type": "video/mp4", "file_uri": uri } }),
            ];
            let raw = send_gemini_parts(&client, &cfg, parts, true, Some(gemini_media_resolution(&cfg))).await?;
            delete_gemini_file(&client, &cfg, &name).await;
            extract_json_value(&raw)
        }).unwrap();

        let parsed = parse_single_review_json("v1", &result, 5).unwrap();
        assert_eq!(parsed.rating, 5);
        assert_eq!(parsed.tags, vec!["海边日落", "逆光"]);

        let reqs = handle.join().unwrap();
        assert_eq!(reqs.len(), 4);
        assert!(reqs[0].0.starts_with("POST /upload/v1beta/files"));
        assert!(!reqs[0].0.contains("AIzaMockKey"));
        assert!(reqs[1].0.starts_with("POST /upload_session/1"));
        assert_eq!(reqs[1].1, "complete binary payload");
        assert!(reqs[2].1.contains("MEDIA_RESOLUTION_LOW"));
        assert!(reqs[3].0.starts_with("DELETE /v1beta/files/mock123"));
    }

    #[test]
    fn test_gemini_key_header_redaction_thinking_parts_and_remote_cleanup() {
        // 1. RS-MEDIA-15: skip thought:true parts, scan past invalid earlier {...}, surface finishReason
        let gem_think = json!({
            "candidates": [{
                "content": {
                    "parts": [
                        { "thought": true, "text": "Let me analyze {not: valid json} first." },
                        { "text": "Notes {ignored}: {\"rating\": 4, \"recommended_status\": \"keep\", \"issues\": [], \"tags\": [\"人像\"], \"summary\": \"合焦清晰\"}" }
                    ]
                }
            }]
        });
        let extracted = extract_text_from_response("gemini", &gem_think).unwrap();
        assert!(!extracted.contains("Let me analyze"));
        let val = extract_json_value(&extracted).unwrap();
        assert_eq!(val["rating"], 4);

        let gem_blocked = json!({
            "promptFeedback": { "blockReason": "SAFETY" },
            "candidates": [{ "finishReason": "SAFETY", "content": { "parts": [] } }]
        });
        let err_blk = extract_text_from_response("gemini", &gem_blocked).unwrap_err();
        assert!(err_blk.contains("SAFETY"));

        // 2. RS-MEDIA-2 & RS-MEDIA-5: Gemini sends x-goog-api-key header, scrubs key from HTTP error bodies
        //    and network errors, and deletes remote file when poll hits state=FAILED or 404.
        let secret = "AIzaSuperSecretUnitKey999";
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv_secret = secret.to_string();
        let handle = std::thread::spawn(move || {
            let mut seen_headers = Vec::new();
            let mut seen_reqs = Vec::new();
            for _ in 0..4 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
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
                let hend = header_end.unwrap_or(raw_req.len());
                let head = String::from_utf8_lossy(&raw_req[..hend]).to_string();
                let first_line = head.lines().next().unwrap_or("").to_string();
                seen_headers.push(head);
                seen_reqs.push(first_line.clone());

                let resp = if first_line.starts_with("POST /v1beta/models/") {
                    let body = format!("upstream leaked key {}", srv_secret);
                    format!(
                        "HTTP/1.1 403 Forbidden\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                } else if first_line.starts_with("POST /upload/v1beta/files") {
                    let up_url = format!("http://{}/upload_sess/fail", addr);
                    format!(
                        "HTTP/1.1 200 OK\r\nx-goog-upload-url: {}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}",
                        up_url
                    )
                } else if first_line.starts_with("POST /upload_sess/fail") {
                    let body = json!({
                        "file": {
                            "name": "files/to_delete_99",
                            "uri": "https://generativelanguage.googleapis.com/v1beta/files/to_delete_99",
                            "state": "FAILED"
                        }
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
            (seen_reqs, seen_headers)
        });

        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let cfg = AiConfig {
            enabled: true,
            protocol: "gemini".into(),
            base_url: format!("http://{}", addr),
            api_key: secret.into(),
            model: "gemini-2.5-flash".into(),
            ..Default::default()
        };

        let http_err = rt.block_on(async {
            let client = make_http_client(&cfg.base_url).unwrap();
            let err1 = send_vision_request(&client, &cfg, "ping", &[], false).await.unwrap_err();
            assert!(!err1.contains(secret), "API key leaked in error: {}", err1);
            assert!(err1.contains("[REDACTED]"));

            let up_err = upload_gemini_file(&client, &cfg, video_ai::GeminiPreparedVideo::mock_proxy(b"VIDEO"), "v.mp4", None)
                .await
                .unwrap_err();
            assert!(up_err.contains("FAILED"));
            err1
        });
        assert!(http_err.contains("403"));

        let (reqs, headers) = handle.join().unwrap();
        assert!(headers[0].to_ascii_lowercase().contains(&format!("x-goog-api-key: {}", secret.to_ascii_lowercase())));
        assert!(!reqs[0].contains(secret));
        assert!(reqs.iter().any(|r| r.starts_with("DELETE /v1beta/files/to_delete_99")));

        // 3. RS-MEDIA-2 (reqwest::Error::without_url) & RS-MEDIA-6 (BatchCancel aborts stalled HTTP cleanly)
        let stall_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stall_addr = stall_listener.local_addr().unwrap();
        let (tx_accepted, rx_accepted) = std::sync::mpsc::channel();
        let stall_handle = std::thread::spawn(move || {
            if let Ok((_stream, _)) = stall_listener.accept() {
                let _ = tx_accepted.send(());
                std::thread::sleep(Duration::from_secs(3));
            }
        });
        let cancel = BatchCancel::new();
        let cancel_clone = cancel.clone();
        let stall_cfg = AiConfig {
            enabled: true,
            protocol: "gemini".into(),
            base_url: format!("http://{}", stall_addr),
            api_key: secret.into(),
            model: "gemini-2.5-flash".into(),
            ..Default::default()
        };
        let started = Instant::now();
        rt.block_on(async {
            let client = make_http_client(&stall_cfg.base_url).unwrap();
            let cancel_task = tokio::spawn(async move {
                let _ = rx_accepted.recv_timeout(Duration::from_secs(2));
                cancel_clone.cancel();
            });
            let aborted = tokio::select! {
                biased;
                _ = cancel.cancelled() => true,
                _ = send_vision_request(&client, &stall_cfg, "ping", &[], false) => false,
            };
            let _ = cancel_task.await;
            assert!(aborted);
        });
        assert!(started.elapsed() < Duration::from_secs(2));
        let _ = stall_handle.join();
    }

    #[test]
    fn test_ai_review_batch_emits_monotonic_completion_progress_and_respects_cancel() {
        let tmp_dir = std::env::temp_dir().join(format!("image_select_ai_progress_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();

        let make_item = |idx: usize| -> AiReviewInputItem {
            let p = tmp_dir.join(format!("img_{}.jpg", idx));
            image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(32, 32, image::Rgb([100, 120, 140])))
                .save(&p)
                .unwrap();
            AiReviewInputItem {
                id: format!("id_{}", idx),
                base_name: format!("img_{}.jpg", idx),
                media_type: "image".into(),
                jpg_path: Some(p.to_string_lossy().into()),
                raw_path: None,
                video_path: None,
                sharpness_score: None,
            }
        };
        let items = vec![make_item(0), make_item(1), make_item(2)];

        fn read_http_req(stream: &mut std::net::TcpStream) {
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
        }

        // 1. Out-of-order item completion still emits strictly monotonic 1, 2, 3 (and 0 before first response)
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let events: Arc<Mutex<Vec<AiProgress>>> = Arc::new(Mutex::new(Vec::new()));
        let events_srv = Arc::clone(&events);
        let first_accept_events = Arc::new(Mutex::new(None::<usize>));
        let first_accept_srv = Arc::clone(&first_accept_events);

        let srv_handle = std::thread::spawn(move || {
            let mut conns = Vec::new();
            for conn_idx in 0..4 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                if conn_idx == 0 {
                    let count_before_resp = events_srv.lock().unwrap().len();
                    *first_accept_srv.lock().unwrap() = Some(count_before_resp);
                }
                conns.push(std::thread::spawn(move || {
                    read_http_req(&mut stream);
                    if conn_idx == 0 {
                        std::thread::sleep(Duration::from_millis(120));
                    }
                    let payload = json!({
                        "choices": [{
                            "message": {
                                "content": "{\"rating\":4,\"recommended_status\":\"keep\",\"issues\":[],\"tags\":[\"人像\",\"清晰\"],\"summary\":\"画质稳定\"}"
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
                }));
            }
            for h in conns {
                let _ = h.join();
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
            api_key: String::new(),
            model: "mock-vl".into(),
            ..Default::default()
        };

        let events_emit = Arc::clone(&events);
        let res = rt
            .block_on(run_ai_review_batch_inner(
                cfg.clone(),
                items.clone(),
                BatchCancel::new(),
                move |p| {
                    events_emit.lock().unwrap().push(p);
                },
            ))
            .unwrap();
        // Cancel after the last response but before the worker is joined. All
        // suggestions exist, yet the front end must not automatically apply them.
        let late = BatchCancel::new();
        let signal = late.clone();
        let late_result = rt.block_on(run_ai_review_batch_inner(
            cfg.clone(), vec![items[0].clone()], late,
            move |progress| {
                assert_eq!(progress.current, progress.total);
                signal.cancel();
            },
        )).unwrap();
        assert_eq!(late_result.succeeded, 1);
        assert!(late_result.cancelled);
        let _ = srv_handle.join();

        assert!(!res.cancelled);
        assert_eq!(res.results.len(), 3);
        assert_eq!(res.succeeded, 3);
        assert_eq!(first_accept_events.lock().unwrap().unwrap(), 0);
        let recorded = events.lock().unwrap().clone();
        assert_eq!(
            recorded.iter().map(|p| (p.current, p.total)).collect::<Vec<_>>(),
            vec![(1, 3), (2, 3), (3, 3)]
        );

        // 2. Cancellation mid-batch does not advance progress to total/total prematurely
        let listener2 = TcpListener::bind("127.0.0.1:0").unwrap();
        listener2.set_nonblocking(true).unwrap();
        let addr2 = listener2.local_addr().unwrap();
        let events2: Arc<Mutex<Vec<AiProgress>>> = Arc::new(Mutex::new(Vec::new()));
        let events2_srv = Arc::clone(&events2);
        let cancel2 = BatchCancel::new();
        let cancel2_srv = cancel2.clone();
        let stop2 = Arc::new(AtomicBool::new(false));
        let stop2_srv = Arc::clone(&stop2);

        let srv2 = std::thread::spawn(move || {
            let mut conns = Vec::new();
            let mut conn_idx = 0usize;
            while !stop2_srv.load(Ordering::SeqCst) {
                match listener2.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let cur_idx = conn_idx;
                        conn_idx += 1;
                        let ev_ref = Arc::clone(&events2_srv);
                        let c_ref = cancel2_srv.clone();
                        let st_ref = Arc::clone(&stop2_srv);
                        conns.push(std::thread::spawn(move || {
                            read_http_req(&mut stream);
                            if cur_idx == 0 {
                                let payload = json!({
                                    "choices": [{
                                        "message": {
                                            "content": "{\"rating\":5,\"recommended_status\":\"keep\",\"issues\":[],\"tags\":[\"风景\"],\"summary\":\"清晰\"}"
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
                            } else {
                                let waited = Instant::now();
                                while ev_ref.lock().unwrap().is_empty() && waited.elapsed() < Duration::from_secs(2) {
                                    std::thread::sleep(Duration::from_millis(5));
                                }
                                c_ref.cancel();
                                while !st_ref.load(Ordering::SeqCst) && waited.elapsed() < Duration::from_secs(2) {
                                    std::thread::sleep(Duration::from_millis(10));
                                }
                            }
                        }));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
            for h in conns {
                let _ = h.join();
            }
        });

        let mut cfg2 = cfg;
        cfg2.base_url = format!("http://{}/v1", addr2);
        let events2_emit = Arc::clone(&events2);
        let res2 = rt
            .block_on(run_ai_review_batch_inner(
                cfg2,
                items,
                cancel2,
                move |p| {
                    events2_emit.lock().unwrap().push(p);
                },
            ))
            .unwrap();
        stop2.store(true, Ordering::SeqCst);
        let _ = srv2.join();

        assert!(res2.cancelled);
        assert_eq!(res2.results.len(), 1);
        let recorded2 = events2.lock().unwrap().clone();
        assert_eq!(
            recorded2.iter().map(|p| (p.current, p.total)).collect::<Vec<_>>(),
            vec![(1, 3)]
        );

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn b11_invalid_review_json_and_unknown_burst_best_id_rejected() {
        for raw in [
            "{}",
            r#"{"error":"rate limit"}"#,
            r#"{"rating":"5","recommended_status":"keep"}"#,
            r#"{"rating":0,"recommended_status":"keep"}"#,
            r#"{"rating":6,"recommended_status":"keep"}"#,
            r#"{"rating":4.5,"recommended_status":"keep"}"#,
            r#"{"rating":4,"recommended_status":"unknown"}"#,
            r#"{"rating":4}"#,
            r#"{"recommended_status":"keep"}"#,
            r#"{"rating":4,"recommended_status":"keep","summary":123}"#,
        ] {
            let parsed = parse_ai_text_to_result("p1", raw, 5);
            assert!(parsed.error.is_some(), "expected error for {raw}, got {parsed:?}");
            assert_eq!(parsed.rating, 0, "must not fabricate rating for {raw}");
        }

        // Valid fenced reply without summary must succeed with empty summary (no fabricated praise).
        let ok_res = parse_ai_text_to_result(
            "p2",
            "```json\n{\"rating\":4,\"recommended_status\":\"keep\"}\n```",
            5,
        );
        assert!(ok_res.error.is_none());
        assert_eq!(ok_res.rating, 4);
        assert_eq!(ok_res.recommended_status, "keep");
        assert_eq!(ok_res.summary, "");

        // Mock burst server returning unknown best_id must error instead of picking candidates[0].
        let dir = std::env::temp_dir().join(format!("image_select_ai_b11_burst_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let p1 = dir.join("1.jpg");
        let p2 = dir.join("2.jpg");
        let img = image::RgbImage::from_pixel(32, 32, image::Rgb([100, 100, 100]));
        img.save(&p1).unwrap();
        img.save(&p2).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut req = Vec::new();
                let mut buf = [0u8; 4096];
                while let Ok(n) = std::io::Read::read(&mut s, &mut buf) {
                    if n == 0 {
                        break;
                    }
                    req.extend_from_slice(&buf[..n]);
                    if let Some(pos) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                        let hdr = String::from_utf8_lossy(&req[..pos]);
                        let cl = hdr
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok()).flatten()
                            })
                            .unwrap_or(0);
                        if req.len() >= pos + 4 + cl {
                            break;
                        }
                    }
                }
                let body = json!({
                    "choices": [{
                        "message": { "content": "{\"best_id\":\"ghost_id\",\"reason\":\"wrong\"}" }
                    }]
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(), body
                );
                let _ = s.write_all(resp.as_bytes());
                let _ = s.flush();
            }
        });

        let cfg = AiConfig {
            protocol: "openai_compat".into(),
            base_url: format!("http://127.0.0.1:{}", addr.port()),
            api_key: "sk-mock".into(),
            model: "mock-vlm".into(),
            max_image_dim: 256,
            ..Default::default()
        };
        let items = vec![
            AiReviewInputItem {
                id: "b1".into(), base_name: "1.jpg".into(), media_type: "image".into(),
                jpg_path: Some(p1.to_string_lossy().into()), raw_path: None, video_path: None, sharpness_score: None,
            },
            AiReviewInputItem {
                id: "b2".into(), base_name: "2.jpg".into(), media_type: "image".into(),
                jpg_path: Some(p2.to_string_lossy().into()), raw_path: None, video_path: None, sharpness_score: None,
            },
        ];
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let err = rt.block_on(ai_pick_best_in_burst(cfg, items)).unwrap_err();
        let _ = srv.join();
        assert!(err.contains("best_id"), "unexpected error: {err}");
        let _ = fs::remove_dir_all(&dir);
    }
}
