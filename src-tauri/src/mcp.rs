use crate::{
    analyze_sharpness_batch_sync, extract_kept_files_sync, get_media_details_sync,
    save_item_changes_sync, scan_folders_sync, ExtractItem, MediaItem, ScopedItemChange,
    SharpnessTarget, IMAGE_EXTS, RAW_EXTS, VIDEO_EXTS,
};
use crate::{ai, db, library, video_ai};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{hash_map::RandomState, HashMap, HashSet};
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader as TokioBufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, Semaphore};

const BRIDGE_FILENAME: &str = "mcp_bridge.json";
const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
const MAX_MCP_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_MCP_HEADER_BYTES: usize = 64 * 1024;
const MAX_MCP_HEADER_LINE_BYTES: usize = 8 * 1024;
const MAX_MCP_HEADER_COUNT: usize = 64;
const MAX_MCP_IN_FLIGHT: usize = 8;
const MAX_SHARPNESS_BATCH: usize = 100;
const MAX_RPC_BATCH_LEN: usize = 100;
static BRIDGE_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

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
    let Ok(raw) = fs::read_to_string(&path) else {
        return;
    };
    let Ok(info) = serde_json::from_str::<BridgeInfo>(&raw) else {
        return;
    };
    let my_pid = std::process::id();
    let is_owner = match expected_port {
        Some(port) => info.port == port && info.pid == my_pid,
        None => info.pid == my_pid,
    };
    if is_owner {
        let _ = fs::remove_file(path);
    }
}

fn write_bridge_file_atomic(path: &Path, json_str: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建桥接目录失败: {}", e))?;
    }
    let tmp_path = path.with_file_name(format!(
        ".mcp_bridge.tmp_{}_{}",
        std::process::id(),
        BRIDGE_TMP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let mut opts = fs::OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let write_res = (|| -> std::io::Result<()> {
        let mut f = opts.open(&tmp_path)?;
        f.write_all(json_str.as_bytes())?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("写入临时桥接文件失败: {}", e));
    }
    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("原子替换桥接文件失败: {}", e));
    }
    Ok(())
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
                let _ = write_bridge_file_atomic(&path, &json_str);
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

    let head_str = std::str::from_utf8(&buf[..header_end - 4])
        .map_err(|_| "HTTP headers contain invalid UTF-8".to_string())?;
    let mut lines = head_str.split("\r\n");
    let req_line = lines.next().unwrap_or_default();
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_ascii_uppercase();
    let target = parts.next().unwrap_or("").to_string();
    let version = parts.next().unwrap_or("");
    if method.is_empty() || target.is_empty() || !version.starts_with("HTTP/1.") || parts.next().is_some() {
        return Err("Malformed HTTP request line".to_string());
    }

    let mut headers = HashMap::new();
    let mut content_len: Option<usize> = None;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            return Err("Malformed HTTP header line".to_string());
        };
        let key = k.trim().to_ascii_lowercase();
        if key.is_empty() {
            return Err("Empty HTTP header name".to_string());
        }
        let val = v.trim().to_string();
        if key == "transfer-encoding" {
            return Err("Transfer-Encoding is not supported".to_string());
        }
        if key == "content-length" {
            if content_len.is_some() {
                return Err("Duplicate Content-Length header".to_string());
            }
            if val.is_empty() || !val.bytes().all(|b| b.is_ascii_digit()) {
                return Err("Invalid Content-Length header".to_string());
            }
            let parsed: usize = val
                .parse()
                .map_err(|_| "Content-Length overflow".to_string())?;
            if parsed > 8 * 1024 * 1024 {
                return Err("Request body too large".to_string());
            }
            content_len = Some(parsed);
        }
        headers.insert(key, val);
    }

    let content_len = content_len.unwrap_or(0);
    let total_expected = header_end
        .checked_add(content_len)
        .ok_or_else(|| "Request length overflow".to_string())?;

    while buf.len() < total_expected {
        let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("Unexpected EOF before HTTP body completed".to_string());
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = buf[header_end..total_expected].to_vec();
    Ok((method, target, headers, body))
}

async fn write_http_json(stream: &mut TcpStream, status: &str, body: &Value) {
    use tokio::io::AsyncWriteExt;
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
    let (method, target, headers, body) = match tokio::time::timeout(
        Duration::from_secs(5),
        read_http_request(&mut stream),
    )
    .await
    {
        Ok(Ok(req)) => req,
        Ok(Err(err)) => {
            write_http_json(
                &mut stream,
                "400 Bad Request",
                &json!({ "ok": false, "pid": std::process::id(), "error": err }),
            )
            .await;
            return Ok(());
        }
        Err(_) => {
            write_http_json(
                &mut stream,
                "408 Request Timeout",
                &json!({ "ok": false, "pid": std::process::id(), "error": "HTTP request read timeout" }),
            )
            .await;
            return Ok(());
        }
    };

    let expected_auth = format!("Bearer {}", state.token);
    if headers.get("authorization").map(|s| s.as_str()) != Some(expected_auth.as_str()) {
        write_http_json(
            &mut stream,
            "401 Unauthorized",
            &json!({ "ok": false, "pid": std::process::id(), "error": "Invalid or missing bridge token" }),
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
                    &json!({ "ok": false, "pid": std::process::id(), "error": format!("Invalid JSON: {}", e) }),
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
                &json!({ "ok": false, "pid": std::process::id(), "error": "Missing action field" }),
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
                &json!({ "ok": false, "pid": std::process::id(), "error": format!("Emit failed: {}", e) }),
            )
            .await;
            return Ok(());
        }

        match tokio::time::timeout(Duration::from_secs(15), rx).await {
            Ok(Ok(Ok(payload))) => {
                write_http_json(
                    &mut stream,
                    "200 OK",
                    &json!({ "ok": true, "pid": std::process::id(), "payload": payload }),
                )
                .await;
            }
            Ok(Ok(Err(err_msg))) => {
                write_http_json(
                    &mut stream,
                    "200 OK",
                    &json!({ "ok": false, "pid": std::process::id(), "error": err_msg }),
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
                    &json!({ "ok": false, "pid": std::process::id(), "error": "Desktop UI did not respond within 15s" }),
                )
                .await;
            }
        }
        return Ok(());
    }

    write_http_json(
        &mut stream,
        "404 Not Found",
        &json!({ "ok": false, "pid": std::process::id(), "error": "Unknown endpoint" }),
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
    if info.port == 0 || info.token.is_empty() || info.pid == 0 {
        return None;
    }

    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(16))
        .connect_timeout(Duration::from_millis(800))
        .build()
        .ok()?;

    let is_write = matches!(action, "update_items" | "undo_redo");
    let url = format!("http://127.0.0.1:{}/bridge/command", info.port);
    let resp = match client
        .post(&url)
        .bearer_auth(&info.token)
        .json(&json!({ "action": action, "args": args }))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            if e.is_connect() {
                return None; // Failed to establish TCP connection (stale/offline bridge) -> headless fallback allowed
            }
            return Some(Err(format!(
                "桌面控制桥请求结果未知（已阻止回退到无头写入以防重复执行）: {}",
                e
            )));
        }
    };

    let status = resp.status();
    let raw_body = match resp.text().await {
        Ok(t) => t,
        Err(e) => return Some(Err(format!("读取桌面控制桥响应失败: {}", e))),
    };
    let json_val: Value = match serde_json::from_str(&raw_body) {
        Ok(v) => v,
        Err(e) => {
            if !is_write && (status.as_u16() == 404 || status.as_u16() == 405) {
                // Read-only probe against unrelated service on reused port after crash.
                return None;
            }
            return Some(Err(format!(
                "解析桌面控制桥响应失败 (HTTP {}): {}",
                status.as_u16(),
                e
            )));
        }
    };

    if let Some(resp_pid) = json_val.get("pid").and_then(|v| v.as_u64()) {
        if resp_pid != info.pid as u64 {
            return Some(Err(format!(
                "桌面控制桥 PID 不匹配 (bridge_file={}, remote={})",
                info.pid, resp_pid
            )));
        }
    }

    if !status.is_success() {
        let msg = json_val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("桌面 UI 控制桥 HTTP 请求失败");
        return Some(Err(format!("HTTP {} : {}", status.as_u16(), msg)));
    }

    if json_val.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        match json_val.get("payload") {
            Some(payload) if !payload.is_null() => Some(Ok(payload.clone())),
            _ => Some(Err("桌面控制桥响应缺少有效的 payload 字段".to_string())),
        }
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum McpFraming {
    Ndjson,
    ContentLength,
}

fn looks_like_lsp_header_line(trimmed: &str) -> bool {
    let Some((name, _)) = trimmed.split_once(':') else {
        return false;
    };
    let name_t = name.trim();
    name_t.eq_ignore_ascii_case("content-length") || name_t.eq_ignore_ascii_case("content-type")
}

#[derive(Clone, Copy)]
struct McpLimits {
    max_body_bytes: usize,
    max_line_bytes: usize,
    max_discard_bytes: usize,
    max_header_bytes: usize,
    max_header_line_bytes: usize,
    max_header_count: usize,
    max_in_flight: usize,
}

impl Default for McpLimits {
    fn default() -> Self {
        Self {
            max_body_bytes: MAX_MCP_MESSAGE_BYTES,
            max_line_bytes: MAX_MCP_MESSAGE_BYTES,
            max_discard_bytes: MAX_MCP_MESSAGE_BYTES * 2,
            max_header_bytes: MAX_MCP_HEADER_BYTES,
            max_header_line_bytes: MAX_MCP_HEADER_LINE_BYTES,
            max_header_count: MAX_MCP_HEADER_COUNT,
            max_in_flight: MAX_MCP_IN_FLIGHT,
        }
    }
}

enum BoundedLine {
    Eof,
    Line(Vec<u8>),
    TooLong {
        discarded_to_newline: bool,
        prefix: Vec<u8>,
    },
}

