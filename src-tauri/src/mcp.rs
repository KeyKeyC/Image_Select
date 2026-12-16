use crate::{
    analyze_sharpness_batch_sync, extract_kept_files_sync, get_media_details_sync,
    save_item_changes_sync, scan_folders_sync, ExtractItem, MediaItem, ScopedItemChange,
    SharpnessTarget, IMAGE_EXTS, RAW_EXTS, VIDEO_EXTS,
};
use crate::{ai, db, library, video_ai};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{hash_map::RandomState, HashMap};
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader as TokioBufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

const BRIDGE_FILENAME: &str = "mcp_bridge.json";
const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BridgeInfo {
    port: u16,
    token: String,
    pid: u32,
}

pub struct BridgeState {
    pub token: String,
    pub port: Mutex<u16>,
    pending: Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>,
    seq: AtomicU64,
}

impl BridgeState {
    pub fn new(token: String) -> Self {
        Self {
            token,
            port: Mutex::new(0),
            pending: Mutex::new(HashMap::new()),
            seq: AtomicU64::new(1),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct UiCommandEvent {
    request_id: String,
    action: String,
    args: Value,
}

#[tauri::command]
pub fn mcp_bridge_reply(
    state: tauri::State<'_, Arc<BridgeState>>,
    request_id: String,
    ok: bool,
    payload: Value,
) {
    if let Ok(mut map) = state.pending.lock() {
        if let Some(tx) = map.remove(&request_id) {
            let res = if ok {
                Ok(payload)
            } else {
                let err_msg = payload
                    .as_str()
                    .map(|s| s.to_string())
                    .or_else(|| payload.get("error").and_then(|v| v.as_str()).map(|s| s.to_string()))
                    .unwrap_or_else(|| payload.to_string());
                Err(err_msg)
            };
            let _ = tx.send(res);
        }
    }
}

fn generate_bridge_token() -> String {
    let mut s1 = RandomState::new().build_hasher();
    s1.write_u32(std::process::id());
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    s1.write_u128(nanos);
    let h1 = s1.finish();

    let mut s2 = RandomState::new().build_hasher();
    s2.write_u64(h1 ^ 0x9e37_79b9_7f4a_7c15);
    let h2 = s2.finish();
    format!("{:016x}{:016x}", h1, h2)
}

fn bridge_info_path() -> Result<PathBuf, String> {
    Ok(library::app_data_dir_fallback()?.join(BRIDGE_FILENAME))
}

pub fn cleanup_bridge_file(expected_port: Option<u16>) {
    let Ok(path) = bridge_info_path() else {
        return;
    };
    if let Some(port) = expected_port {
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(info) = serde_json::from_str::<BridgeInfo>(&raw) {
                if info.port != port && info.pid != std::process::id() {
                    return;
                }
            }
        }
    }
    let _ = fs::remove_file(path);
}

/// Start the loopback-only HTTP UI control bridge inside the Tauri desktop app.
pub fn start_ui_bridge(app: AppHandle, state: Arc<BridgeState>) {
    tauri::async_runtime::spawn(async move {
        let Ok(listener) = TcpListener::bind("127.0.0.1:0").await else {
            return;
        };
        let Ok(addr) = listener.local_addr() else {
            return;
        };
        let port = addr.port();
        if let Ok(mut p) = state.port.lock() {
            *p = port;
        }
        if let Ok(path) = bridge_info_path() {
            let info = BridgeInfo {
                port,
                token: state.token.clone(),
                pid: std::process::id(),
            };
            if let Ok(json_str) = serde_json::to_string_pretty(&info) {
                let _ = fs::write(&path, json_str);
            }
        }

        loop {
            let Ok((stream, _peer)) = listener.accept().await else {
                break;
            };
            let app_clone = app.clone();
            let state_clone = Arc::clone(&state);
            tauri::async_runtime::spawn(async move {
                let _ = handle_bridge_http(stream, app_clone, state_clone).await;
            });
        }
    });
}

async fn read_http_request(stream: &mut TcpStream) -> Result<(String, String, HashMap<String, String>, Vec<u8>), String> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let header_end;

    loop {
        let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("EOF before HTTP headers".to_string());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if buf.len() > 64 * 1024 {
            return Err("HTTP headers too large".to_string());
        }
    }

    let head_str = String::from_utf8_lossy(&buf[..header_end - 4]);
    let mut lines = head_str.lines();
    let req_line = lines.next().unwrap_or_default();
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_ascii_uppercase();
    let target = parts.next().unwrap_or("").to_string();

    let mut headers = HashMap::new();
    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                content_len = val.parse().unwrap_or(0);
            }
            headers.insert(key, val);
        }
    }

    if content_len > 8 * 1024 * 1024 {
        return Err("Request body too large".to_string());
    }

    while buf.len() < header_end + content_len {
        let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = buf[header_end..(header_end + content_len).min(buf.len())].to_vec();
    Ok((method, target, headers, body))
}

