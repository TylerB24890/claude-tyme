use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::editor::diagnostics::{Diagnostic, Severity};

pub fn write_message(writer: &mut impl Write, message: &Value) -> io::Result<()> {
    let body = message.to_string();
    write!(writer, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    writer.flush()
}

pub fn read_message(reader: &mut impl BufRead) -> io::Result<Value> {
    let mut length = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let length = length.ok_or(io::ErrorKind::InvalidData)?;
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    serde_json::from_slice(&body).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

pub fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

pub fn uri_path(uri: &str) -> Option<PathBuf> {
    let mut encoded = uri.strip_prefix("file://")?.bytes();
    let mut bytes = Vec::new();
    while let Some(byte) = encoded.next() {
        if byte == b'%' {
            let hex = [encoded.next()?, encoded.next()?];
            bytes.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    Some(PathBuf::from(String::from_utf8(bytes).ok()?))
}

/// Only what the editor draws is advertised, so the server has no reason to compute anything else.
pub fn initialize(id: u64, root: &Path) -> Value {
    let name = root.file_name().map(|name| name.to_string_lossy());
    request(
        id,
        "initialize",
        json!({
            "processId": std::process::id(),
            "clientInfo": { "name": "tyme-term" },
            "rootUri": file_uri(root),
            "workspaceFolders": [{ "uri": file_uri(root), "name": name.unwrap_or_default() }],
            "capabilities": {
                "general": { "positionEncodings": ["utf-16"] },
                "textDocument": {
                    "synchronization": { "didSave": false },
                    "diagnostic": { "dynamicRegistration": false }
                }
            }
        }),
    )
}

pub fn request(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

pub fn notification(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": method, "params": params })
}

pub fn did_open(path: &Path, language: &str, version: u64, text: &str) -> Value {
    let document =
        json!({ "uri": file_uri(path), "languageId": language, "version": version, "text": text });
    notification("textDocument/didOpen", json!({ "textDocument": document }))
}

pub fn did_change(path: &Path, version: u64, text: &str) -> Value {
    notification(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": file_uri(path), "version": version },
            "contentChanges": [{ "text": text }]
        }),
    )
}

pub fn did_close(path: &Path) -> Value {
    notification(
        "textDocument/didClose",
        json!({ "textDocument": { "uri": file_uri(path) } }),
    )
}

/// The TypeScript server never sends a file's problems by itself. They are asked for after each change.
pub fn diagnostic_request(id: u64, path: &Path) -> Value {
    request(
        id,
        "textDocument/diagnostic",
        json!({ "textDocument": { "uri": file_uri(path) } }),
    )
}

/// The server stalls until each of its own requests is answered. None of them need a real answer from this client.
pub fn reply(request: &Value) -> Option<Value> {
    let id = request.get("id")?;
    request.get("method")?;
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": null }))
}

/// Reads the answer to a diagnostic request. Hints are left out: the server uses them for faded unused code, not for problems.
pub fn diagnostics(response: &Value, source: &'static str) -> Option<Vec<Diagnostic>> {
    let number = |value: &Value, pointer: &str| {
        value
            .pointer(pointer)
            .and_then(Value::as_u64)
            .map(|number| number as usize)
    };
    let items = response.pointer("/result/items")?.as_array()?;
    let found = items.iter().filter_map(|entry| {
        let severity = match number(entry, "/severity") {
            Some(1) | None => Severity::Error,
            Some(2 | 3) => Severity::Warning,
            Some(_) => return None,
        };
        let line = number(entry, "/range/start/line")?;
        let start = number(entry, "/range/start/character")?;
        let end = match number(entry, "/range/end/character") {
            Some(end) if number(entry, "/range/end/line") == Some(line) => end,
            _ => usize::MAX,
        };
        Some(Diagnostic {
            source,
            severity,
            line,
            columns: Some(start..end.max(start + 1)),
            message: entry.get("message")?.as_str()?.to_owned(),
        })
    });
    Some(found.collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn messages_round_trip_through_the_framing() {
        let mut wire = Vec::new();
        let first = json!({ "id": 1, "text": "é🚀" });
        let second = notification("exit", Value::Null);
        write_message(&mut wire, &first).unwrap();
        write_message(&mut wire, &second).unwrap();
        let mut reader = Cursor::new(wire);
        assert_eq!(read_message(&mut reader).unwrap(), first);
        assert_eq!(read_message(&mut reader).unwrap(), second);
        let end = read_message(&mut reader).unwrap_err();
        assert_eq!(end.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn extra_headers_are_skipped() {
        let wire = b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\ncontent-length: 2\r\n\r\n{}";
        assert_eq!(read_message(&mut Cursor::new(wire)).unwrap(), json!({}));
    }

    #[test]
    fn paths_survive_the_uri_and_back() {
        let path = Path::new("/Users/me/my site/src/é [x].ts");
        let uri = file_uri(path);
        assert_eq!(uri, "file:///Users/me/my%20site/src/%C3%A9%20%5Bx%5D.ts");
        assert_eq!(uri_path(&uri).unwrap(), path);
        assert_eq!(uri_path("untitled:1"), None);
    }

    #[test]
    fn server_requests_get_an_empty_answer() {
        let register = json!({ "id": "ts1", "method": "client/registerCapability", "params": {} });
        assert_eq!(
            reply(&register).unwrap(),
            json!({ "jsonrpc": "2.0", "id": "ts1", "result": null })
        );
        assert!(reply(&notification("window/logMessage", json!({}))).is_none());
        assert!(reply(&json!({ "id": 3, "result": {} })).is_none());
    }

    #[test]
    fn a_diagnostic_answer_becomes_editor_problems() {
        let response = json!({ "id": 3, "result": { "kind": "full", "items": [
            { "range": { "start": { "line": 3, "character": 6 }, "end": { "line": 3, "character": 9 } }, "severity": 1, "code": 2322, "source": "ts", "message": "Type 'string' is not assignable to type 'number'." },
            { "range": { "start": { "line": 5, "character": 0 }, "end": { "line": 8, "character": 1 } }, "severity": 2, "message": "wide" },
            { "range": { "start": { "line": 9, "character": 0 }, "end": { "line": 9, "character": 4 } }, "severity": 4, "message": "unused" }
        ] } });
        let found = diagnostics(&response, "ts").unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].line, found[0].columns.clone()), (3, Some(6..9)));
        assert_eq!(found[0].severity, Severity::Error);
        assert_eq!(found[1].columns, Some(0..usize::MAX));
        assert_eq!(found[1].severity, Severity::Warning);
        assert!(diagnostics(&json!({ "id": 3, "error": { "code": -32601 } }), "ts").is_none());
    }
}