async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
    max_discard_bytes: usize,
) -> std::io::Result<BoundedLine> {
    let mut out = Vec::new();
    let mut prefix = Vec::new();
    let mut too_long = false;
    let mut discarded = 0usize;

    let push_prefix = |prefix: &mut Vec<u8>, bytes: &[u8]| {
        for &b in bytes {
            if prefix.is_empty() && (b == b' ' || b == b'\t' || b == b'\r') {
                continue;
            }
            if prefix.len() >= 32 {
                break;
            }
            prefix.push(b);
        }
    };

    loop {
        let chunk = reader.fill_buf().await?;
        if chunk.is_empty() {
            if too_long {
                return Ok(BoundedLine::TooLong {
                    discarded_to_newline: false,
                    prefix,
                });
            }
            if out.is_empty() {
                return Ok(BoundedLine::Eof);
            }
            if out.last() == Some(&b'\r') {
                out.pop();
            }
            return Ok(BoundedLine::Line(out));
        }

        if let Some(nl_pos) = chunk.iter().position(|&b| b == b'\n') {
            let segment = &chunk[..nl_pos];
            if !too_long {
                if out.len().saturating_add(segment.len()) <= max_bytes {
                    out.extend_from_slice(segment);
                    reader.consume(nl_pos + 1);
                    if out.last() == Some(&b'\r') {
                        out.pop();
                    }
                    return Ok(BoundedLine::Line(out));
                }
                if prefix.is_empty() && !out.is_empty() {
                    push_prefix(&mut prefix, &out);
                }
                push_prefix(&mut prefix, segment);
                let overflow = out.len().saturating_add(segment.len()).saturating_sub(max_bytes);
                if overflow > max_discard_bytes {
                    reader.consume(nl_pos + 1);
                    return Ok(BoundedLine::TooLong {
                        discarded_to_newline: false,
                        prefix,
                    });
                }
                reader.consume(nl_pos + 1);
                return Ok(BoundedLine::TooLong {
                    discarded_to_newline: true,
                    prefix,
                });
            } else {
                let next_discard = discarded.saturating_add(segment.len());
                reader.consume(nl_pos + 1);
                return Ok(BoundedLine::TooLong {
                    discarded_to_newline: next_discard <= max_discard_bytes,
                    prefix,
                });
            }
        }

        let len = chunk.len();
        if !too_long {
            if out.len().saturating_add(len) <= max_bytes {
                out.extend_from_slice(chunk);
                reader.consume(len);
                continue;
            }
            push_prefix(&mut prefix, &out);
            push_prefix(&mut prefix, chunk);
            discarded = out.len().saturating_add(len).saturating_sub(max_bytes);
            out.clear();
            out.shrink_to_fit();
            too_long = true;
            reader.consume(len);
            if discarded > max_discard_bytes {
                return Ok(BoundedLine::TooLong {
                    discarded_to_newline: false,
                    prefix,
                });
            }
        } else {
            discarded = discarded.saturating_add(len);
            reader.consume(len);
            if discarded > max_discard_bytes {
                return Ok(BoundedLine::TooLong {
                    discarded_to_newline: false,
                    prefix,
                });
            }
        }
    }
}

fn parse_content_length_header_with_limit(line: &str, max_body_bytes: usize) -> Option<Result<usize, String>> {
    let (k, v) = line.split_once(':')?;
    if !k.trim().eq_ignore_ascii_case("content-length") {
        return None;
    }
    let val = v.trim();
    if val.is_empty() || !val.bytes().all(|b| b.is_ascii_digit()) {
        return Some(Err("Invalid Content-Length header".to_string()));
    }
    match val.parse::<usize>() {
        Ok(n) if n > 0 && n <= max_body_bytes => Some(Ok(n)),
        Ok(0) => Some(Err("Content-Length must be positive".to_string())),
        _ => Some(Err(format!(
            "Content-Length exceeds limit ({} bytes)",
            max_body_bytes
        ))),
    }
}

async fn serve_mcp_stream<R, W, F, Fut>(
    reader: R,
    mut writer: W,
    limits: McpLimits,
    handler: F,
) where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
    F: Fn(String) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Option<Value>> + Send + 'static,
{
    use tokio::io::AsyncReadExt;

    let mut reader = TokioBufReader::new(reader);
    let (out_tx, mut out_rx) = mpsc::channel::<(McpFraming, Value)>(256);
    let sem = Arc::new(Semaphore::new(limits.max_in_flight.max(1)));
    let handler = Arc::new(handler);

    let writer_handle = tokio::spawn(async move {
        while let Some((framing, resp)) = out_rx.recv().await {
            if let Ok(bytes) = serde_json::to_vec(&resp) {
                let ok = match framing {
                    McpFraming::ContentLength => {
                        let hdr = format!("Content-Length: {}\r\n\r\n", bytes.len());
                        writer.write_all(hdr.as_bytes()).await.is_ok()
                            && writer.write_all(&bytes).await.is_ok()
                    }
                    McpFraming::Ndjson => {
                        writer.write_all(&bytes).await.is_ok()
                            && writer.write_all(b"\n").await.is_ok()
                    }
                };
                if !ok || writer.flush().await.is_err() {
                    break;
                }
            }
        }
    });

    let mut in_flight: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    let max_first_line = limits.max_line_bytes.max(limits.max_header_line_bytes);

    loop {
        match read_bounded_line(&mut reader, max_first_line, limits.max_discard_bytes).await {
            Ok(BoundedLine::Eof) => break,
            Ok(BoundedLine::TooLong {
                discarded_to_newline,
                prefix,
            }) => {
                let prefix_str = String::from_utf8_lossy(&prefix);
                let first_non_ws = prefix_str.trim_start();
                let is_hdr = looks_like_lsp_header_line(first_non_ws);
                let confirmed_ndjson =
                    first_non_ws.starts_with('{') || first_non_ws.starts_with('[');
                let framing = if is_hdr {
                    McpFraming::ContentLength
                } else {
                    McpFraming::Ndjson
                };
                let _ = out_tx
                    .send((
                        framing,
                        jsonrpc_error(
                            Value::Null,
                            -32600,
                            format!("Message line exceeds limit ({} bytes)", limits.max_line_bytes),
                        ),
                    ))
                    .await;
                if is_hdr || !discarded_to_newline || !confirmed_ndjson {
                    break;
                }
                continue;
            }
            Ok(BoundedLine::Line(raw_line)) => {
                let line = match String::from_utf8(raw_line) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = out_tx
                            .send((
                                McpFraming::Ndjson,
                                jsonrpc_error(
                                    Value::Null,
                                    -32700,
                                    format!("Invalid UTF-8 line: {}", e),
                                ),
                            ))
                            .await;
                        continue;
                    }
                };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }

                let (framing, payload_str) = if looks_like_lsp_header_line(trimmed) {
                    let mut content_len: Option<usize> = None;
                    let mut header_err: Option<String> = None;
                    let mut header_bytes = line.len();
                    let mut header_count = 1usize;

                    if line.len() > limits.max_header_line_bytes {
                        header_err = Some(format!(
                            "Header line exceeds limit ({} bytes)",
                            limits.max_header_line_bytes
                        ));
                    } else if header_bytes > limits.max_header_bytes {
                        header_err = Some(format!(
                            "Headers exceed limit ({} bytes)",
                            limits.max_header_bytes
                        ));
                    } else if let Some(parsed) =
                        parse_content_length_header_with_limit(trimmed, limits.max_body_bytes)
                    {
                        match parsed {
                            Ok(n) => content_len = Some(n),
                            Err(e) => header_err = Some(e),
                        }
                    }

                    if header_err.is_none() {
                        loop {
                            match read_bounded_line(
                                &mut reader,
                                limits.max_header_line_bytes,
                                limits.max_header_bytes,
                            )
                            .await
                            {
                                Ok(BoundedLine::Eof) => {
                                    if header_err.is_none() {
                                        header_err = Some("EOF before header terminator".to_string());
                                    }
                                    break;
                                }
                                Ok(BoundedLine::TooLong { .. }) => {
                                    header_err = Some(format!(
                                        "Header line exceeds limit ({} bytes)",
                                        limits.max_header_line_bytes
                                    ));
                                    break;
                                }
                                Ok(BoundedLine::Line(hdr_raw)) => {
                                    header_bytes = header_bytes.saturating_add(hdr_raw.len() + 2);
                                    if header_bytes > limits.max_header_bytes {
                                        header_err = Some(format!(
                                            "Headers exceed limit ({} bytes)",
                                            limits.max_header_bytes
                                        ));
                                        break;
                                    }
                                    let hdr_line = match String::from_utf8(hdr_raw) {
                                        Ok(s) => s,
                                        Err(_) => {
                                            header_err = Some("Invalid UTF-8 in headers".to_string());
                                            break;
                                        }
                                    };
                                    let ht = hdr_line.trim();
                                    if ht.is_empty() {
                                        break;
                                    }
                                    header_count += 1;
                                    if header_count > limits.max_header_count {
                                        header_err = Some(format!(
                                            "Too many header lines (max {})",
                                            limits.max_header_count
                                        ));
                                        break;
                                    }
                                    if let Some(parsed) = parse_content_length_header_with_limit(
                                        ht,
                                        limits.max_body_bytes,
                                    ) {
                                        if content_len.is_some() {
                                            header_err = Some("Duplicate Content-Length".to_string());
                                        } else {
                                            match parsed {
                                                Ok(n) => content_len = Some(n),
                                                Err(e) => header_err = Some(e),
                                            }
                                        }
                                    }
                                }
                                Err(_) => {
                                    header_err = Some("Read error in headers".to_string());
                                    break;
                                }
                            }
                        }
                    }

                    if let Some(err) = header_err {
                        let _ = out_tx
                            .send((
                                McpFraming::ContentLength,
                                jsonrpc_error(Value::Null, -32600, err),
                            ))
                            .await;
                        break;
                    }

                    let Some(len) = content_len else {
                        let _ = out_tx
                            .send((
                                McpFraming::ContentLength,
                                jsonrpc_error(Value::Null, -32600, "Missing Content-Length header"),
                            ))
                            .await;
                        break;
                    };

                    let mut buf = vec![0u8; len];
                    if reader.read_exact(&mut buf).await.is_err() {
                        break;
                    }
                    match String::from_utf8(buf) {
                        Ok(s) => (McpFraming::ContentLength, s),
                        Err(e) => {
                            let _ = out_tx
                                .send((
                                    McpFraming::ContentLength,
                                    jsonrpc_error(
                                        Value::Null,
                                        -32700,
                                        format!("Invalid UTF-8 payload: {}", e),
                                    ),
                                ))
                                .await;
                            continue;
                        }
                    }
                } else {
                    if line.len() > limits.max_line_bytes {
                        let _ = out_tx
                            .send((
                                McpFraming::Ndjson,
                                jsonrpc_error(
                                    Value::Null,
                                    -32600,
                                    format!(
                                        "Message line exceeds limit ({} bytes)",
                                        limits.max_line_bytes
                                    ),
                                ),
                            ))
                            .await;
                        continue;
                    }
                    (McpFraming::Ndjson, trimmed.to_string())
                };

                in_flight.retain(|h| !h.is_finished());
                let Ok(permit) = sem.clone().acquire_owned().await else {
                    break;
                };
                let tx = out_tx.clone();
                let h = handler.clone();
                in_flight.push(tokio::spawn(async move {
                    let _permit = permit;
                    if let Some(resp) = h(payload_str).await {
                        let _ = tx.send((framing, resp)).await;
                    }
                }));
            }
            Err(_) => break,
        }
    }

    for h in in_flight {
        let _ = h.await;
    }
    drop(out_tx);
    let _ = writer_handle.await;
}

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

    rt.block_on(serve_mcp_stream(
        tokio::io::stdin(),
        tokio::io::stdout(),
        McpLimits::default(),
        |line| async move { handle_jsonrpc_line(&line).await },
    ));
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
                    "id": { "type": "string" },
                    "recursive": { "type": "boolean", "description": "Optional recursive flag when looking up by id (defaults to searching root then subdirs)" }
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
                    "recursive": { "type": "boolean", "description": "Optional recursive flag when looking up by id (defaults to searching root then subdirs)" },
                    "media_type": { "type": "string", "enum": ["auto", "image", "video"], "default": "auto" },
                    "max_dim": { "type": "integer", "default": 768 },
                    "frame_count": { "type": "integer", "default": 4, "description": "Number of evenly spaced keyframes (2-8) for videos" }
                }
            }
        },
        {
            "name": "find_media_matches",
            "description": "Find exact byte matches of complete media units (including RAW pairs and videos; excluding XMP), or rank photos by preview similarity to a reference_id from scan_media. Groups contain IDs. In similar mode the reference is first. Scores are not proof of identity. Does not mark or delete files.",
            "inputSchema": {
                "type": "object",
                "required": ["dir_path"],
                "properties": {
                    "dir_path": { "type": "string", "description": "Explicit source folder, up to 5000 review units" },
                    "recursive": { "type": "boolean", "default": false },
                    "mode": { "type": "string", "enum": ["exact", "similar"], "default": "exact" },
                    "reference_id": { "type": "string", "description": "Required only in similar mode" },
                    "minimum": { "type": "integer", "minimum": 70, "maximum": 100, "default": 90, "description": "Minimum visual score in similar mode" }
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

fn jsonrpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message.into() }
    })
}