async fn write_http_json(stream: &mut TcpStream, status: &str, body: &Value) {
    let payload = body.to_string();
    let resp = format!(
        "HTTP/1.1 {}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        status,
        payload.len(),
        payload
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.flush().await;
}

async fn handle_bridge_http(
    mut stream: TcpStream,
    app: AppHandle,
    state: Arc<BridgeState>,
) -> Result<(), String> {
    let (method, target, headers, body) = read_http_request(&mut stream).await?;
    let expected_auth = format!("Bearer {}", state.token);
    if headers.get("authorization").map(|s| s.as_str()) != Some(expected_auth.as_str()) {
        write_http_json(
            &mut stream,
            "401 Unauthorized",
            &json!({ "ok": false, "error": "Invalid or missing bridge token" }),
        )
        .await;
        return Ok(());
    }

    if method == "GET" && target == "/bridge/health" {
        write_http_json(
            &mut stream,
            "200 OK",
            &json!({ "ok": true, "pid": std::process::id() }),
        )
        .await;
        return Ok(());
    }

    if method == "POST" && target == "/bridge/command" {
        let parsed: Value = match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(e) => {
                write_http_json(
                    &mut stream,
                    "400 Bad Request",
                    &json!({ "ok": false, "error": format!("Invalid JSON: {}", e) }),
                )
                .await;
                return Ok(());
            }
        };
        let action = parsed
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let args = parsed.get("args").cloned().unwrap_or(Value::Null);
        if action.is_empty() {
            write_http_json(
                &mut stream,
                "400 Bad Request",
                &json!({ "ok": false, "error": "Missing action field" }),
            )
            .await;
            return Ok(());
        }

        let seq = state.seq.fetch_add(1, Ordering::Relaxed);
        let req_id = format!("mcp_ui_{}", seq);
        let (tx, rx) = oneshot::channel();
        if let Ok(mut map) = state.pending.lock() {
            map.insert(req_id.clone(), tx);
        }

        let emit_res = app.emit(
            "mcp-ui-command",
            UiCommandEvent {
                request_id: req_id.clone(),
                action,
                args,
            },
        );
        if let Err(e) = emit_res {
            if let Ok(mut map) = state.pending.lock() {
                map.remove(&req_id);
            }
            write_http_json(
                &mut stream,
                "500 Internal Server Error",
                &json!({ "ok": false, "error": format!("Emit failed: {}", e) }),
            )
            .await;
            return Ok(());
        }

        match tokio::time::timeout(Duration::from_secs(15), rx).await {
            Ok(Ok(Ok(payload))) => {
                write_http_json(
                    &mut stream,
                    "200 OK",
                    &json!({ "ok": true, "payload": payload }),
                )
                .await;
            }
            Ok(Ok(Err(err_msg))) => {
                write_http_json(
                    &mut stream,
                    "200 OK",
                    &json!({ "ok": false, "error": err_msg }),
                )
                .await;
            }
            _ => {
                if let Ok(mut map) = state.pending.lock() {
                    map.remove(&req_id);
                }
                write_http_json(
                    &mut stream,
                    "504 Gateway Timeout",
                    &json!({ "ok": false, "error": "Desktop UI did not respond within 15s" }),
                )
                .await;
            }
        }
        return Ok(());
    }

    write_http_json(
        &mut stream,
        "404 Not Found",
        &json!({ "ok": false, "error": "Unknown endpoint" }),
    )
    .await;
    Ok(())
}

/// Attempt to invoke an action on a running desktop window over loopback HTTP bridge.
/// Returns `None` if no desktop bridge is active / reachable (so caller can safely run headless).
pub(crate) async fn try_call_ui_bridge(
    action: &str,
    args: Value,
) -> Option<Result<Value, String>> {
    let path = bridge_info_path().ok()?;
    let raw = fs::read_to_string(&path).ok()?;
    let info = serde_json::from_str::<BridgeInfo>(&raw).ok()?;
    if info.port == 0 || info.token.is_empty() {
        return None;
    }

    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(16))
        .connect_timeout(Duration::from_millis(800))
        .build()
        .ok()?;

    let url = format!("http://127.0.0.1:{}/bridge/command", info.port);
    let resp = match client
        .post(&url)
        .bearer_auth(&info.token)
        .json(&json!({ "action": action, "args": args }))
        .send()
        .await
    {
        Ok(r) => r,
        Err(_) => return None, // Bridge unreachable -> headless fallback
    };

    let json_val: Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => return Some(Err(format!("解析桌面控制桥响应失败: {}", e))),
    };

    if json_val.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        Some(Ok(json_val.get("payload").cloned().unwrap_or(Value::Null)))
    } else {
        let msg = json_val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("桌面 UI 执行命令失败")
            .to_string();
        Some(Err(msg))
    }
}

pub(crate) fn new_bridge_state() -> Arc<BridgeState> {
    Arc::new(BridgeState::new(generate_bridge_token()))
}

// ============================================================================
// MCP JSON-RPC 2.0 Stdio Server (Option 2: Live UI Bridge + Headless Fallback)
// ============================================================================

