//! Local NVIDIA App MCP client (`http://127.0.0.1:13508/mcp`) for Instant Replay control.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const MCP_ADDR: [u8; 4] = [127, 0, 0, 1];
const MCP_PORT: u16 = 13508;
const MCP_TIMEOUT: Duration = Duration::from_millis(1500);
const MAX_RESPONSE_BYTES: usize = 256 * 1024;

const INIT_BODY: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"sim-display","version":"1.0"}}}"#;
const INITIALIZED_BODY: &str = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
const STATUS_BODY: &str = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"nvapp_overlay_get_status","arguments":{}}}"#;
const ENABLE_BODY: &str = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"nvapp_overlay_capture","arguments":{"action":"toggle_instant_replay","enable":true}}}"#;
const DISABLE_BODY: &str = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"nvapp_overlay_capture","arguments":{"action":"toggle_instant_replay","enable":false}}}"#;

struct HttpReply {
    status: u16,
    session_id: Option<String>,
    body: String,
}

fn post_mcp(body: &str, session_id: Option<&str>) -> Result<HttpReply> {
    let addr = SocketAddr::from((MCP_ADDR, MCP_PORT));
    let mut stream = TcpStream::connect_timeout(&addr, MCP_TIMEOUT).context(
        "could not connect to NVIDIA App (enable \"Allow AI agents to control the NVIDIA App\" in NVIDIA App settings)",
    )?;
    let _ = stream.set_read_timeout(Some(MCP_TIMEOUT));
    let _ = stream.set_write_timeout(Some(MCP_TIMEOUT));

    let mut req = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{MCP_PORT}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n",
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

    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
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
        if has_complete_http_body(&raw) {
            break;
        }
    }
    parse_http_reply(&raw)
}

fn has_complete_http_body(raw: &[u8]) -> bool {
    let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&raw[..pos]);
    let body = &raw[pos + 4..];
    if let Some(len) =
        extract_header_ci(&head, "content-length").and_then(|v| v.trim().parse::<usize>().ok())
    {
        return body.len() >= len;
    }
    if extract_header_ci(&head, "transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        return body.windows(5).any(|w| w == b"0\r\n\r\n");
    }
    false
}

fn parse_http_reply(raw: &[u8]) -> Result<HttpReply> {
    let text = String::from_utf8_lossy(raw);
    let (head, body_raw) = text
        .split_once("\r\n\r\n")
        .or_else(|| text.split_once("\n\n"))
        .ok_or_else(|| anyhow!("invalid HTTP response from NVIDIA App"))?;
    let mut lines = head.lines();
    let status_line = lines.next().unwrap_or_default();
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| anyhow!("invalid HTTP status line from NVIDIA App"))?;
    let session_id = extract_header_ci(head, "mcp-session-id");
    let is_chunked = extract_header_ci(head, "transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let body = if is_chunked {
        decode_chunked(body_raw)
    } else {
        body_raw.to_string()
    };
    Ok(HttpReply {
        status,
        session_id,
        body,
    })
}

fn extract_header_ci(headers: &str, name: &str) -> Option<String> {
    for line in headers.lines().skip(1) {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        if k.trim().eq_ignore_ascii_case(name) {
            return Some(v.trim().to_string());
        }
    }
    None
}

fn decode_chunked(input: &str) -> String {
    let bytes = input.as_bytes();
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
    for line in trimmed.lines() {
        if let Some(rest) = line.strip_prefix("data:") {
            let data = rest.trim();
            if data.starts_with('{') {
                return serde_json::from_str(data)
                    .context("invalid SSE JSON response from NVIDIA App");
            }
        }
    }
    bail!("unexpected response format from NVIDIA App")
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
    let init = post_mcp(INIT_BODY, None)?;
    if init.status >= 400 {
        bail!("NVIDIA App returned HTTP {} during initialize", init.status);
    }
    let init_val = extract_json_rpc_payload(&init.body)?;
    let _ = check_rpc_ok(&init_val)?;
    let sid = init.session_id;
    let notify = post_mcp(INITIALIZED_BODY, sid.as_deref())?;
    if notify.status >= 400 {
        bail!(
            "NVIDIA App returned HTTP {} during initialized notification",
            notify.status
        );
    }
    Ok(sid)
}

/// Read the live `instantReplayEnabled` state from NVIDIA App.
pub fn get_status() -> Result<bool> {
    let sid = open_session()?;
    let reply = post_mcp(STATUS_BODY, sid.as_deref())?;
    if reply.status >= 400 {
        bail!(
            "NVIDIA App returned HTTP {} during status check",
            reply.status
        );
    }
    let val = extract_json_rpc_payload(&reply.body)?;
    extract_instant_replay_enabled(&val)
}

/// Set Instant Replay to `enable`. Returns `Ok(true)` if toggled, `Ok(false)` if already set.
pub fn set_enabled(enable: bool) -> Result<bool> {
    let sid = open_session()?;
    let status_reply = post_mcp(STATUS_BODY, sid.as_deref())?;
    if status_reply.status >= 400 {
        bail!(
            "NVIDIA App returned HTTP {} during status check",
            status_reply.status
        );
    }
    let status_val = extract_json_rpc_payload(&status_reply.body)?;
    let current = extract_instant_replay_enabled(&status_val)?;
    if current == enable {
        return Ok(false);
    }
    let body = if enable { ENABLE_BODY } else { DISABLE_BODY };
    let reply = post_mcp(body, sid.as_deref())?;
    if reply.status >= 400 {
        bail!(
            "NVIDIA App returned HTTP {} while toggling Instant Replay",
            reply.status
        );
    }
    let val = extract_json_rpc_payload(&reply.body)?;
    let _ = check_rpc_ok(&val)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_header_case_insensitively() {
        let headers =
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nMcp-Session-Id: abc123\r\n";
        assert_eq!(
            extract_header_ci(headers, "mcp-session-id").as_deref(),
            Some("abc123")
        );
    }

    #[test]
    fn decodes_chunked_body() {
        let raw = "5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        assert_eq!(decode_chunked(raw), "hello world");
    }

    #[test]
    fn extracts_json_from_sse_event_stream() {
        let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"structuredContent\":{\"instantReplayEnabled\":true}}}\n\n";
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
