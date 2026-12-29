//! Local NVIDIA App MCP client (`http://127.0.0.1:13508/mcp`) for Instant Replay control.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Mutex;
use std::time::Duration;

const MCP_ADDR: [u8; 4] = [127, 0, 0, 1];
const MCP_PORT: u16 = 13508;
const MCP_TIMEOUT: Duration = Duration::from_millis(1500);
const MCP_DELETE_TIMEOUT: Duration = Duration::from_millis(500);
const RETRY_503_DELAY: Duration = Duration::from_millis(250);
const MAX_RESPONSE_BYTES: usize = 256 * 1024;

const INIT_BODY: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"sim-display","version":"1.0"}}}"#;
const INITIALIZED_BODY: &str = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
const STATUS_BODY: &str = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"nvapp_overlay_get_status","arguments":{}}}"#;
const ENABLE_BODY: &str = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"nvapp_overlay_capture","arguments":{"action":"toggle_instant_replay","enable":true}}}"#;
const DISABLE_BODY: &str = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"nvapp_overlay_capture","arguments":{"action":"toggle_instant_replay","enable":false}}}"#;

static CACHED_SESSION: Mutex<Option<String>> = Mutex::new(None);

struct HttpReply {
    status: u16,
    session_id: Option<String>,
    body: String,
}

enum CallError {
    SessionExpired(u16),
    Other(anyhow::Error),
}

struct ParsedHeaders {
    head_len: usize,
    header_end: usize,
    status: u16,
    content_length: Option<usize>,
    is_chunked: bool,
}

fn send_mcp(
    method: &str,
    body: &str,
    session_id: Option<&str>,
    timeout: Duration,
    empty_202_ok: bool,
) -> Result<HttpReply> {
    let addr = SocketAddr::from((MCP_ADDR, MCP_PORT));
    let mut stream = TcpStream::connect_timeout(&addr, timeout).context(
        "could not connect to NVIDIA App (enable \"Allow AI agents to control the NVIDIA App\" in NVIDIA App settings)",
    )?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let content_type = if body.is_empty() {
        ""
    } else {
        "Content-Type: application/json\r\n"
    };
    let mut req = format!(
        "{method} /mcp HTTP/1.1\r\nHost: 127.0.0.1:{MCP_PORT}\r\nAccept: application/json, text/event-stream\r\n{content_type}Content-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(sid) = session_id {
        req.push_str("Mcp-Session-Id: ");
        req.push_str(sid);
        req.push_str("\r\n");
    }
    req.push_str("\r\n");
    req.push_str(body);

    stream
        .write_all(req.as_bytes())
        .context("failed to send request to NVIDIA App")?;

    let mut raw = Vec::with_capacity(1024);
    let mut buf = [0u8; 4096];
    let mut parsed_headers: Option<ParsedHeaders> = None;
    loop {
        let n = stream
            .read(&mut buf)
            .context("failed to read response from NVIDIA App")?;
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
        if raw.len() > MAX_RESPONSE_BYTES {
            bail!("NVIDIA App response exceeded size limit");
        }
        if parsed_headers.is_none() {
            parsed_headers = parse_header_meta(&raw);
        }
        if parsed_headers
            .as_ref()
            .is_some_and(|meta| is_body_complete(meta, &raw[meta.header_end..], empty_202_ok))
        {
            break;
        }
    }
    parse_http_reply(&raw)
}

fn post_mcp(body: &str, session_id: Option<&str>, empty_202_ok: bool) -> Result<HttpReply> {
    let reply = send_mcp("POST", body, session_id, MCP_TIMEOUT, empty_202_ok)?;
    if reply.status == 503 {
        std::thread::sleep(RETRY_503_DELAY);
        return send_mcp("POST", body, session_id, MCP_TIMEOUT, empty_202_ok);
    }
    Ok(reply)
}

fn close_session_best_effort(sid: &str) {
    let _ = send_mcp("DELETE", "", Some(sid), MCP_DELETE_TIMEOUT, true);
}