pub fn run_mcp_stdio() {
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Failed to initialize MCP runtime: {}", e);
            std::process::exit(1);
        }
    };

    rt.block_on(async {
        let stdin = tokio::io::stdin();
        let mut reader = TokioBufReader::new(stdin);
        let stdout = std::io::stdout();
        let mut line = String::new();

        loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) => break,
                Ok(_) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    // Support optional Content-Length header framing too if a client sends LSP-style framing
                    let payload_str = if trimmed.to_ascii_lowercase().starts_with("content-length:") {
                        let len: usize = trimmed
                            .split_once(':')
                            .and_then(|(_, v)| v.trim().parse().ok())
                            .unwrap_or(0);
                        // Consume blank header lines until empty line
                        let mut hdr_line = String::new();
                        while reader.read_line(&mut hdr_line).await.unwrap_or(0) > 0 {
                            if hdr_line.trim().is_empty() {
                                break;
                            }
                            hdr_line.clear();
                        }
                        if len == 0 {
                            continue;
                        }
                        let mut buf = vec![0u8; len];
                        if reader.read_exact(&mut buf).await.is_err() {
                            break;
                        }
                        String::from_utf8_lossy(&buf).into_owned()
                    } else {
                        trimmed.to_string()
                    };

                    if let Some(resp) = handle_jsonrpc_line(&payload_str).await {
                        let mut out = stdout.lock();
                        if serde_json::to_writer(&mut out, &resp).is_ok() {
                            let _ = out.write_all(b"\n");
                            let _ = out.flush();
                        }
                    }
                }
                Err(_) => break,
            }
        }
    });
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "get_app_state",
            "description": "Check whether the Image Select desktop window is live and inspect its active folders/project, view_mode (grid/single/compare), active item, selected items, active filters, and recent history/projects.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "list_library",
            "description": "List saved multi-folder Projects, recent History folders with cull counts, and non-secret AI readiness metadata.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "open_folder",
            "description": "Open a local folder in the live desktop window (if open) OR scan it headlessly when GUI is closed.",
            "inputSchema": {
                "type": "object",
                "required": ["dir_path"],
                "properties": {
                    "dir_path": { "type": "string", "description": "Absolute path to media directory" },
                    "recursive": { "type": "boolean", "default": false },
                    "focus_file": { "type": "string", "description": "Optional media file path to select immediately" }
                }
            }
        },
        {
            "name": "open_project",
            "description": "Open a saved multi-folder project by project_id or name in the live window (or resolve & scan headlessly if closed).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_id": { "type": "string" },
                    "name": { "type": "string" },
                    "recursive": { "type": "boolean", "default": false }
                }
            }
        },
        {
            "name": "scan_media",
            "description": "List media items (paired JPG+RAW and videos) in a directory or active workspace with optional filters and pagination.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "dir_path": { "type": "string", "description": "Directory path (defaults to active GUI folder if open)" },
                    "recursive": { "type": "boolean", "default": false },
                    "status": { "type": "string", "enum": ["all", "pending", "keep", "reject"] },
                    "media_type": { "type": "string", "enum": ["all", "image", "video"] },
                    "tag": { "type": "string" },
                    "offset": { "type": "integer", "default": 0 },
                    "limit": { "type": "integer", "default": 60 }
                }
            }
        },
        {
            "name": "search_media",
            "description": "Full-text SQLite FTS5 search over filenames, tags, and descriptions; can also apply the query live in the desktop UI.",
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string" },
                    "dir_path": { "type": "string", "description": "Optional directory path; defaults to active GUI folders" },
                    "recursive": { "type": "boolean", "default": false },
                    "apply_to_ui": { "type": "boolean", "default": false }
                }
            }
        },
        {
            "name": "set_ui_view",
            "description": "Control the live Image Select desktop window: switch view_mode (grid/single/compare), focus an active_id, update multi-selection selected_ids, apply sidebar filters, or toggle focus/exposure overlays.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "view_mode": { "type": "string", "enum": ["grid", "single", "compare"] },
                    "active_id": { "type": "string" },
                    "selected_ids": { "type": "array", "items": { "type": "string" } },
                    "status_filter": { "type": "string", "enum": ["all", "pending", "keep", "reject"] },
                    "type_filter": { "type": "string", "enum": ["all", "image", "video"] },
                    "tag_filter": { "type": ["string", "null"] },
                    "search_query": { "type": "string" },
                    "focus_assist": { "type": "boolean" },
                    "exposure_clipping": { "type": "boolean" }
                }
            }
        },
        {
            "name": "get_media_details",
            "description": "Read detailed EXIF (camera, lens, focal length, aperture, shutter, ISO, dimensions), RGB histogram stats, AF boxes, and video duration/resolution.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "jpg_path": { "type": "string" },
                    "raw_path": { "type": "string" },
                    "video_path": { "type": "string" },
                    "dir_path": { "type": "string", "description": "Optional directory + id lookup instead of explicit file paths" },
                    "id": { "type": "string" }
                }
            }
        },
        {
            "name": "get_media_preview",
            "description": "Return downscaled JPEG preview image(s) directly as MCP image content blocks so a vision-capable agent can visually inspect photos or video keyframes without external API keys.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Direct file path to JPG/RAW/Video" },
                    "dir_path": { "type": "string", "description": "Optional directory + item id lookup" },
                    "id": { "type": "string" },
                    "media_type": { "type": "string", "enum": ["auto", "image", "video"], "default": "auto" },
                    "max_dim": { "type": "integer", "default": 768 },
                    "frame_count": { "type": "integer", "default": 4, "description": "Number of evenly spaced keyframes (2-8) for videos" }
                }
            }
        },
        {
            "name": "analyze_sharpness",
            "description": "Compute local gradient micro-contrast sharpness scores and AF focus hotspots for candidate photos (sorted sharpest first).",
            "inputSchema": {
                "type": "object",
                "required": ["items"],
                "properties": {
                    "items": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["id"],
                            "properties": {
                                "id": { "type": "string" },
                                "jpg_path": { "type": "string" },
                                "raw_path": { "type": "string" }
                            }
                        }
                    }
                }
            }
        },
        {
            "name": "update_media_cull",
            "description": "Update cull status (keep/reject/pending), rating (0-5), color_label, tags (replace or add_tags/remove_tags), and description for one or more media items. Routes through live desktop Undo stack when GUI is open, or writes directly to SQLite & XMP headlessly.",
            "inputSchema": {
                "type": "object",
                "required": ["updates"],
                "properties": {
                    "dir_path": { "type": "string", "description": "Directory path (required in headless mode if not open in GUI)" },
                    "recursive": { "type": "boolean", "default": false },
                    "sync_xmp": { "type": "boolean", "default": true },
                    "updates": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["id"],
                            "properties": {
                                "id": { "type": "string" },
                                "status": { "type": "string", "enum": ["pending", "keep", "reject"] },
                                "rating": { "type": "integer", "minimum": 0, "maximum": 5 },
                                "color_label": { "type": "string", "enum": ["", "red", "yellow", "green", "blue", "purple"] },
                                "tags": { "type": "array", "items": { "type": "string" } },
                                "add_tags": { "type": "array", "items": { "type": "string" } },
                                "remove_tags": { "type": "array", "items": { "type": "string" } },
                                "description": { "type": "string" }
                            }
                        }
                    }
                }
            }
        },
        {
            "name": "import_tag_scope",
            "description": "Parse a local Word (.docx), .txt, .md, or .csv tag vocabulary/guideline document into clean text.",
            "inputSchema": {
                "type": "object",
                "required": ["path"],
                "properties": {
                    "path": { "type": "string" }
                }
            }
        },
        {
            "name": "extract_kept_files",
            "description": "Copy or move kept (or explicit item_ids) paired JPG+RAW/Video+XMP assets into target_dir. Supports dry_run=true to preview counts safely first.",
            "inputSchema": {
                "type": "object",
                "required": ["target_dir"],
                "properties": {
                    "dir_path": { "type": "string", "description": "Source directory (defaults to open GUI directory)" },
                    "recursive": { "type": "boolean", "default": false },
                    "target_dir": { "type": "string" },
                    "item_ids": { "type": "array", "items": { "type": "string" } },
                    "mode": { "type": "string", "enum": ["copy", "move"], "default": "copy" },
                    "raw_option": { "type": "string", "enum": ["both", "jpg_only", "raw_only"], "default": "both" },
                    "folder_layout": { "type": "string", "enum": ["flat", "by_type", "by_tag", "preserve_rel"], "default": "flat" },
                    "dry_run": { "type": "boolean", "default": false }
                }
            }
        },
        {
            "name": "undo_last_ui_action",
            "description": "Trigger Undo (or Redo if direction='redo') on the running desktop window UI.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "direction": { "type": "string", "enum": ["undo", "redo"], "default": "undo" }
                }
            }
        }
    ])
}