fn is_valid_rpc_id(v: &Value) -> bool {
    matches!(v, Value::String(_) | Value::Number(_) | Value::Null)
}

fn is_known_tool_name(name: &str) -> bool {
    matches!(
        name,
        "get_app_state"
            | "list_library"
            | "open_folder"
            | "open_project"
            | "scan_media"
            | "search_media"
            | "set_ui_view"
            | "get_media_details"
            | "get_media_preview"
            | "find_media_matches"
            | "analyze_sharpness"
            | "update_media_cull"
            | "import_tag_scope"
            | "extract_kept_files"
            | "undo_last_ui_action"
    )
}

async fn handle_single_jsonrpc_value(req: Value) -> Option<Value> {
    let Some(obj) = req.as_object() else {
        return Some(jsonrpc_error(
            Value::Null,
            -32600,
            "Invalid Request: expected JSON object",
        ));
    };

    let raw_id = obj.get("id");
    let safe_id = match raw_id {
        Some(v) if is_valid_rpc_id(v) => v.clone(),
        Some(_) => {
            return Some(jsonrpc_error(
                Value::Null,
                -32600,
                "Invalid Request: id must be string, number, or null",
            ));
        }
        None => Value::Null,
    };

    if obj.get("jsonrpc").and_then(|v| v.as_str()) != Some("2.0") {
        return Some(jsonrpc_error(
            safe_id,
            -32600,
            "Invalid Request: jsonrpc must be \"2.0\"",
        ));
    }

    let Some(method) = obj.get("method").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) else {
        return Some(jsonrpc_error(
            safe_id,
            -32600,
            "Invalid Request: method must be a non-empty string",
        ));
    };

    // JSON-RPC notifications (no id) do not receive a response
    if raw_id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let req_id = safe_id;

    let params = match obj.get("params") {
        None | Some(Value::Null) => Value::Null,
        Some(v @ Value::Object(_)) | Some(v @ Value::Array(_)) => v.clone(),
        Some(_) => {
            return Some(jsonrpc_error(
                req_id,
                -32602,
                "Invalid params: params must be an object or array",
            ));
        }
    };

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
            let Some(params_obj) = params.as_object() else {
                return Some(jsonrpc_error(
                    req_id,
                    -32602,
                    "Invalid params: tools/call requires an object params",
                ));
            };
            let Some(tool_name) = params_obj
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Some(jsonrpc_error(
                    req_id,
                    -32602,
                    "Invalid params: missing or invalid tool name",
                ));
            };
            if !is_known_tool_name(tool_name) {
                return Some(jsonrpc_error(
                    req_id,
                    -32602,
                    format!("Invalid params: unknown tool '{}'", tool_name),
                ));
            }
            let args = match params_obj.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(v @ Value::Object(_)) => v.clone(),
                Some(_) => {
                    return Some(jsonrpc_error(
                        req_id,
                        -32602,
                        "Invalid params: arguments must be an object",
                    ));
                }
            };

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
        _ => Some(jsonrpc_error(
            req_id,
            -32601,
            format!("Method not found: {}", method),
        )),
    }
}

pub(crate) async fn handle_jsonrpc_line(line: &str) -> Option<Value> {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return Some(jsonrpc_error(
                Value::Null,
                -32700,
                format!("Parse error: {}", e),
            ));
        }
    };

    if let Value::Array(arr) = req {
        if arr.is_empty() {
            return Some(jsonrpc_error(
                Value::Null,
                -32600,
                "Invalid Request: empty batch array",
            ));
        }
        if arr.len() > MAX_RPC_BATCH_LEN {
            return Some(jsonrpc_error(
                Value::Null,
                -32600,
                format!("Invalid Request: batch size exceeds {}", MAX_RPC_BATCH_LEN),
            ));
        }
        let mut responses = Vec::new();
        for item in arr {
            if let Some(resp) = handle_single_jsonrpc_value(item).await {
                responses.push(resp);
            }
        }
        return if responses.is_empty() {
            None
        } else {
            Some(Value::Array(responses))
        };
    }

    handle_single_jsonrpc_value(req).await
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
    match try_call_ui_bridge("get_ui_state", json!({})).await {
        Some(Ok(state)) => {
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
        Some(Err(e)) => {
            return Err(format!("连接桌面窗口失败: {}", e));
        }
        None => {}
    }
    Err("未指定 dir_path，且当前未检测到已打开目录的桌面窗口".to_string())
}

fn validate_and_normalize_cull_update(upd: &Value, idx: usize) -> Result<Value, String> {
    let Some(obj) = upd.as_object() else {
        return Err(format!("updates[{}] 必须为 JSON 对象", idx));
    };
    let Some(id) = obj.get("id").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) else {
        return Err(format!("updates[{}] 缺少有效 id 字符串", idx));
    };

    let mut clean = serde_json::Map::new();
    clean.insert("id".to_string(), Value::String(id.to_string()));

    if let Some(st_val) = obj.get("status") {
        let Some(st) = st_val.as_str().map(str::trim) else {
            return Err(format!("updates[{}] status 必须为字符串", idx));
        };
        if !matches!(st, "pending" | "keep" | "reject") {
            return Err(format!(
                "updates[{}] 无效 status '{}'（仅支持 pending | keep | reject）",
                idx, st
            ));
        }
        clean.insert("status".to_string(), Value::String(st.to_string()));
    }

    if let Some(r_val) = obj.get("rating") {
        let Some(r) = r_val.as_i64() else {
            return Err(format!("updates[{}] rating 必须为 0..=5 整数", idx));
        };
        if !(0..=5).contains(&r) {
            return Err(format!("updates[{}] rating 超出范围 0..=5: {}", idx, r));
        }
        clean.insert("rating".to_string(), json!(r));
    }

    if let Some(c_val) = obj.get("color_label") {
        let Some(c_raw) = c_val.as_str() else {
            return Err(format!("updates[{}] color_label 必须为字符串", idx));
        };
        let c_norm = c_raw.trim().to_ascii_lowercase();
        if !matches!(
            c_norm.as_str(),
            "" | "red" | "yellow" | "green" | "blue" | "purple"
        ) {
            return Err(format!(
                "updates[{}] 无效 color_label '{}'（仅支持空或 red/yellow/green/blue/purple）",
                idx, c_raw
            ));
        }
        clean.insert("color_label".to_string(), Value::String(c_norm));
    }

    if let Some(d_val) = obj.get("description") {
        let Some(d) = d_val.as_str() else {
            return Err(format!("updates[{}] description 必须为字符串", idx));
        };
        clean.insert("description".to_string(), Value::String(d.to_string()));
    }

    for arr_key in ["tags", "add_tags", "remove_tags"] {
        if let Some(a_val) = obj.get(arr_key) {
            let Some(arr) = a_val.as_array() else {
                return Err(format!("updates[{}] {} 必须为字符串数组", idx, arr_key));
            };
            let mut normalized = Vec::with_capacity(arr.len());
            for elem in arr {
                let Some(s) = elem.as_str() else {
                    return Err(format!(
                        "updates[{}] {} 中的元素必须为字符串",
                        idx, arr_key
                    ));
                };
                normalized.push(Value::String(s.to_string()));
            }
            clean.insert(arr_key.to_string(), Value::Array(normalized));
        }
    }

    Ok(Value::Object(clean))
}