fn find_header_end(raw: &[u8]) -> Option<(usize, usize)> {
    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
        return Some((pos, pos + 4));
    }
    raw.windows(2)
        .position(|w| w == b"\n\n")
        .map(|pos| (pos, pos + 2))
}

fn parse_status_code(head: &str) -> Option<u16> {
    head.lines()
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
}

fn parse_header_meta(raw: &[u8]) -> Option<ParsedHeaders> {
    let (head_len, header_end) = find_header_end(raw)?;
    let head = std::str::from_utf8(&raw[..head_len]).ok()?;
    let status = parse_status_code(head)?;
    let content_length =
        extract_header_ci(head, "content-length").and_then(|v| v.parse::<usize>().ok());
    let is_chunked = extract_header_ci(head, "transfer-encoding")
        .is_some_and(|v| contains_ascii_ci(v, "chunked"));
    Some(ParsedHeaders {
        head_len,
        header_end,
        status,
        content_length,
        is_chunked,
    })
}

fn is_body_complete(meta: &ParsedHeaders, body: &[u8], empty_202_ok: bool) -> bool {
    if matches!(meta.status, 204 | 304) {
        return true;
    }
    if let Some(len) = meta.content_length {
        return body.len() >= len;
    }
    if meta.is_chunked {
        return body == b"0\r\n\r\n" || body.ends_with(b"\r\n0\r\n\r\n");
    }
    empty_202_ok && meta.status == 202
}

fn parse_http_reply(raw: &[u8]) -> Result<HttpReply> {
    let meta =
        parse_header_meta(raw).ok_or_else(|| anyhow!("invalid HTTP response from NVIDIA App"))?;
    let head = String::from_utf8_lossy(&raw[..meta.head_len]);
    let session_id = extract_header_ci(&head, "mcp-session-id").map(ToOwned::to_owned);
    let body_bytes = &raw[meta.header_end..];
    let body_slice = match meta.content_length {
        Some(len) => &body_bytes[..body_bytes.len().min(len)],
        None => body_bytes,
    };
    let body = if meta.is_chunked {
        decode_chunked(body_slice)
    } else {
        String::from_utf8_lossy(body_slice).into_owned()
    };
    Ok(HttpReply {
        status: meta.status,
        session_id,
        body,
    })
}

fn extract_header_ci<'a>(headers: &'a str, name: &str) -> Option<&'a str> {
    for line in headers.lines().skip(1) {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        if k.trim().eq_ignore_ascii_case(name) {
            return Some(v.trim());
        }
    }
    None
}

fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

fn decode_chunked(bytes: &[u8]) -> String {
    let mut pos = 0usize;
    let mut out = Vec::new();
    while pos < bytes.len() {
        let line_end = bytes[pos..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|off| pos + off)
            .unwrap_or(bytes.len());
        let size_line = String::from_utf8_lossy(&bytes[pos..line_end]);
        let size_hex = size_line.split(';').next().unwrap_or_default().trim();
        let Ok(chunk_len) = usize::from_str_radix(size_hex, 16) else {
            break;
        };
        pos = (line_end + 1).min(bytes.len());
        if chunk_len == 0 {
            break;
        }
        let end = pos.saturating_add(chunk_len).min(bytes.len());
        out.extend_from_slice(&bytes[pos..end]);
        pos = end;
        if pos < bytes.len() && bytes[pos] == b'\r' {
            pos += 1;
        }
        if pos < bytes.len() && bytes[pos] == b'\n' {
            pos += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn extract_json_rpc_payload(body: &str) -> Result<Value> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        bail!("empty response from NVIDIA App");
    }
    if trimmed.starts_with('{') {
        return serde_json::from_str(trimmed).context("invalid JSON response from NVIDIA App");
    }
    let mut fallback: Option<Value> = None;
    for line in trimmed.lines() {
        let Some(rest) = line.strip_prefix("data:") else {
            continue;
        };
        let data = rest.trim();
        if !data.starts_with('{') {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(data) {
            if val.get("result").is_some() || val.get("error").is_some() {
                return Ok(val);
            }
            fallback = Some(val);
        }
    }
    fallback.ok_or_else(|| anyhow!("unexpected response format from NVIDIA App"))
}

fn check_rpc_ok(val: &Value) -> Result<&Value> {
    if let Some(err) = val.get("error") {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown MCP error");
        bail!("NVIDIA App error: {msg}");
    }
    let result = val
        .get("result")
        .ok_or_else(|| anyhow!("missing result in NVIDIA App response"))?;
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        let msg = result
            .get("content")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|item| item.get("text"))
            .and_then(Value::as_str)
            .unwrap_or("tool call failed");
        bail!("NVIDIA App error: {msg}");
    }
    Ok(result)
}