pub(crate) async fn handle_jsonrpc_line(line: &str) -> Option<Value> {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": format!("Parse error: {}", e) }
            }));
        }
    };

    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(Value::Null);

    // JSON-RPC notifications (no id) do not receive a response
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let req_id = id.unwrap();

    match method {
        "initialize" => Some(json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "image-select",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        })),
        "ping" => Some(json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {}
        })),
        "tools/list" => Some(json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": { "tools": tool_definitions() }
        })),
        "tools/call" => {
            let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let tool_res = dispatch_tool(tool_name, args).await;
            let payload = match tool_res {
                Ok(content) => json!({ "content": content, "isError": false }),
                Err(err_msg) => json!({
                    "content": [{ "type": "text", "text": err_msg }],
                    "isError": true
                }),
            };
            Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": payload
            }))
        }
        _ => Some(json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": { "code": -32601, "message": format!("Method not found: {}", method) }
        })),
    }
}

fn text_content(val: Value) -> Vec<Value> {
    let text = match val {
        Value::String(s) => s,
        other => serde_json::to_string_pretty(&other).unwrap_or_else(|_| other.to_string()),
    };
    vec![json!({ "type": "text", "text": text })]
}

fn sanitize_library_summary(store: &library::LibraryStore) -> Value {
    json!({
        "projects": store.projects,
        "history": store.history,
        "ai_ready": !store.ai_config.model.trim().is_empty()
            && (store.ai_config.protocol == "ollama" || !store.ai_config.api_key.trim().is_empty()),
        "ai_protocol": store.ai_config.protocol,
        "ai_model": store.ai_config.model
    })
}

async fn resolve_active_dirs(explicit_dir: Option<&str>) -> Result<Vec<String>, String> {
    if let Some(d) = explicit_dir.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        return Ok(vec![d.to_string()]);
    }
    if let Some(Ok(state)) = try_call_ui_bridge("get_ui_state", json!({})).await {
        if let Some(arr) = state.get("active_paths").and_then(|v| v.as_array()) {
            let paths: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !paths.is_empty() {
                return Ok(paths);
            }
        }
    }
    Err("未指定 dir_path，且当前未检测到已打开目录的桌面窗口".to_string())
}

fn apply_tag_and_field_update(item: &mut MediaItem, upd: &Value) {
    if let Some(st) = upd.get("status").and_then(|v| v.as_str()) {
        if matches!(st, "pending" | "keep" | "reject") {
            item.status = st.to_string();
        }
    }
    if let Some(r) = upd.get("rating").and_then(|v| v.as_u64()) {
        item.rating = r.min(5) as u8;
    }
    if let Some(c) = upd.get("color_label").and_then(|v| v.as_str()) {
        item.color_label = c.trim().to_string();
    }
    if let Some(desc) = upd.get("description").and_then(|v| v.as_str()) {
        item.description = desc.to_string();
    }
    if let Some(arr) = upd.get("tags").and_then(|v| v.as_array()) {
        let mut clean = Vec::new();
        for t in arr.iter().filter_map(|x| x.as_str()) {
            let s = t.trim().trim_start_matches('#').trim();
            if !s.is_empty() && !clean.iter().any(|e| e == s) {
                clean.push(s.to_string());
            }
        }
        item.tags = clean;
    }
    if let Some(arr) = upd.get("add_tags").and_then(|v| v.as_array()) {
        for t in arr.iter().filter_map(|x| x.as_str()) {
            let s = t.trim().trim_start_matches('#').trim();
            if !s.is_empty() && !item.tags.iter().any(|e| e == s) {
                item.tags.push(s.to_string());
            }
        }
    }
    if let Some(arr) = upd.get("remove_tags").and_then(|v| v.as_array()) {
        let rem: Vec<String> = arr
            .iter()
            .filter_map(|x| x.as_str())
            .map(|s| s.trim().trim_start_matches('#').trim().to_string())
            .collect();
        item.tags.retain(|t| !rem.iter().any(|r| r == t));
    }
}