fn dedupe_unknown_ids(requested: &[String], matched: &HashSet<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for id in requested {
        if !matched.contains(id) && seen.insert(id.clone()) {
            out.push(id.clone());
        }
    }
    out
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
        let c_norm = c.trim().to_ascii_lowercase();
        if matches!(
            c_norm.as_str(),
            "" | "red" | "yellow" | "green" | "blue" | "purple"
        ) {
            item.color_label = c_norm;
        }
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

async fn lookup_item_by_id(
    dirs: Vec<String>,
    id: &str,
    recursive_opt: Option<bool>,
) -> Result<MediaItem, String> {
    let target_id = id.to_string();
    tokio::task::spawn_blocking(move || {
        let try_scan = |rec: bool| -> Result<Option<MediaItem>, String> {
            let items = scan_folders_sync(&dirs, rec)?;
            Ok(items.into_iter().find(|i| i.id == target_id))
        };
        match recursive_opt {
            Some(rec) => try_scan(rec)?
                .ok_or_else(|| format!("未找到 id={} 的素材", target_id)),
            None => {
                if let Some(found) = try_scan(false)? {
                    Ok(found)
                } else {
                    try_scan(true)?
                        .ok_or_else(|| format!("未找到 id={} 的素材", target_id))
                }
            }
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

fn normalize_path_for_overlap(raw: &Path) -> PathBuf {
    let resolved = if let Ok(canon) = fs::canonicalize(raw) {
        canon
    } else {
        let mut stack: Vec<std::ffi::OsString> = Vec::new();
        let mut anc = raw;
        let mut found_canon: Option<PathBuf> = None;
        while let Some(parent) = anc.parent() {
            if let Some(name) = anc.file_name() {
                stack.push(name.to_os_string());
            }
            if parent.exists() {
                if let Ok(canon) = fs::canonicalize(parent) {
                    let mut p = canon;
                    while let Some(seg) = stack.pop() {
                        p.push(seg);
                    }
                    found_canon = Some(p);
                    break;
                }
            }
            if parent.as_os_str().is_empty() {
                break;
            }
            anc = parent;
        }
        found_canon.unwrap_or_else(|| raw.to_path_buf())
    };

    let mut clean = PathBuf::new();
    for comp in resolved.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            Component::Normal(s) => {
                #[cfg(target_os = "windows")]
                {
                    clean.push(s.to_string_lossy().to_ascii_lowercase());
                }
                #[cfg(not(target_os = "windows"))]
                {
                    clean.push(s);
                }
            }
            other => {
                #[cfg(target_os = "windows")]
                {
                    let txt = other.as_os_str().to_string_lossy();
                    let normalized = if let Some(unc_rest) = txt.strip_prefix(r"\\?\UNC\") {
                        format!(r"\\{}", unc_rest)
                    } else if let Some(rest) = txt.strip_prefix(r"\\?\") {
                        rest.to_string()
                    } else {
                        txt.into_owned()
                    };
                    clean.push(normalized.to_ascii_lowercase());
                }
                #[cfg(not(target_os = "windows"))]
                {
                    clean.push(other.as_os_str());
                }
            }
        }
    }
    clean
}

fn opt_bool(args: &Value, key: &str, default: bool) -> Result<bool, String> {
    match args.get(key) {
        None => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("参数 '{}' 必须为布尔值 (true / false)", key)),
    }
}

fn opt_bool_optional(args: &Value, key: &str) -> Result<Option<bool>, String> {
    match args.get(key) {
        None => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("参数 '{}' 必须为布尔值 (true / false)", key)),
    }
}

fn opt_non_empty_str(args: &Value, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None => Ok(None),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Err(format!("参数 '{}' 不能为空字符串", key))
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
        Some(_) => Err(format!("参数 '{}' 必须为非空字符串", key)),
    }
}

fn req_non_empty_str(args: &Value, key: &str) -> Result<String, String> {
    match opt_non_empty_str(args, key)? {
        Some(s) => Ok(s),
        None => Err(format!("缺少 '{}' 参数", key)),
    }
}

fn opt_enum_str(args: &Value, key: &str, default: &str, allowed: &[&str]) -> Result<String, String> {
    match args.get(key) {
        None => Ok(default.to_string()),
        Some(Value::String(s)) => {
            if allowed.contains(&s.as_str()) {
                Ok(s.clone())
            } else {
                Err(format!(
                    "无效的 {} 参数: {}（仅支持 {}）",
                    key,
                    s,
                    allowed.join(" | ")
                ))
            }
        }
        Some(_) => Err(format!(
            "参数 '{}' 必须为字符串（仅支持 {}）",
            key,
            allowed.join(" | ")
        )),
    }
}

fn opt_non_empty_str_array(args: &Value, key: &str) -> Result<Option<Vec<String>>, String> {
    match args.get(key) {
        None => Ok(None),
        Some(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for (idx, elem) in arr.iter().enumerate() {
                let Some(s) = elem.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                    return Err(format!("参数 '{}[{}]' 必须为非空字符串", key, idx));
                };
                out.push(s.to_string());
            }
            Ok(Some(out))
        }
        Some(_) => Err(format!("参数 '{}' 必须为非空字符串数组", key)),
    }
}