fn extract_instant_replay_enabled(val: &Value) -> Result<bool> {
    let result = check_rpc_ok(val)?;
    if let Some(flag) = result
        .get("structuredContent")
        .and_then(|sc| sc.get("instantReplayEnabled"))
        .and_then(Value::as_bool)
    {
        return Ok(flag);
    }
    if let Some(text) = result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
    {
        if let Some(flag) = serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|inner| inner.get("instantReplayEnabled").and_then(Value::as_bool))
        {
            return Ok(flag);
        }
    }
    bail!("NVIDIA App status response did not contain instantReplayEnabled")
}

fn open_session() -> Result<Option<String>> {
    let init = post_mcp(INIT_BODY, None, false)?;
    if init.status >= 400 {
        bail!("NVIDIA App returned HTTP {} during initialize", init.status);
    }
    let sid = init.session_id;
    if let Err(err) =
        extract_json_rpc_payload(&init.body).and_then(|val| check_rpc_ok(&val).map(|_| ()))
    {
        if let Some(stale) = sid.as_deref() {
            close_session_best_effort(stale);
        }
        return Err(err);
    }
    let notify = match post_mcp(INITIALIZED_BODY, sid.as_deref(), true) {
        Ok(reply) => reply,
        Err(err) => {
            if let Some(stale) = sid.as_deref() {
                close_session_best_effort(stale);
            }
            return Err(err);
        }
    };
    if notify.status >= 400 {
        if let Some(stale) = sid.as_deref() {
            close_session_best_effort(stale);
        }
        bail!(
            "NVIDIA App returned HTTP {} during initialized notification",
            notify.status
        );
    }
    Ok(sid)
}