async fn dispatch_tool(name: &str, args: Value) -> Result<Vec<Value>, String> {
    match name {
        "get_app_state" => {
            let lib = tokio::task::spawn_blocking(library::load_library_standalone)
                .await
                .map_err(|e| e.to_string())??;
            let live_ui = match try_call_ui_bridge("get_ui_state", json!({})).await {
                Some(Ok(v)) => json!({ "connected": true, "state": v }),
                Some(Err(e)) => json!({ "connected": false, "bridge_error": e }),
                None => json!({ "connected": false }),
            };
            Ok(text_content(json!({
                "live_ui": live_ui,
                "library": sanitize_library_summary(&lib)
            })))
        }
        "list_library" => {
            let lib = tokio::task::spawn_blocking(library::load_library_standalone)
                .await
                .map_err(|e| e.to_string())??;
            Ok(text_content(sanitize_library_summary(&lib)))
        }
        "open_folder" => {
            let dir_path = args
                .get("dir_path")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "缺少 dir_path 参数".to_string())?;
            let recursive = args.get("recursive").and_then(|v| v.as_bool()).unwrap_or(false);
            let focus_file = args.get("focus_file").and_then(|v| v.as_str()).map(|s| s.to_string());

            if let Some(ui_res) = try_call_ui_bridge(
                "open_folder",
                json!({ "dir_path": dir_path, "recursive": recursive, "focus_file": focus_file }),
            )
            .await
            {
                let payload = ui_res?;
                return Ok(text_content(json!({ "mode": "live_ui", "result": payload })));
            }

            let items = tokio::task::spawn_blocking(move || scan_folders_sync(&[dir_path], recursive))
                .await
                .map_err(|e| e.to_string())??;
            let kept = items.iter().filter(|i| i.status == "keep").count();
            let rejected = items.iter().filter(|i| i.status == "reject").count();
            let pending = items.len().saturating_sub(kept + rejected);
            Ok(text_content(json!({
                "mode": "headless",
                "total": items.len(),
                "kept": kept,
                "rejected": rejected,
                "pending": pending,
                "preview_items": items.into_iter().take(40).collect::<Vec<_>>()
            })))
        }
        "open_project" => {
            let project_id = args.get("project_id").and_then(|v| v.as_str()).map(|s| s.trim().to_string());
            let name_arg = args.get("name").and_then(|v| v.as_str()).map(|s| s.trim().to_string());
            let recursive = args.get("recursive").and_then(|v| v.as_bool()).unwrap_or(false);

            let lib = tokio::task::spawn_blocking(library::load_library_standalone)
                .await
                .map_err(|e| e.to_string())??;
            let proj = lib
                .projects
                .iter()
                .find(|p| {
                    project_id.as_deref() == Some(p.id.as_str())
                        || name_arg.as_deref() == Some(p.name.as_str())
                })
                .cloned()
                .ok_or_else(|| "未找到指定 project_id 或 name 的项目".to_string())?;

            if let Some(ui_res) = try_call_ui_bridge(
                "open_project",
                json!({ "project_id": proj.id, "recursive": recursive }),
            )
            .await
            {
                let payload = ui_res?;
                return Ok(text_content(json!({ "mode": "live_ui", "result": payload })));
            }

            let dirs: Vec<String> = proj.folders.iter().map(|f| f.path.clone()).collect();
            let items = tokio::task::spawn_blocking(move || scan_folders_sync(&dirs, recursive))
                .await
                .map_err(|e| e.to_string())??;
            Ok(text_content(json!({
                "mode": "headless",
                "project": proj,
                "total": items.len(),
                "preview_items": items.into_iter().take(40).collect::<Vec<_>>()
            })))
        }
        "scan_media" => {
            let dirs = resolve_active_dirs(args.get("dir_path").and_then(|v| v.as_str())).await?;
            let recursive = args.get("recursive").and_then(|v| v.as_bool()).unwrap_or(false);
            let status_f = args.get("status").and_then(|v| v.as_str()).unwrap_or("all").to_string();
            let type_f = args.get("media_type").and_then(|v| v.as_str()).unwrap_or("all").to_string();
            let tag_f = args.get("tag").and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            let offset = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(60).clamp(1, 200) as usize;

            let all_items = tokio::task::spawn_blocking(move || scan_folders_sync(&dirs, recursive))
                .await
                .map_err(|e| e.to_string())??;
            let filtered: Vec<MediaItem> = all_items
                .into_iter()
                .filter(|it| status_f == "all" || it.status == status_f)
                .filter(|it| type_f == "all" || it.media_type == type_f)
                .filter(|it| match &tag_f {
                    Some(t) => it.tags.iter().any(|x| x == t),
                    None => true,
                })
                .collect();
            let total_matched = filtered.len();
            let page: Vec<MediaItem> = filtered.into_iter().skip(offset).take(limit).collect();
            Ok(text_content(json!({
                "total_matched": total_matched,
                "offset": offset,
                "returned": page.len(),
                "items": page
            })))
        }
        "search_media" => {
            let query = args
                .get("query")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "缺少 search query 参数".to_string())?;
            let dirs = resolve_active_dirs(args.get("dir_path").and_then(|v| v.as_str())).await?;
            let recursive = args.get("recursive").and_then(|v| v.as_bool()).unwrap_or(false);
            let apply_ui = args.get("apply_to_ui").and_then(|v| v.as_bool()).unwrap_or(false);

            if apply_ui {
                let _ = try_call_ui_bridge("set_ui_view", json!({ "search_query": query })).await;
            }

            let dirs_clone = dirs.clone();
            let q_clone = query.clone();
            let matched = tokio::task::spawn_blocking(move || {
                let mut ids = std::collections::HashSet::new();
                for dp in &dirs_clone {
                    if let Ok(found) = db::search_fts(Path::new(dp), &q_clone) {
                        ids.extend(found);
                    }
                }
                let items = scan_folders_sync(&dirs_clone, recursive)?;
                let hits: Vec<MediaItem> = items
                    .into_iter()
                    .filter(|i| {
                        ids.contains(&i.id)
                            || i.base_name.to_lowercase().contains(&q_clone.to_lowercase())
                            || i.tags.iter().any(|t| t.to_lowercase().contains(&q_clone.to_lowercase()))
                            || i.description.to_lowercase().contains(&q_clone.to_lowercase())
                    })
                    .collect();
                Ok::<Vec<MediaItem>, String>(hits)
            })
            .await
            .map_err(|e| e.to_string())??;

            Ok(text_content(json!({
                "query": query,
                "total": matched.len(),
                "items": matched.into_iter().take(60).collect::<Vec<_>>()
            })))
        }
        "set_ui_view" => {
            let Some(res) = try_call_ui_bridge("set_ui_view", args).await else {
                return Err("当前没有检测到已打开的 Image Select 桌面窗口，请先启动软件桌面端后再使用页面视角遥控。".to_string());
            };
            Ok(text_content(res?))
        }
        "undo_last_ui_action" => {
            let dir = args.get("direction").and_then(|v| v.as_str()).unwrap_or("undo");
            let Some(res) = try_call_ui_bridge("undo_redo", json!({ "direction": dir })).await else {
                return Err("当前没有检测到已打开的 Image Select 桌面窗口。".to_string());
            };
            Ok(text_content(res?))
        }
        "get_media_details" => {
            let (jpg_path, raw_path, video_path) = if let Some(id) = args.get("id").and_then(|v| v.as_str()) {
                let dirs = resolve_active_dirs(args.get("dir_path").and_then(|v| v.as_str())).await?;
                let found = tokio::task::spawn_blocking(move || scan_folders_sync(&dirs, false))
                    .await
                    .map_err(|e| e.to_string())??
                    .into_iter()
                    .find(|i| i.id == id)
                    .ok_or_else(|| format!("未找到 id={} 的素材", id))?;
                (found.jpg_path, found.raw_path, found.video_path)
            } else {
                (
                    args.get("jpg_path").and_then(|v| v.as_str()).map(|s| s.to_string()),
                    args.get("raw_path").and_then(|v| v.as_str()).map(|s| s.to_string()),
                    args.get("video_path").and_then(|v| v.as_str()).map(|s| s.to_string()),
                )
            };

            let vid_probe = video_path.as_ref().map(|vp| video_ai::probe_video_item(Path::new(vp)));
            let details = tokio::task::spawn_blocking(move || {
                get_media_details_sync(jpg_path.as_deref(), raw_path.as_deref(), video_path.as_deref())
            })
            .await
            .map_err(|e| e.to_string())??;

            Ok(text_content(json!({
                "details": details,
                "video_probe": vid_probe
            })))
        }
        "get_media_preview" => {
            let max_dim = args.get("max_dim").and_then(|v| v.as_u64()).unwrap_or(768).clamp(256, 1536) as u32;
            let frame_count = args.get("frame_count").and_then(|v| v.as_u64()).unwrap_or(4).clamp(2, 8) as usize;
            let mode_arg = args.get("media_type").and_then(|v| v.as_str()).unwrap_or("auto");

            let (resolved_type, jpg_path, raw_path, video_path, label_name) =
                if let Some(p_str) = args.get("path").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
                    let ext = Path::new(p_str)
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("");
                    let is_vid = mode_arg == "video"
                        || (mode_arg == "auto" && crate::is_ext_in(ext, VIDEO_EXTS));
                    let is_raw = crate::is_ext_in(ext, RAW_EXTS);
                    let is_img = crate::is_ext_in(ext, IMAGE_EXTS);
                    if is_vid {
                        ("video".to_string(), None, None, Some(p_str.to_string()), p_str.to_string())
                    } else if is_raw && !is_img {
                        ("image".to_string(), None, Some(p_str.to_string()), None, p_str.to_string())
                    } else {
                        ("image".to_string(), Some(p_str.to_string()), None, None, p_str.to_string())
                    }
                } else if let Some(id) = args.get("id").and_then(|v| v.as_str()) {
                    let dirs = resolve_active_dirs(args.get("dir_path").and_then(|v| v.as_str())).await?;
                    let found = tokio::task::spawn_blocking(move || scan_folders_sync(&dirs, false))
                        .await
                        .map_err(|e| e.to_string())??
                        .into_iter()
                        .find(|i| i.id == id)
                        .ok_or_else(|| format!("未找到 id={} 的素材", id))?;
                    (found.media_type, found.jpg_path, found.raw_path, found.video_path, found.base_name)
                } else {
                    return Err("请提供 path 或 (dir_path + id)".to_string());
                };

            if resolved_type == "video" {
                let vp = video_path.ok_or_else(|| "缺少视频路径".to_string())?;
                let (frames, dur_secs, cover_only) = tokio::task::spawn_blocking(move || {
                    video_ai::extract_video_keyframes_base64(Path::new(&vp), frame_count, max_dim)
                })
                .await
                .map_err(|e| e.to_string())??;

                let mut blocks = vec![json!({
                    "type": "text",
                    "text": format!("视频 {} 预览（约 {:.1} 秒，共返回 {} 帧{}）：", label_name, dur_secs, frames.len(), if cover_only { "，仅封面兜底" } else { "" })
                })];
                for (caption, b64) in frames {
                    blocks.push(json!({ "type": "text", "text": caption }));
                    blocks.push(json!({ "type": "image", "data": b64, "mimeType": "image/jpeg" }));
                }
                Ok(blocks)
            } else {
                let b64 = tokio::task::spawn_blocking(move || {
                    ai::prepare_ai_jpeg_base64(jpg_path.as_deref(), raw_path.as_deref(), max_dim)
                })
                .await
                .map_err(|e| e.to_string())??;
                Ok(vec![
                    json!({ "type": "text", "text": format!("照片 {} 预览（最长边 <= {} px）：", label_name, max_dim) }),
                    json!({ "type": "image", "data": b64, "mimeType": "image/jpeg" }),
                ])
            }
        }
        "analyze_sharpness" => {
            let arr = args
                .get("items")
                .and_then(|v| v.as_array())
                .ok_or_else(|| "缺少 items 数组".to_string())?;
            let targets: Vec<SharpnessTarget> = arr
                .iter()
                .filter_map(|x| serde_json::from_value(x.clone()).ok())
                .collect();
            if targets.is_empty() {
                return Err("items 不能为空".to_string());
            }
            let mut scores = tokio::task::spawn_blocking(move || analyze_sharpness_batch_sync(&targets))
                .await
                .map_err(|e| e.to_string())??;
            scores.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
            Ok(text_content(json!({ "ranked_scores": scores })))
        }
        "update_media_cull" => {
            let updates = args
                .get("updates")
                .and_then(|v| v.as_array())
                .cloned()
                .ok_or_else(|| "缺少 updates 数组".to_string())?;
            if updates.is_empty() {
                return Ok(text_content(json!({ "updated": 0 })));
            }
            let sync_xmp = args.get("sync_xmp").and_then(|v| v.as_bool()).unwrap_or(true);

            // Try Live UI Bridge first when desktop app is running and owns those item IDs
            if let Some(Ok(ui_res)) = try_call_ui_bridge(
                "update_items",
                json!({ "updates": updates }),
            )
            .await
            {
                let matched = ui_res.get("updated").and_then(|v| v.as_u64()).unwrap_or(0);
                if matched > 0 {
                    return Ok(text_content(json!({
                        "mode": "live_ui_with_undo",
                        "result": ui_res
                    })));
                }
            }

            // Headless disk fallback
            let dirs = resolve_active_dirs(args.get("dir_path").and_then(|v| v.as_str())).await?;
            let recursive = args.get("recursive").and_then(|v| v.as_bool()).unwrap_or(false);
            let scanned = tokio::task::spawn_blocking(move || scan_folders_sync(&dirs, recursive))
                .await
                .map_err(|e| e.to_string())??;

            let mut by_id: HashMap<String, MediaItem> =
                scanned.into_iter().map(|i| (i.id.clone(), i)).collect();
            let mut scoped_changes = Vec::new();
            let mut updated_ids = Vec::new();

            for upd in &updates {
                let Some(id) = upd.get("id").and_then(|v| v.as_str()) else {
                    continue;
                };
                if let Some(item) = by_id.get_mut(id) {
                    apply_tag_and_field_update(item, upd);
                    updated_ids.push(item.id.clone());
                    scoped_changes.push(ScopedItemChange {
                        root_dir: item.root_dir.clone(),
                        change: db::ItemChange {
                            id: item.id.clone(),
                            dir_path: item.dir_path.clone(),
                            base_name: item.base_name.clone(),
                            media_type: item.media_type.clone(),
                            jpg_path: item.jpg_path.clone(),
                            raw_path: item.raw_path.clone(),
                            video_path: item.video_path.clone(),
                            status: item.status.clone(),
                            rating: item.rating,
                            color_label: item.color_label.clone(),
                            tags: item.tags.clone(),
                            description: item.description.clone(),
                            camera: item.camera.clone(),
                            lens: item.lens.clone(),
                            focal_length: item.focal_length.clone(),
                            date_taken: item.date_taken.clone(),
                            modified_ms: item.modified_ms,
                            exif_checked: false,
                            rotation: item.rotation,
                            flip_h: item.flip_h,
                            flip_v: item.flip_v,
                        },
                    });
                }
            }

            if !scoped_changes.is_empty() {
                tokio::task::spawn_blocking(move || save_item_changes_sync(None, &scoped_changes, sync_xmp))
                    .await
                    .map_err(|e| e.to_string())??;
            }

            Ok(text_content(json!({
                "mode": "headless",
                "updated": updated_ids.len(),
                "updated_ids": updated_ids
            })))
        }
        "import_tag_scope" => {
            let p = args
                .get("path")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "缺少 path 参数".to_string())?
                .to_string();
            let res = tokio::task::spawn_blocking(move || video_ai::import_tag_scope_file(p))
                .await
                .map_err(|e| e.to_string())??;
            Ok(text_content(serde_json::to_value(res).unwrap_or(Value::Null)))
        }
        "extract_kept_files" => {
            let dirs = resolve_active_dirs(args.get("dir_path").and_then(|v| v.as_str())).await?;
            let recursive = args.get("recursive").and_then(|v| v.as_bool()).unwrap_or(false);
            let target_dir = args
                .get("target_dir")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "缺少 target_dir 参数".to_string())?;
            let mode = args.get("mode").and_then(|v| v.as_str()).unwrap_or("copy").to_string();
            let raw_option = args.get("raw_option").and_then(|v| v.as_str()).unwrap_or("both").to_string();
            let folder_layout = args.get("folder_layout").and_then(|v| v.as_str()).unwrap_or("flat").to_string();
            let dry_run = args.get("dry_run").and_then(|v| v.as_bool()).unwrap_or(false);
            let explicit_ids: Option<Vec<String>> = args
                .get("item_ids")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect());

            let root_dir_first = dirs[0].clone();
            let scanned = tokio::task::spawn_blocking(move || scan_folders_sync(&dirs, recursive))
                .await
                .map_err(|e| e.to_string())??;

            let chosen: Vec<MediaItem> = scanned
                .into_iter()
                .filter(|i| match &explicit_ids {
                    Some(ids) => ids.iter().any(|x| x == &i.id),
                    None => i.status == "keep",
                })
                .collect();

            if dry_run {
                return Ok(text_content(json!({
                    "dry_run": true,
                    "would_extract_groups": chosen.len(),
                    "target_dir": target_dir,
                    "mode": mode,
                    "raw_option": raw_option,
                    "folder_layout": folder_layout,
                    "items": chosen.iter().map(|i| json!({ "id": i.id, "base_name": i.base_name, "media_type": i.media_type })).collect::<Vec<_>>()
                })));
            }

            let extract_items: Vec<ExtractItem> = chosen
                .into_iter()
                .map(|i| ExtractItem {
                    root_dir: i.root_dir,
                    dir_path: i.dir_path,
                    jpg_path: i.jpg_path,
                    raw_path: i.raw_path,
                    video_path: i.video_path,
                    tags: i.tags,
                })
                .collect();

            let res = tokio::task::spawn_blocking(move || {
                extract_kept_files_sync(
                    None,
                    extract_items,
                    &root_dir_first,
                    &target_dir,
                    &mode,
                    &raw_option,
                    &folder_layout,
                )
            })
            .await
            .map_err(|e| e.to_string())??;

            Ok(text_content(serde_json::to_value(res).unwrap_or(Value::Null)))
        }
        _ => Err(format!("未知 MCP 工具: {}", name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static DATA_DIR_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn test_mcp_initialize_tools_list_and_headless_cull_workflow() {
        let _guard = DATA_DIR_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join(format!("image_select_mcp_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let shoot = tmp.join("shoot");
        let out_dir = tmp.join("extracted");
        let data_dir = tmp.join("appdata");
        fs::create_dir_all(&shoot).unwrap();
        fs::create_dir_all(&data_dir).unwrap();
        std::env::set_var("IMAGE_SELECT_DATA_DIR", &data_dir);

        // Create two test JPEGs (one sharp checkerboard, one soft blurred)
        let mut sharp = image::RgbImage::new(240, 180);
        for y in 0..180 {
            for x in 0..240 {
                let v = if ((x + y) % 2) == 0 { 240 } else { 40 };
                sharp.put_pixel(x, y, image::Rgb([v, v, v]));
            }
        }
        let sharp_dyn = image::DynamicImage::ImageRgb8(sharp);
        let soft_dyn = sharp_dyn.blur(4.0);
        let p1 = shoot.join("DSC001.JPG");
        let p2 = shoot.join("DSC002.JPG");
        sharp_dyn.save(&p1).unwrap();
        soft_dyn.save(&p2).unwrap();

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            // 1. initialize
            let init_resp = handle_jsonrpc_line(
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
            )
            .await
            .unwrap();
            assert_eq!(init_resp["result"]["serverInfo"]["name"], "image-select");

            // 2. tools/list
            let list_resp = handle_jsonrpc_line(
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            )
            .await
            .unwrap();
            let tools = list_resp["result"]["tools"].as_array().unwrap();
            assert!(tools.len() >= 14);

            // 3. scan_media
            let scan_req = json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "scan_media",
                    "arguments": { "dir_path": shoot.to_string_lossy() }
                }
            })
            .to_string();
            let scan_resp = handle_jsonrpc_line(&scan_req).await.unwrap();
            let scan_text = scan_resp["result"]["content"][0]["text"].as_str().unwrap();
            let scan_val: Value = serde_json::from_str(scan_text).unwrap();
            assert_eq!(scan_val["total_matched"], 2);
            let items = scan_val["items"].as_array().unwrap();

            // 4. analyze_sharpness
            let sharp_req = json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "analyze_sharpness",
                    "arguments": {
                        "items": items.iter().map(|i| json!({ "id": i["id"], "jpg_path": i["jpg_path"] })).collect::<Vec<_>>()
                    }
                }
            })
            .to_string();
            let sharp_resp = handle_jsonrpc_line(&sharp_req).await.unwrap();
            let sharp_val: Value = serde_json::from_str(sharp_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
            let ranked = sharp_val["ranked_scores"].as_array().unwrap();
            assert_eq!(ranked.len(), 2);
            let best_id = ranked[0]["id"].as_str().unwrap().to_string();
            assert!(best_id.to_lowercase().contains("dsc001"), "best_id={}", best_id);

            // 5. get_media_preview (multimodal image block)
            let prev_req = json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "get_media_preview",
                    "arguments": { "path": p1.to_string_lossy(), "max_dim": 512 }
                }
            })
            .to_string();
            let prev_resp = handle_jsonrpc_line(&prev_req).await.unwrap();
            assert_eq!(prev_resp["result"]["content"][1]["type"], "image");
            assert_eq!(prev_resp["result"]["content"][1]["mimeType"], "image/jpeg");

            // 6. update_media_cull (keep + 5 stars + tags + XMP)
            let upd_req = json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "update_media_cull",
                    "arguments": {
                        "dir_path": shoot.to_string_lossy(),
                        "sync_xmp": true,
                        "updates": [{
                            "id": best_id,
                            "status": "keep",
                            "rating": 5,
                            "add_tags": ["高清", "MCP精选"]
                        }]
                    }
                }
            })
            .to_string();
            let upd_resp = handle_jsonrpc_line(&upd_req).await.unwrap();
            assert_eq!(upd_resp["result"]["isError"], false);
            assert!(shoot.join("DSC001.xmp").exists());

            // 7. search_media FTS5 + extract_kept_files
            let ext_req = json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "extract_kept_files",
                    "arguments": {
                        "dir_path": shoot.to_string_lossy(),
                        "target_dir": out_dir.to_string_lossy(),
                        "mode": "copy"
                    }
                }
            })
            .to_string();
            let ext_resp = handle_jsonrpc_line(&ext_req).await.unwrap();
            let ext_val: Value = serde_json::from_str(ext_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(ext_val["extracted_images"], 1);
            assert!(out_dir.join("DSC001.JPG").exists());
            assert!(out_dir.join("DSC001.xmp").exists());
            assert!(!out_dir.join("DSC002.JPG").exists());
        });

        std::env::remove_var("IMAGE_SELECT_DATA_DIR");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_mcp_live_ui_bridge_roundtrip_and_auth() {
        let _guard = DATA_DIR_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join(format!("image_select_bridge_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        std::env::set_var("IMAGE_SELECT_DATA_DIR", &tmp);

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let token = "secret_bridge_tok_12345".to_string();
        fs::write(
            tmp.join(BRIDGE_FILENAME),
            serde_json::to_string(&BridgeInfo {
                port,
                token: token.clone(),
                pid: std::process::id(),
            })
            .unwrap(),
        )
        .unwrap();

        let srv_token = token.clone();
        let handle = std::thread::spawn(move || {
            for idx in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut buf = [0u8; 4096];
                let n = std::io::Read::read(&mut stream, &mut buf).unwrap_or(0);
                let req_txt = String::from_utf8_lossy(&buf[..n]);
                let auth_ok = req_txt.contains(&format!("Bearer {}", srv_token));
                let body = if idx == 0 && auth_ok {
                    json!({ "ok": true, "payload": { "view_mode": "single", "active_id": "img_1" } }).to_string()
                } else {
                    json!({ "ok": false, "error": "Unauthorized" }).to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let res = rt.block_on(try_call_ui_bridge("set_ui_view", json!({ "view_mode": "single" }))).unwrap().unwrap();
        assert_eq!(res["view_mode"], "single");
        assert_eq!(res["active_id"], "img_1");

        // Verify wrong token fails cleanly
        fs::write(
            tmp.join(BRIDGE_FILENAME),
            serde_json::to_string(&BridgeInfo { port, token: "wrong".into(), pid: 1 }).unwrap(),
        )
        .unwrap();
        let err_res = rt.block_on(try_call_ui_bridge("get_ui_state", json!({}))).unwrap();
        assert!(err_res.is_err());

        let _ = handle.join();
        std::env::remove_var("IMAGE_SELECT_DATA_DIR");
        let _ = fs::remove_dir_all(&tmp);
    }
}