fn opt_u64(args: &Value, key: &str, default: u64) -> Result<u64, String> {
    match args.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .ok_or_else(|| format!("参数 '{}' 必须为非负整数", key)),
    }
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    let na = normalize_path_for_overlap(a);
    let nb = normalize_path_for_overlap(b);
    na.starts_with(&nb) || nb.starts_with(&na)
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
            let dir_path = req_non_empty_str(&args, "dir_path")?;
            let recursive = opt_bool(&args, "recursive", false)?;
            let focus_file = opt_non_empty_str(&args, "focus_file")?;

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
            let project_id = opt_non_empty_str(&args, "project_id")?;
            let name_arg = opt_non_empty_str(&args, "name")?;
            let recursive = opt_bool(&args, "recursive", false)?;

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
            let dir_path_opt = opt_non_empty_str(&args, "dir_path")?;
            let recursive = opt_bool(&args, "recursive", false)?;
            let status_f = opt_enum_str(&args, "status", "all", &["all", "pending", "keep", "reject"])?;
            let type_f = opt_enum_str(&args, "media_type", "all", &["all", "image", "video"])?;
            let tag_f = opt_non_empty_str(&args, "tag")?;
            let offset = opt_u64(&args, "offset", 0)? as usize;
            let limit = opt_u64(&args, "limit", 60)?.clamp(1, 200) as usize;
            let dirs = resolve_active_dirs(dir_path_opt.as_deref()).await?;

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
            let query = req_non_empty_str(&args, "query")?;
            let dir_path_opt = opt_non_empty_str(&args, "dir_path")?;
            let recursive = opt_bool(&args, "recursive", false)?;
            let apply_ui = opt_bool(&args, "apply_to_ui", false)?;
            let dirs = resolve_active_dirs(dir_path_opt.as_deref()).await?;

            let (applied_to_ui, ui_error): (bool, Option<String>) = if apply_ui {
                match try_call_ui_bridge("set_ui_view", json!({ "search_query": query })).await {
                    Some(Ok(_)) => (true, None),
                    Some(Err(e)) => (false, Some(e)),
                    None => (false, Some("未检测到已打开的桌面窗口".to_string())),
                }
            } else {
                (false, None)
            };

            let dirs_clone = dirs.clone();
            let q_clone = query.clone();
            let matched = tokio::task::spawn_blocking(move || {
                // Scan & sync first so SQLite/FTS exists before searching a brand-new folder.
                let items = scan_folders_sync(&dirs_clone, recursive)?;
                let mut ids = std::collections::HashSet::new();
                for dp in &dirs_clone {
                    let found = db::search_fts(Path::new(dp), &q_clone)?;
                    ids.extend(found);
                }
                let hits: Vec<MediaItem> = items
                    .into_iter()
                    .filter(|i| {
                        ids.contains(&i.id)
                            || db::matches_media_query(
                                &i.base_name,
                                &i.tags.join(" "),
                                &i.description,
                                i.camera.as_deref(),
                                i.lens.as_deref(),
                                i.date_taken.as_deref(),
                                &q_clone,
                            )
                    })
                    .collect();
                Ok::<Vec<MediaItem>, String>(hits)
            })
            .await
            .map_err(|e| e.to_string())??;

            Ok(text_content(json!({
                "query": query,
                "applied_to_ui": applied_to_ui,
                "ui_error": ui_error,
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
            let dir = opt_enum_str(&args, "direction", "undo", &["undo", "redo"])?;
            let Some(res) = try_call_ui_bridge("undo_redo", json!({ "direction": dir })).await else {
                return Err("当前没有检测到已打开的 Image Select 桌面窗口。".to_string());
            };
            Ok(text_content(res?))
        }
        "get_media_details" => {
            let (jpg_path, raw_path, video_path) = if let Some(id) = opt_non_empty_str(&args, "id")? {
                let dir_path_opt = opt_non_empty_str(&args, "dir_path")?;
                let recursive_opt = opt_bool_optional(&args, "recursive")?;
                let dirs = resolve_active_dirs(dir_path_opt.as_deref()).await?;
                let found = lookup_item_by_id(dirs, &id, recursive_opt).await?;
                (found.jpg_path, found.raw_path, found.video_path)
            } else {
                (
                    opt_non_empty_str(&args, "jpg_path")?,
                    opt_non_empty_str(&args, "raw_path")?,
                    opt_non_empty_str(&args, "video_path")?,
                )
            };

            let (details, vid_probe) = tokio::task::spawn_blocking(move || -> Result<_, String> {
                let vid_probe = video_path
                    .as_ref()
                    .map(|vp| video_ai::probe_video_item(Path::new(vp)));
                let details = get_media_details_sync(
                    jpg_path.as_deref(),
                    raw_path.as_deref(),
                    video_path.as_deref(),
                )?;
                Ok((details, vid_probe))
            })
            .await
            .map_err(|e| e.to_string())??;

            Ok(text_content(json!({
                "details": details,
                "video_probe": vid_probe
            })))
        }
        "get_media_preview" => {
            let max_dim = opt_u64(&args, "max_dim", 768)?.clamp(256, 1536) as u32;
            let frame_count = opt_u64(&args, "frame_count", 4)?.clamp(2, 8) as usize;
            let mode_arg = opt_enum_str(&args, "media_type", "auto", &["auto", "image", "video"])?;

            let (resolved_type, jpg_path, raw_path, video_path, label_name) =
                if let Some(p_str) = opt_non_empty_str(&args, "path")? {
                    let ext = Path::new(&p_str)
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("");
                    let is_vid = mode_arg == "video"
                        || (mode_arg == "auto" && crate::is_ext_in(ext, VIDEO_EXTS));
                    let is_raw = crate::is_ext_in(ext, RAW_EXTS);
                    let is_img = crate::is_ext_in(ext, IMAGE_EXTS);
                    if is_vid {
                        ("video".to_string(), None, None, Some(p_str.clone()), p_str)
                    } else if is_raw && !is_img {
                        ("image".to_string(), None, Some(p_str.clone()), None, p_str)
                    } else {
                        ("image".to_string(), Some(p_str.clone()), None, None, p_str)
                    }
                } else if let Some(id) = opt_non_empty_str(&args, "id")? {
                    let dir_path_opt = opt_non_empty_str(&args, "dir_path")?;
                    let recursive_opt = opt_bool_optional(&args, "recursive")?;
                    let dirs = resolve_active_dirs(dir_path_opt.as_deref()).await?;
                    let found = lookup_item_by_id(dirs, &id, recursive_opt).await?;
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
        "find_media_matches" => {
            let dir = req_non_empty_str(&args, "dir_path")?;
            let recursive = opt_bool(&args, "recursive", false)?;
            let mode = opt_enum_str(&args, "mode", "exact", &["exact", "similar"])?;
            let reference = opt_non_empty_str(&args, "reference_id")?;
            if (mode == "similar") != reference.is_some() {
                return Err("相似检索必须指定 reference_id，精确查重请省略此参数".into());
            }
            let minimum = opt_u64(&args, "minimum", 90)?;
            if !(70..=100).contains(&minimum) {
                return Err("minimum 必须是 70 到 100 之间的整数".into());
            }
            let permit = crate::decode_semaphore().acquire_owned().await.map_err(|e| e.to_string())?;
            let report = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let items = scan_folders_sync(&[dir], recursive)?;
                if items.len() > 5000 {
                    return Err("单次 MCP 查找最多 5000 项，请缩小目录范围".into());
                }
                let targets: Vec<_> = items.into_iter().map(crate::matches::Target::from).collect();
                crate::matches::search(
                    &targets, reference.as_deref(), minimum as u8,
                    &std::sync::atomic::AtomicBool::new(false), &|_| {},
                )
            }).await.map_err(|e| e.to_string())??;
            Ok(text_content(json!(report)))
        }
        "analyze_sharpness" => {
            let arr = args
                .get("items")
                .and_then(|v| v.as_array())
                .ok_or_else(|| "缺少 items 数组".to_string())?;
            if arr.is_empty() {
                return Err("items 不能为空".to_string());
            }
            if arr.len() > MAX_SHARPNESS_BATCH {
                return Err(format!(
                    "items 数量超过单批上限 ({} > {})",
                    arr.len(),
                    MAX_SHARPNESS_BATCH
                ));
            }
            let mut targets = Vec::with_capacity(arr.len());
            for (idx, item_val) in arr.iter().enumerate() {
                let target: SharpnessTarget = serde_json::from_value(item_val.clone())
                    .map_err(|e| format!("items[{}] 格式无效: {}", idx, e))?;
                if target.id.trim().is_empty() {
                    return Err(format!("items[{}] 缺少有效 id", idx));
                }
                let has_path = target
                    .jpg_path
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                    || target
                        .raw_path
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty());
                if !has_path {
                    return Err(format!("items[{}] 至少需提供 jpg_path 或 raw_path", idx));
                }
                targets.push(target);
            }
            let mut scores = tokio::task::spawn_blocking(move || analyze_sharpness_batch_sync(&targets))
                .await
                .map_err(|e| e.to_string())??;
            scores.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
            Ok(text_content(json!({ "ranked_scores": scores })))
        }
        "update_media_cull" => {
            let sync_xmp = opt_bool(&args, "sync_xmp", true)?;
            let explicit_dir = opt_non_empty_str(&args, "dir_path")?;
            let recursive = opt_bool(&args, "recursive", false)?;
            let updates = args
                .get("updates")
                .and_then(|v| v.as_array())
                .cloned()
                .ok_or_else(|| "缺少 updates 数组".to_string())?;
            if updates.is_empty() {
                return Ok(text_content(json!({
                    "updated": 0,
                    "updated_ids": [],
                    "unknown_ids": [],
                    "skipped": []
                })));
            }

            let mut valid_updates = Vec::with_capacity(updates.len());
            let mut skipped_invalid = Vec::new();
            for (idx, upd) in updates.iter().enumerate() {
                match validate_and_normalize_cull_update(upd, idx) {
                    Ok(clean) => valid_updates.push(clean),
                    Err(reason) => skipped_invalid.push(json!({
                        "index": idx,
                        "id": upd.get("id").cloned().unwrap_or(Value::Null),
                        "reason": reason
                    })),
                }
            }
            if valid_updates.is_empty() {
                return Err(format!(
                    "所有更新项均无效: {}",
                    serde_json::to_string(&skipped_invalid).unwrap_or_default()
                ));
            }

            let requested_ids: Vec<String> = valid_updates
                .iter()
                .filter_map(|u| u.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
                .collect();

            // Try Live UI Bridge first when desktop app is running.
            // NEVER fall back to headless disk mutation on Some(Err(_)) from an active bridge!
            match try_call_ui_bridge(
                "update_items",
                json!({ "updates": valid_updates, "sync_xmp": sync_xmp }),
            )
            .await
            {
                Some(Ok(ui_res)) => {
                    let Some(matched) = ui_res.get("updated").and_then(|v| v.as_u64()) else {
                        return Err("桌面 UI 控制桥响应缺少有效的 updated 计数（已阻止回退到无头写入以防重复执行）".to_string());
                    };
                    let Some(updated_arr) = ui_res.get("updated_ids").and_then(|v| v.as_array()) else {
                        return Err("桌面 UI 控制桥响应缺少有效的 updated_ids 数组（已阻止回退到无头写入以防重复执行）".to_string());
                    };
                    let requested_set: HashSet<&str> =
                        requested_ids.iter().map(|s| s.as_str()).collect();
                    let mut matched_set: HashSet<String> = HashSet::with_capacity(updated_arr.len());
                    for entry in updated_arr {
                        let Some(s) = entry.as_str() else {
                            return Err("桌面 UI 控制桥响应包含非字符串 updated_ids 项（已阻止回退到无头写入以防重复执行）".to_string());
                        };
                        if !requested_set.contains(s) {
                            return Err("桌面 UI 控制桥响应包含未知 updated_ids 项（已阻止回退到无头写入以防重复执行）".to_string());
                        }
                        matched_set.insert(s.to_string());
                    }
                    if matched != matched_set.len() as u64 {
                        return Err(format!(
                            "桌面 UI 控制桥响应 updated ({}) 与 updated_ids 去重数量 ({}) 不一致（已阻止回退到无头写入以防重复执行）",
                            matched,
                            matched_set.len()
                        ));
                    }
                    if matched > 0 || explicit_dir.is_none() {
                        let unknown_ids = dedupe_unknown_ids(&requested_ids, &matched_set);
                        return Ok(text_content(json!({
                            "mode": "live_ui_with_undo",
                            "updated": matched,
                            "result": ui_res,
                            "unknown_ids": unknown_ids,
                            "skipped": skipped_invalid
                        })));
                    }
                    // matched == 0 and caller explicitly specified a different dir_path -> check headless dir below
                }
                Some(Err(bridge_err)) => {
                    return Err(format!(
                        "桌面 UI 控制桥更新失败（已阻止回退到无撤销磁盘写入以防状态冲突）: {}",
                        bridge_err
                    ));
                }
                None => {}
            }

            // Headless disk fallback (only when UI bridge is not running, or explicit other dir_path had 0 matches in UI)
            let dirs = resolve_active_dirs(explicit_dir.as_deref()).await?;
            let updates_for_task = valid_updates;
            let (updated_ids, unknown_ids) = tokio::task::spawn_blocking(move || -> Result<(Vec<String>, Vec<String>), String> {
                crate::with_sorted_root_locks(&dirs, || {
                    let scanned = scan_folders_sync(&dirs, recursive)?;
                    let mut by_id: HashMap<String, MediaItem> =
                        scanned.into_iter().map(|i| (i.id.clone(), i)).collect();
                    let mut updated_ids: Vec<String> = Vec::new();
                    let mut seen_updated: HashSet<String> = HashSet::new();
                    let mut unknown_ids: Vec<String> = Vec::new();
                    let mut seen_unknown: HashSet<String> = HashSet::new();

                    for upd in &updates_for_task {
                        let id = upd.get("id").and_then(|v| v.as_str()).unwrap_or("");
                        if let Some(item) = by_id.get_mut(id) {
                            apply_tag_and_field_update(item, upd);
                            if seen_updated.insert(item.id.clone()) {
                                updated_ids.push(item.id.clone());
                            }
                        } else if seen_unknown.insert(id.to_string()) {
                            unknown_ids.push(id.to_string());
                        }
                    }

                    let mut scoped_changes = Vec::with_capacity(updated_ids.len());
                    for id in &updated_ids {
                        if let Some(item) = by_id.get(id) {
                            scoped_changes.push(ScopedItemChange {
                                versions: crate::FileVersions::from(item),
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
                        save_item_changes_sync(None, &scoped_changes, sync_xmp)?;
                    }
                    Ok((updated_ids, unknown_ids))
                })
            })
            .await
            .map_err(|e| e.to_string())??;

            Ok(text_content(json!({
                "mode": "headless",
                "updated": updated_ids.len(),
                "updated_ids": updated_ids,
                "unknown_ids": unknown_ids,
                "skipped": skipped_invalid
            })))
        }
        "import_tag_scope" => {
            let p = args
                .get("path")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "缺少 path 参数".to_string())?
                .to_string();
            let res = tokio::task::spawn_blocking(move || video_ai::import_tag_scope_file(p))
                .await
                .map_err(|e| e.to_string())??;
            Ok(text_content(serde_json::to_value(res).unwrap_or(Value::Null)))
        }
        "extract_kept_files" => {
            // Strictly validate ALL arguments before resolving active dirs, calling bridge, scanning, or mkdir.
            let dir_path_opt = opt_non_empty_str(&args, "dir_path")?;
            let recursive = opt_bool(&args, "recursive", false)?;
            let target_dir = req_non_empty_str(&args, "target_dir")?;
            let mode = opt_enum_str(&args, "mode", "copy", &["copy", "move"])?;
            let raw_option = opt_enum_str(&args, "raw_option", "both", &["both", "jpg_only", "raw_only"])?;
            let folder_layout = opt_enum_str(
                &args,
                "folder_layout",
                "flat",
                &["flat", "by_type", "by_tag", "preserve_rel"],
            )?;
            let dry_run = opt_bool(&args, "dry_run", false)?;
            let explicit_ids = opt_non_empty_str_array(&args, "item_ids")?;

            let dirs = resolve_active_dirs(dir_path_opt.as_deref()).await?;

            if mode == "move" {
                let target_path = Path::new(&target_dir);
                for src_dir in &dirs {
                    if paths_overlap(target_path, Path::new(src_dir)) {
                        return Err(format!(
                            "mode='move' 禁止 target_dir ({}) 与源目录 ({}) 相同或存在嵌套重叠",
                            target_dir, src_dir
                        ));
                    }
                }
            }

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

            if mode == "move" {
                let target_path = Path::new(&target_dir);
                for item in &chosen {
                    if paths_overlap(target_path, Path::new(&item.dir_path))
                        || (!item.root_dir.is_empty() && paths_overlap(target_path, Path::new(&item.root_dir)))
                    {
                        return Err(format!(
                            "mode='move' 禁止 target_dir ({}) 与素材目录 ({}) 相同或存在嵌套重叠",
                            target_dir, item.dir_path
                        ));
                    }
                }
            }

            let mut filtered_items: Vec<MediaItem> = Vec::with_capacity(chosen.len());
            let mut would_extract_images = 0usize;
            let mut would_extract_raws = 0usize;
            let mut would_extract_videos = 0usize;
            let mut would_extract_xmps = 0usize;
            let mut skipped_by_raw_option = 0usize;
            let mut preview_items = Vec::new();

            for item in chosen {
                let has_jpg = item.jpg_path.is_some() && raw_option != "raw_only";
                let has_raw = item.raw_path.is_some() && raw_option != "jpg_only";
                let has_video = item.video_path.is_some();
                if !has_jpg && !has_raw && !has_video {
                    skipped_by_raw_option += 1;
                    continue;
                }
                if has_jpg {
                    would_extract_images += 1;
                }
                if has_raw {
                    would_extract_raws += 1;
                }
                if has_video {
                    would_extract_videos += 1;
                }
                let has_xmp = crate::xmp::item_sidecar(&item.id,
                    item.jpg_path.as_deref(),
                    item.raw_path.as_deref(),
                    item.video_path.as_deref(),
                )
                .is_some_and(|p| p.is_file());
                if has_xmp {
                    would_extract_xmps += crate::xmp_output_count(&folder_layout, has_jpg, has_raw);
                }
                if dry_run {
                    preview_items.push(json!({
                        "id": item.id,
                        "base_name": item.base_name,
                        "media_type": item.media_type,
                        "will_extract": {
                            "jpg": has_jpg,
                            "raw": has_raw,
                            "video": has_video,
                            "xmp": has_xmp
                        }
                    }));
                }
                filtered_items.push(item);
            }

            let extract_items: Vec<ExtractItem> = filtered_items
                .into_iter()
                .map(|i| ExtractItem {
                    versions: crate::FileVersions::from(&i),
                    id: i.id,
                    root_dir: i.root_dir,
                    canonical_root: i.canonical_root,
                    dir_path: i.dir_path,
                    jpg_path: i.jpg_path,
                    raw_path: i.raw_path,
                    video_path: i.video_path,
                    tags: i.tags,
                })
                .collect();

            // Shared no-write output dir validation (checks derived subdirs & reparse points/escapes).
            crate::validate_extract_options(
                &extract_items,
                &root_dir_first,
                &target_dir,
                &mode,
                &raw_option,
                &folder_layout,
            )?;

            if dry_run {
                return Ok(text_content(json!({
                    "dry_run": true,
                    "would_extract_groups": extract_items.len(),
                    "would_extract_images": would_extract_images,
                    "would_extract_raws": would_extract_raws,
                    "would_extract_videos": would_extract_videos,
                    "would_extract_xmps": would_extract_xmps,
                    "skipped_by_raw_option": skipped_by_raw_option,
                    "target_dir": target_dir,
                    "mode": mode,
                    "raw_option": raw_option,
                    "folder_layout": folder_layout,
                    "items": preview_items
                })));
            }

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

            // A sidecar intentionally left unchanged must not undo a DB-only reset.
            let sidecar = shoot.join("DSC001.xmp");
            let original = fs::read(&sidecar).unwrap();
            let update = |changes: Value, sync| dispatch_tool("update_media_cull", json!({
                "dir_path": shoot, "sync_xmp": sync, "updates": changes
            }));
            update(json!([{"id":best_id, "status":"pending", "rating":0, "tags":[]}]), false)
                .await.unwrap();
            let scan = || scan_folders_sync(&[shoot.to_string_lossy().into_owned()], false).unwrap();
            let rows = scan();
            let cleared = rows.iter().find(|i| i.id == best_id).unwrap();
            assert_eq!(cleared.status, "pending");
            assert_eq!(cleared.rating, 0);
            assert!(cleared.tags.is_empty());
            assert_eq!(fs::read(&sidecar).unwrap(), original);

            // A video with the same basename must neither inherit nor replace photo labels.
            fs::write(shoot.join("DSC001.MP4"), b"metadata-only test clip").unwrap();
            let video = scan().into_iter().find(|i| i.video_path.is_some()).unwrap();
            assert_eq!(video.status, "pending");
            update(json!([{"id":video.id, "status":"reject","rating":1}]), true).await.unwrap();
            let named = shoot.join("DSC001.MP4.xmp");
            assert!(named.is_file());
            assert_eq!(fs::read(&sidecar).unwrap(), original);
            let paths = crate::collect_item_trash_paths(&crate::TrashTarget {
                versions: crate::FileVersions::from(&video),
                id: video.id, root_dir: video.root_dir, canonical_root: video.canonical_root, dir_path: video.dir_path,
                jpg_path: None, raw_path: None, video_path: video.video_path,
            }).unwrap();
            assert!(paths.contains(&named));
            assert!(!paths.contains(&sidecar));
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

    #[test]
    fn test_mcp_jsonrpc_validation_and_safety_guards() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            // RS-MEDIA-11: non-object JSON, missing jsonrpc:"2.0", empty batch, batch, invalid tools/call params -> -32600 / -32602
            let scalar = handle_jsonrpc_line("123").await.unwrap();
            assert_eq!(scalar["error"]["code"], -32600);

            let bad_ver = handle_jsonrpc_line(r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#).await.unwrap();
            assert_eq!(bad_ver["error"]["code"], -32600);

            let empty_batch = handle_jsonrpc_line("[]").await.unwrap();
            assert_eq!(empty_batch["error"]["code"], -32600);

            let batch = handle_jsonrpc_line(
                r#"[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/initialized"},{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"no_such_tool"}}]"#,
            )
            .await
            .unwrap();
            let arr = batch.as_array().unwrap();
            assert_eq!(arr.len(), 2);
            assert_eq!(arr[0]["id"], 1);
            assert_eq!(arr[1]["id"], 2);
            assert_eq!(arr[1]["error"]["code"], -32602);

            let bad_args = handle_jsonrpc_line(
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"scan_media","arguments":"not_an_object"}}"#,
            )
            .await
            .unwrap();
            assert_eq!(bad_args["error"]["code"], -32602);
        });
    }

    #[test]
    fn test_mcp_update_cull_no_fallback_on_bridge_err_and_extract_validation() {
        let _guard = DATA_DIR_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join(format!("image_select_mcp_guard_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let shoot = tmp.join("shoot");
        let data_dir = tmp.join("appdata");
        fs::create_dir_all(&shoot).unwrap();
        fs::create_dir_all(&data_dir).unwrap();
        std::env::set_var("IMAGE_SELECT_DATA_DIR", &data_dir);

        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(64, 64, image::Rgb([100, 120, 140])));
        img.save(shoot.join("IMG_1.JPG")).unwrap();

        // Mock bridge that returns 504 Gateway Timeout + checks forwarded sync_xmp
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        fs::write(
            data_dir.join(BRIDGE_FILENAME),
            serde_json::to_string(&BridgeInfo {
                port,
                token: "tok".into(),
                pid: std::process::id(),
            })
            .unwrap(),
        )
        .unwrap();
        let srv_pid = std::process::id();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let n = std::io::Read::read(&mut stream, &mut buf).unwrap_or(0);
                let req_txt = String::from_utf8_lossy(&buf[..n]).to_string();
                let body = json!({
                    "ok": false,
                    "pid": srv_pid,
                    "error": "Desktop UI did not respond within 15s"
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 504 Gateway Timeout\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
                req_txt
            } else {
                String::new()
            }
        });

        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            // RS-MEDIA-8: update_media_cull MUST NOT fall back to headless disk mutation on 504 from active bridge
            let upd_req = json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": {
                    "name": "update_media_cull",
                    "arguments": {
                        "dir_path": shoot.to_string_lossy(),
                        "sync_xmp": false,
                        "updates": [{ "id": "any", "status": "keep", "color_label": "red" }]
                    }
                }
            })
            .to_string();
            let resp = handle_jsonrpc_line(&upd_req).await.unwrap();
            assert_eq!(resp["result"]["isError"], true);
            assert!(!shoot.join("IMG_1.xmp").exists());

            // RS-MEDIA-9: invalid raw_option & self/nested move rejected
            let bad_opt = dispatch_tool(
                "extract_kept_files",
                json!({
                    "dir_path": shoot.to_string_lossy(),
                    "target_dir": tmp.join("out").to_string_lossy(),
                    "raw_option": "raw-only"
                }),
            )
            .await;
            assert!(bad_opt.is_err());

            let overlap_move = dispatch_tool(
                "extract_kept_files",
                json!({
                    "dir_path": shoot.to_string_lossy(),
                    "target_dir": shoot.join("sub").to_string_lossy(),
                    "mode": "move"
                }),
            )
            .await;
            assert!(overlap_move.is_err());

            // RS-MEDIA-9: dry_run under raw_only excludes JPG-only item and counts accurately
            let scan = dispatch_tool(
                "scan_media",
                json!({ "dir_path": shoot.to_string_lossy() }),
            )
            .await
            .unwrap();
            let scan_val: Value = serde_json::from_str(scan[0]["text"].as_str().unwrap()).unwrap();
            let real_id = scan_val["items"][0]["id"].as_str().unwrap().to_string();

            let dry = dispatch_tool(
                "extract_kept_files",
                json!({
                    "dir_path": shoot.to_string_lossy(),
                    "target_dir": tmp.join("out").to_string_lossy(),
                    "raw_option": "raw_only",
                    "item_ids": [real_id],
                    "dry_run": true
                }),
            )
            .await
            .unwrap();
            let dry_val: Value = serde_json::from_str(dry[0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(dry_val["would_extract_groups"], 0);
            assert_eq!(dry_val["skipped_by_raw_option"], 1);
            assert_eq!(dry_val["would_extract_images"], 0);
            assert_eq!(dry_val["would_extract_raws"], 0);

            // RS-MEDIA-8: read_http_request rejects bad Content-Length and Transfer-Encoding
            let bad_srv = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let bad_addr = bad_srv.local_addr().unwrap();
            let client_task = tokio::spawn(async move {
                use tokio::io::AsyncWriteExt;
                let mut s = tokio::net::TcpStream::connect(bad_addr).await.unwrap();
                let _ = s.write_all(b"POST /bridge/command HTTP/1.1\r\nContent-Length: abc\r\n\r\n{}").await;
                let _ = s.shutdown().await;
            });
            let (mut srv_stream, _) = bad_srv.accept().await.unwrap();
            assert!(read_http_request(&mut srv_stream).await.is_err());
            let _ = client_task.await;
        });

        // RS-MEDIA-8: cleanup_bridge_file ignores file owned by another PID when expected_port is None
        let bridge_path = data_dir.join(BRIDGE_FILENAME);
        fs::write(
            &bridge_path,
            serde_json::to_string(&BridgeInfo { port: 12345, token: "t".into(), pid: std::process::id() + 99999 }).unwrap(),
        )
        .unwrap();
        cleanup_bridge_file(None);
        assert!(bridge_path.exists());

        let req_seen = handle.join().unwrap();
        assert!(req_seen.contains("\"sync_xmp\":false"));

        std::env::remove_var("IMAGE_SELECT_DATA_DIR");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn b6_b10_b15_concurrent_updates_bridge_drop_and_stream_limits() {
        let _guard = DATA_DIR_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join(format!("image_select_mcp_b6_10_15_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let shoot = tmp.join("shoot");
        let data_dir = tmp.join("appdata");
        fs::create_dir_all(&shoot).unwrap();
        fs::create_dir_all(&data_dir).unwrap();
        std::env::set_var("IMAGE_SELECT_DATA_DIR", &data_dir);

        let img = image::RgbImage::from_pixel(32, 32, image::Rgb([90, 100, 110]));
        img.save(shoot.join("SHOT.JPG")).unwrap();

        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async {
            // B6: two concurrent independent NDJSON updates to the same ID (rating=5 vs add_tags=["海边"])
            // must BOTH survive after root serialization.
            let scan = dispatch_tool("scan_media", json!({"dir_path": shoot})).await.unwrap();
            let scan_val: Value = serde_json::from_str(scan[0]["text"].as_str().unwrap()).unwrap();
            let item_id = scan_val["items"][0]["id"].as_str().unwrap().to_string();

            let shoot_a = shoot.clone();
            let shoot_b = shoot.clone();
            let id_a = item_id.clone();
            let id_b = item_id.clone();
            let t1 = tokio::spawn(async move {
                dispatch_tool(
                    "update_media_cull",
                    json!({"dir_path": shoot_a, "sync_xmp": true, "updates": [{"id": id_a, "rating": 5}]}),
                )
                .await
                .unwrap()
            });
            let t2 = tokio::spawn(async move {
                dispatch_tool(
                    "update_media_cull",
                    json!({"dir_path": shoot_b, "sync_xmp": true, "updates": [{"id": id_b, "add_tags": ["海边"]}]}),
                )
                .await
                .unwrap()
            });
            let _ = tokio::join!(t1, t2);
            let rescan = dispatch_tool("scan_media", json!({"dir_path": shoot})).await.unwrap();
            let rescan_val: Value = serde_json::from_str(rescan[0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(rescan_val["items"][0]["rating"], 5);
            assert_eq!(rescan_val["items"][0]["tags"], json!(["海边"]));
            let xmp_txt = fs::read_to_string(shoot.join("SHOT.xmp")).unwrap();
            assert!(xmp_txt.contains("xmp:Rating=\"5\""));
            assert!(xmp_txt.contains("海边"));

            // Helper to read a full HTTP POST request using Content-Length.
            fn read_http_req_full(stream: &mut std::net::TcpStream) -> Vec<u8> {
                use std::io::Read;
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                let hdr_end = loop {
                    let n = stream.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        return buf;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                let hdrs = String::from_utf8_lossy(&buf[..hdr_end]);
                let cl = hdrs
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                while buf.len() < hdr_end + cl {
                    let n = stream.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                buf
            }

            let assert_db_and_xmp_untouched = || {
                let db_map = crate::db::load_saved_map(&shoot).unwrap();
                let rec = db_map.get(&item_id).expect("item must remain in DB");
                assert_eq!(rec.rating, 5);
                assert_eq!(rec.tags, vec!["海边".to_string()]);
                let xmp_after = fs::read_to_string(shoot.join("SHOT.xmp")).unwrap();
                assert!(xmp_after.contains("xmp:Rating=\"5\""));
                assert!(!xmp_after.contains("SHOULD_NOT_WRITE"));
            };

            // B10: mock bridge reads full POST and returns bad/ambiguous responses -> MUST return isError
            // and MUST NOT replay headless write onto DB or XMP.
            let my_pid = std::process::id();
            let b10_cases: Vec<Option<String>> = vec![
                None, // TCP drop with no headers
                Some("HTTP/1.1 404 Not Found\r\nContent-Type: text/html\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot found".to_string()),
                Some("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}".to_string()),
                Some({
                    let body = json!({"ok": true, "pid": my_pid, "payload": {"updated": "bad", "updated_ids": []}}).to_string();
                    format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body)
                }),
                Some({
                    let body = json!({"ok": true, "pid": my_pid, "payload": {"updated": 0, "updated_ids": [item_id]}}).to_string();
                    format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body)
                }),
                Some({
                    let body = json!({"ok": true, "pid": my_pid, "payload": {"updated": 1, "updated_ids": ["foreign_id"]}}).to_string();
                    format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body)
                }),
                Some("HTTP/1.1 307 Temporary Redirect\r\nLocation: http://127.0.0.1:9/redirected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()),
            ];
            for (ci, raw_resp) in b10_cases.into_iter().enumerate() {
                let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                let port = listener.local_addr().unwrap().port();
                fs::write(
                    data_dir.join(BRIDGE_FILENAME),
                    serde_json::to_string(&BridgeInfo {
                        port,
                        token: "tok".into(),
                        pid: my_pid,
                    })
                    .unwrap(),
                )
                .unwrap();
                let srv = std::thread::spawn(move || {
                    if let Ok((mut stream, _)) = listener.accept() {
                        let req = read_http_req_full(&mut stream);
                        let req_txt = String::from_utf8_lossy(&req);
                        assert!(req_txt.contains("SHOULD_NOT_WRITE"), "case {ci} must receive full POST body");
                        if let Some(resp) = raw_resp {
                            let _ = stream.write_all(resp.as_bytes());
                            let _ = stream.flush();
                        }
                        drop(stream);
                    }
                });
                let resp = handle_jsonrpc_line(
                    &json!({
                        "jsonrpc": "2.0",
                        "id": 99 + ci,
                        "method": "tools/call",
                        "params": {
                            "name": "update_media_cull",
                            "arguments": {
                                "dir_path": shoot,
                                "sync_xmp": true,
                                "updates": [{"id": item_id, "rating": 1, "tags": ["SHOULD_NOT_WRITE"]}]
                            }
                        }
                    })
                    .to_string(),
                )
                .await
                .unwrap();
                srv.join().unwrap();
                assert_eq!(resp["result"]["isError"], true, "case {ci} resp={resp}");
                assert_db_and_xmp_untouched();
                let _ = fs::remove_file(data_dir.join(BRIDGE_FILENAME));
            }

            // B15: bounded line length (confirmed overlong NDJSON + valid follow-up), UTF-8 multi-byte split,
            // overlong LSP header, whitespace-prefixed overlong Content-Length, missing Content-Length, and concurrency cap.
            let limits = McpLimits {
                max_body_bytes: 256,
                max_line_bytes: 64,
                max_discard_bytes: 128,
                max_header_bytes: 80,
                max_header_line_bytes: 48,
                max_header_count: 8,
                max_in_flight: 2,
            };
            let (in_client, in_server) = tokio::io::duplex(256);
            let (out_server, mut out_client) = tokio::io::duplex(4096);
            let active = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let peak = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let active_c = active.clone();
            let peak_c = peak.clone();

            let srv_task = tokio::spawn(serve_mcp_stream(in_server, out_server, limits, move |line| {
                let a = active_c.clone();
                let p = peak_c.clone();
                async move {
                    let cur = a.fetch_add(1, Ordering::SeqCst) + 1;
                    p.fetch_max(cur, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    a.fetch_sub(1, Ordering::SeqCst);
                    let v: Value = serde_json::from_str(&line).ok()?;
                    Some(json!({"echo": v["id"], "msg": v["msg"]}))
                }
            }));

            let mut writer = in_client;
            // Confirmed overlong NDJSON line followed by newline (within max_discard_bytes) -> error, then valid lines work.
            writer.write_all(b"{\"pad\":\"").await.unwrap();
            writer.write_all(&[b'x'; 90]).await.unwrap();
            writer.write_all(b"\"}\n").await.unwrap();
            // Multi-byte UTF-8 line split across writes
            let utf8_line = "{\"id\":1,\"msg\":\"海边日落\"}\n".as_bytes();
            writer.write_all(&utf8_line[..15]).await.unwrap();
            writer.flush().await.unwrap();
            tokio::time::sleep(Duration::from_millis(5)).await;
            writer.write_all(&utf8_line[15..]).await.unwrap();
            for id in 2..=6 {
                writer.write_all(format!("{{\"id\":{id},\"msg\":\"ok\"}}\n").as_bytes()).await.unwrap();
            }
            drop(writer);
            srv_task.await.unwrap();

            let mut out_bytes = Vec::new();
            tokio::io::AsyncReadExt::read_to_end(&mut out_client, &mut out_bytes).await.unwrap();
            let out_txt = String::from_utf8(out_bytes).unwrap();
            assert!(out_txt.contains("-32600"), "expected line-limit error: {out_txt}");
            assert!(out_txt.contains("海边日落"), "expected UTF-8 echo: {out_txt}");
            assert!(peak.load(Ordering::SeqCst) <= 2, "concurrency exceeded cap: {}", peak.load(Ordering::SeqCst));

            // B15 termination cases: handler dispatch count MUST remain 0 for every malformed framing stream.
            let bad_streams: Vec<Vec<u8>> = vec![
                // 1) Overlong LSP header
                [b"Content-Length: 10\r\nX-Pad: ".as_slice(), &[b'a'; 100], b"\r\n\r\n{\"id\":999}"].concat(),
                // 2) >=32 leading spaces before Content-Length exceeding max_first_line
                [vec![b' '; 48].as_slice(), b"Content-Length: 12\r\n\r\n{\"id\":999}\n"].concat(),
                // 3) Content-Type header block missing Content-Length
                b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{\"id\":999}\n".to_vec(),
            ];
            for (si, payload) in bad_streams.into_iter().enumerate() {
                let (mut b_in, b_srv) = tokio::io::duplex(256);
                let (b_out_s, mut b_out_c) = tokio::io::duplex(1024);
                let dispatched = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                let disp_c = dispatched.clone();
                let b_task = tokio::spawn(serve_mcp_stream(b_srv, b_out_s, limits, move |_| {
                    disp_c.fetch_add(1, Ordering::SeqCst);
                    async move { None }
                }));
                b_in.write_all(&payload).await.unwrap();
                drop(b_in);
                b_task.await.unwrap();
                let mut hbuf = Vec::new();
                tokio::io::AsyncReadExt::read_to_end(&mut b_out_c, &mut hbuf).await.unwrap();
                let htxt = String::from_utf8(hbuf).unwrap();
                assert!(htxt.contains("-32600"), "stream {si} expected -32600 error: {htxt}");
                assert_eq!(dispatched.load(Ordering::SeqCst), 0, "stream {si} must not dispatch handler");
            }

            // B13: search_media matches EXIF+text ("Sony 黄金时刻") and CJK infix ("去海边" for "海边").
            let b13_dir = tmp.join("b13_shoot");
            fs::create_dir_all(&b13_dir).unwrap();
            let b13_a = b13_dir.join("A.JPG");
            let b13_b = b13_dir.join("B.JPG");
            fs::write(&b13_a, b"a").unwrap();
            fs::write(&b13_b, b"b").unwrap();
            let b13_scanned = scan_folders_sync(&[b13_dir.to_string_lossy().to_string()], false).unwrap();
            let item_a = b13_scanned.iter().find(|i| i.base_name.eq_ignore_ascii_case("A")).unwrap().clone();
            let item_b = b13_scanned.iter().find(|i| i.base_name.eq_ignore_ascii_case("B")).unwrap().clone();
            let id_a = item_a.id.clone();
            let id_b = item_b.id.clone();
            crate::db::save_changes(
                &b13_dir,
                &[
                    crate::db::ItemChange {
                        id: id_a.clone(),
                        dir_path: b13_dir.to_string_lossy().to_string(),
                        base_name: item_a.base_name.clone(),
                        media_type: "image".into(),
                        jpg_path: Some(b13_a.to_string_lossy().to_string()),
                        raw_path: None,
                        video_path: None,
                        status: "keep".into(),
                        rating: 4,
                        color_label: String::new(),
                        tags: vec!["海边".into()],
                        description: "黄金时刻".into(),
                        camera: None,
                        lens: None,
                        focal_length: None,
                        date_taken: None,
                        modified_ms: item_a.modified_ms,
                        exif_checked: false,
                        rotation: 0,
                        flip_h: false,
                        flip_v: false,
                    },
                    crate::db::ItemChange {
                        id: id_b.clone(),
                        dir_path: b13_dir.to_string_lossy().to_string(),
                        base_name: item_b.base_name.clone(),
                        media_type: "image".into(),
                        jpg_path: Some(b13_b.to_string_lossy().to_string()),
                        raw_path: None,
                        video_path: None,
                        status: "pending".into(),
                        rating: 0,
                        color_label: String::new(),
                        tags: vec!["去海边".into()],
                        description: "日落".into(),
                        camera: None,
                        lens: None,
                        focal_length: None,
                        date_taken: None,
                        modified_ms: item_b.modified_ms,
                        exif_checked: false,
                        rotation: 0,
                        flip_h: false,
                        flip_v: false,
                    },
                ],
            )
            .unwrap();
            crate::db::update_exif_cache(
                &b13_dir,
                &[crate::db::ExifCacheUpdate {
                    id: id_a.clone(),
                    source_key: item_a.source_key.clone(),
                    camera: Some("Sony A7M4".into()),
                    lens: Some("35mm".into()),
                    focal_length: None,
                    date_taken: Some("2026:12:21 10:00:00".into()),
                }],
            )
            .unwrap();
            let sm_exif = dispatch_tool("search_media", json!({ "dir_path": b13_dir, "query": "Sony 黄金时刻" })).await.unwrap();
            let sm_exif_val: Value = serde_json::from_str(sm_exif[0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(sm_exif_val["total"], 1, "sm_exif={sm_exif_val}");
            assert_eq!(sm_exif_val["items"][0]["id"], id_a);
            let sm_infix = dispatch_tool("search_media", json!({ "dir_path": b13_dir, "query": "海边" })).await.unwrap();
            let sm_infix_val: Value = serde_json::from_str(sm_infix[0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(sm_infix_val["total"], 2, "sm_infix={sm_infix_val}");

            // B12 (live UI bridge wrapper): duplicate missing IDs must be deduplicated in order.
            let b12_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let b12_port = b12_listener.local_addr().unwrap().port();
            let b12_pid = std::process::id();
            fs::write(
                data_dir.join(BRIDGE_FILENAME),
                serde_json::to_string(&BridgeInfo {
                    port: b12_port,
                    token: "tok".into(),
                    pid: b12_pid,
                })
                .unwrap(),
            )
            .unwrap();
            let id_ret = item_id.clone();
            let b12_srv = std::thread::spawn(move || {
                if let Ok((mut stream, _)) = b12_listener.accept() {
                    let _ = read_http_req_full(&mut stream);
                    let body = json!({
                        "ok": true,
                        "pid": b12_pid,
                        "payload": { "updated": 1, "updated_ids": [id_ret] }
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(), body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                }
            });
            let bridge_out = dispatch_tool(
                "update_media_cull",
                json!({
                    "dir_path": shoot,
                    "sync_xmp": false,
                    "updates": [
                        {"id": item_id, "rating": 5},
                        {"id": "missing_1", "rating": 1},
                        {"id": "missing_2", "rating": 2},
                        {"id": "missing_1", "status": "keep"}
                    ]
                }),
            )
            .await
            .unwrap();
            b12_srv.join().unwrap();
            let bridge_val: Value = serde_json::from_str(bridge_out[0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(bridge_val["mode"], "live_ui_with_undo");
            assert_eq!(bridge_val["updated"], 1);
            assert_eq!(bridge_val["unknown_ids"], json!(["missing_1", "missing_2"]));
            let _ = fs::remove_file(data_dir.join(BRIDGE_FILENAME));
        });

        std::env::remove_var("IMAGE_SELECT_DATA_DIR");
        let _ = fs::remove_dir_all(&tmp);
    }
}