fn cached_session_id() -> Option<String> {
    CACHED_SESSION
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

fn replace_session_id(sid: Option<String>) -> Option<String> {
    let mut guard = CACHED_SESSION.lock().unwrap_or_else(|e| e.into_inner());
    std::mem::replace(&mut *guard, sid)
}

fn clear_cached_if_matches(expected: &str) -> bool {
    let mut guard = CACHED_SESSION.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_deref() == Some(expected) {
        *guard = None;
        true
    } else {
        false
    }
}

fn with_session<T>(op: impl Fn(Option<&str>) -> std::result::Result<T, CallError>) -> Result<T> {
    if let Some(sid) = cached_session_id() {
        match op(Some(&sid)) {
            Ok(val) => return Ok(val),
            Err(CallError::Other(err)) => return Err(err),
            Err(CallError::SessionExpired(_)) => {
                if clear_cached_if_matches(&sid) {
                    close_session_best_effort(&sid);
                }
            }
        }
    }
    let sid = open_session()?;
    if let Some(prev) = replace_session_id(sid.clone()) {
        if sid.as_deref() != Some(prev.as_str()) {
            close_session_best_effort(&prev);
        }
    }
    match op(sid.as_deref()) {
        Ok(val) => Ok(val),
        Err(CallError::Other(err)) => Err(err),
        Err(CallError::SessionExpired(status)) => {
            if let Some(stale) = sid.as_deref().filter(|s| clear_cached_if_matches(s)) {
                close_session_best_effort(stale);
            }
            Err(anyhow!("NVIDIA App returned HTTP {status} for new session"))
        }
    }
}

fn is_session_expired(status: u16, has_session: bool) -> bool {
    has_session && matches!(status, 400 | 404 | 410)
}

fn query_status_with_sid(sid: Option<&str>) -> std::result::Result<bool, CallError> {
    let reply = post_mcp(STATUS_BODY, sid, false).map_err(CallError::Other)?;
    if is_session_expired(reply.status, sid.is_some()) {
        return Err(CallError::SessionExpired(reply.status));
    }
    if reply.status >= 400 {
        return Err(CallError::Other(anyhow!(
            "NVIDIA App returned HTTP {} during status check",
            reply.status
        )));
    }
    let val = extract_json_rpc_payload(&reply.body).map_err(CallError::Other)?;
    extract_instant_replay_enabled(&val).map_err(CallError::Other)
}

/// Close any cached MCP session best-effort (no-op if none was opened).
pub fn close_session() {
    if let Some(sid) = replace_session_id(None) {
        close_session_best_effort(&sid);
    }
}

/// Read the live `instantReplayEnabled` state from NVIDIA App.
pub fn get_status() -> Result<bool> {
    with_session(query_status_with_sid)
}

/// Set Instant Replay to `enable`. Returns `Ok(true)` if toggled, `Ok(false)` if already set.
pub fn set_enabled(enable: bool) -> Result<bool> {
    with_session(|sid| {
        let current = query_status_with_sid(sid)?;
        if current == enable {
            return Ok(false);
        }
        let body = if enable { ENABLE_BODY } else { DISABLE_BODY };
        let reply = post_mcp(body, sid, false).map_err(CallError::Other)?;
        if is_session_expired(reply.status, sid.is_some()) {
            return Err(CallError::SessionExpired(reply.status));
        }
        if reply.status >= 400 {
            return Err(CallError::Other(anyhow!(
                "NVIDIA App returned HTTP {} while toggling Instant Replay",
                reply.status
            )));
        }
        let val = extract_json_rpc_payload(&reply.body).map_err(CallError::Other)?;
        let _ = check_rpc_ok(&val).map_err(CallError::Other)?;
        Ok(true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_header_case_insensitively() {
        let headers =
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nMcp-Session-Id: abc123\r\n";
        assert_eq!(extract_header_ci(headers, "mcp-session-id"), Some("abc123"));
        assert!(contains_ascii_ci("Chunked, gzip", "chunked"));
        assert!(!contains_ascii_ci("identity", "chunked"));
    }

    #[test]
    fn decodes_chunked_body() {
        let raw = b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        assert_eq!(decode_chunked(raw), "hello world");
    }

    #[test]
    fn detects_complete_http_body_accurately() {
        let cl = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
        let meta = parse_header_meta(cl).unwrap();
        assert!(is_body_complete(&meta, &cl[meta.header_end..], false));

        let no_content = b"HTTP/1.1 204 No Content\r\n\r\n";
        let meta204 = parse_header_meta(no_content).unwrap();
        assert!(is_body_complete(
            &meta204,
            &no_content[meta204.header_end..],
            false
        ));

        let accepted = b"HTTP/1.1 202 Accepted\r\n\r\n";
        let meta202 = parse_header_meta(accepted).unwrap();
        assert!(!is_body_complete(
            &meta202,
            &accepted[meta202.header_end..],
            false
        ));
        assert!(is_body_complete(
            &meta202,
            &accepted[meta202.header_end..],
            true
        ));

        let fake_end = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\na\r\n0\r\n\r\nmore!";
        let meta_chunk = parse_header_meta(fake_end).unwrap();
        assert!(!is_body_complete(
            &meta_chunk,
            &fake_end[meta_chunk.header_end..],
            false
        ));
    }

    #[test]
    fn extracts_json_from_sse_event_stream() {
        let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\",\"params\":{}}\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"structuredContent\":{\"instantReplayEnabled\":true}}}\n\n";
        let val = extract_json_rpc_payload(sse).unwrap();
        assert!(extract_instant_replay_enabled(&val).unwrap());
    }

    #[test]
    fn extracts_status_from_text_content_json() {
        let body = r#"{"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"{\"instantReplayEnabled\":false}"}]}}"#;
        let val = extract_json_rpc_payload(body).unwrap();
        assert!(!extract_instant_replay_enabled(&val).unwrap());
    }
}
