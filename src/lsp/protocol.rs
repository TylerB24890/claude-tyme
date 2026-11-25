use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::editor::diagnostics::{Diagnostic, Severity};
use crate::editor::document::TextChange;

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
                "workspace": { "workspaceEdit": { "documentChanges": true } },
                "textDocument": {
                    "synchronization": { "didSave": false },
                    "publishDiagnostics": { "relatedInformation": false },
                    "diagnostic": { "dynamicRegistration": false },
                    "completion": { "completionItem": { "snippetSupport": false } },
                    "hover": { "contentFormat": ["plaintext", "markdown"] },
                    "definition": { "linkSupport": false },
                    "rename": { "prepareSupport": false },
                    "formatting": { "dynamicRegistration": false },
                    "codeAction": {
                        "codeActionLiteralSupport": {
                            "codeActionKind": { "valueSet": ["quickfix", "refactor", "source"] }
                        },
                        "resolveSupport": { "properties": ["edit"] }
                    }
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

/// Tells the server only what changed. The changes apply in order, each to the text the one before it left.
pub fn did_change_ranges(path: &Path, version: u64, changes: &[TextChange]) -> Value {
    let changes: Vec<Value> = changes
        .iter()
        .map(|change| {
            let range = json!({ "start": position(change.start), "end": position(change.end) });
            json!({ "range": range, "text": change.text })
        })
        .collect();
    notification(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": file_uri(path), "version": version },
            "contentChanges": changes
        }),
    )
}

pub fn did_close(path: &Path) -> Value {
    notification(
        "textDocument/didClose",
        json!({ "textDocument": { "uri": file_uri(path) } }),
    )
}

/// Some servers never send a file's problems by themselves. They are asked for after each change.
pub fn diagnostic_request(id: u64, path: &Path) -> Value {
    request(
        id,
        "textDocument/diagnostic",
        json!({ "textDocument": { "uri": file_uri(path) } }),
    )
}

/// A request about one place in a document: `textDocument/completion`, `hover` or `definition`. The column is in UTF-16 units.
pub fn position_request(id: u64, method: &str, path: &Path, line: usize, column: usize) -> Value {
    request(
        id,
        method,
        json!({
            "textDocument": { "uri": file_uri(path) },
            "position": { "line": line, "character": column }
        }),
    )
}

/// A place in a document as servers address it: a line and a column in UTF-16 units.
pub type Position = (usize, usize);

fn position(at: Position) -> Value {
    json!({ "line": at.0, "character": at.1 })
}

pub fn rename_request(id: u64, path: &Path, at: Position, name: &str) -> Value {
    request(
        id,
        "textDocument/rename",
        json!({
            "textDocument": { "uri": file_uri(path) },
            "position": position(at),
            "newName": name
        }),
    )
}

pub fn formatting_request(id: u64, path: &Path, indent: &str) -> Value {
    let options = json!({ "tabSize": indent.len().max(1), "insertSpaces": indent != "\t" });
    request(
        id,
        "textDocument/formatting",
        json!({ "textDocument": { "uri": file_uri(path) }, "options": options }),
    )
}

/// Asks what can be done about a stretch of text: fixes for its problems and rewrites the server offers there. Servers only offer a fix for a problem that is sent along, so the ones they reported on those lines go with the request, exactly as they were received.
pub fn code_action_request(
    id: u64,
    path: &Path,
    start: Position,
    end: Position,
    reported: &[Value],
) -> Value {
    let line = |problem: &Value, edge: &str| {
        let line = problem.pointer(&format!("/range/{edge}/line"));
        line.and_then(Value::as_u64).map(|line| line as usize)
    };
    let touching: Vec<&Value> = reported
        .iter()
        .filter(|problem| {
            line(problem, "start").is_some_and(|first| first <= end.0)
                && line(problem, "end").is_some_and(|last| last >= start.0)
        })
        .collect();
    request(
        id,
        "textDocument/codeAction",
        json!({
            "textDocument": { "uri": file_uri(path) },
            "range": { "start": position(start), "end": position(end) },
            "context": { "diagnostics": touching }
        }),
    )
}

/// The problems in a server's message as it sent them, with the file they are for when the message says. They are kept to send back when asking for fixes.
pub fn reported(message: &Value) -> Option<(Option<PathBuf>, Vec<Value>)> {
    if let Some(items) = message.pointer("/result/items").and_then(Value::as_array) {
        return Some((None, items.clone()));
    }
    let path = uri_path(message.pointer("/params/uri")?.as_str()?)?;
    let items = message.pointer("/params/diagnostics")?.as_array()?;
    Some((Some(path), items.clone()))
}

/// One replacement in a document.
#[derive(Clone, PartialEq, Debug)]
pub struct TextEdit {
    pub start: Position,
    pub end: Position,
    pub text: String,
}

/// The replacements a server wants made, grouped by file.
pub type FileEdits = Vec<(PathBuf, Vec<TextEdit>)>;

/// Reads a list of replacements for one document, as formatting answers with.
pub fn text_edits(edits: &Value) -> Vec<TextEdit> {
    let number = |value: &Value, pointer: &str| Some(value.pointer(pointer)?.as_u64()? as usize);
    let read = |edit: &Value| {
        Some(TextEdit {
            start: (
                number(edit, "/range/start/line")?,
                number(edit, "/range/start/character")?,
            ),
            end: (
                number(edit, "/range/end/line")?,
                number(edit, "/range/end/character")?,
            ),
            text: edit.get("newText")?.as_str()?.to_owned(),
        })
    };
    edits
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(read)
        .collect()
}

/// Reads a workspace edit, which servers write either as a map from file to replacements or as a list of documents with theirs.
pub fn workspace_edit(edit: &Value) -> FileEdits {
    let mut files: FileEdits = Vec::new();
    let mut add = |uri: Option<&str>, edits: &Value| {
        let Some(path) = uri.and_then(uri_path) else {
            return;
        };
        let found = text_edits(edits);
        match files.iter_mut().find(|(known, _)| *known == path) {
            Some((_, all)) => all.extend(found),
            None => files.push((path, found)),
        }
    };
    for change in edit
        .get("documentChanges")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let uri = change.pointer("/textDocument/uri").and_then(Value::as_str);
        add(uri, change.get("edits").unwrap_or(&Value::Null));
    }
    for (uri, edits) in edit
        .get("changes")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        add(Some(uri), edits);
    }
    files.retain(|(_, edits)| !edits.is_empty());
    files
}

/// Something a server offers to do at a place in the code.
#[derive(Clone, PartialEq, Debug)]
pub struct Action {
    pub title: String,
    /// The changes it makes, when the server sent them up front. Otherwise the server is asked for them once the action is chosen.
    pub edits: Option<FileEdits>,
    raw: Value,
}

impl Action {
    pub fn resolve_request(&self, id: u64) -> Value {
        request(id, "codeAction/resolve", self.raw.clone())
    }
}

/// Reads a code action answer. Entries that are bare commands are left out, since running a server's command is not something this editor does.
pub fn actions(response: &Value) -> Vec<Action> {
    let read = |action: &Value| {
        let title = action.get("title")?.as_str()?.to_owned();
        if action.get("command").is_some_and(Value::is_string) {
            return None;
        }
        let edits = action.get("edit").map(workspace_edit);
        Some(Action {
            title,
            edits,
            raw: action.clone(),
        })
    };
    let listed = response.get("result").and_then(Value::as_array);
    listed.into_iter().flatten().filter_map(read).collect()
}

#[derive(Clone, PartialEq, Debug)]
pub struct Completion {
    pub label: String,
    /// What the server says about the item, such as its type or where it comes from.
    pub detail: String,
    pub insert: String,
}

/// Reads a completion answer, in the order the server ranks the items.
pub fn completions(response: &Value) -> Vec<Completion> {
    let result = response.get("result");
    let items = result
        .and_then(|result| result.get("items").or(Some(result)))
        .and_then(Value::as_array);
    fn text<'a>(item: &'a Value, pointer: &str) -> Option<&'a str> {
        item.pointer(pointer).and_then(Value::as_str)
    }
    let mut ranked: Vec<(&str, Completion)> = items
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let label = text(item, "/label")?;
            let insert = text(item, "/textEdit/newText").or(text(item, "/insertText"));
            let detail = text(item, "/detail").or(text(item, "/labelDetails/description"));
            let snippet = item.get("insertTextFormat").and_then(Value::as_u64) == Some(2);
            let insert = insert.unwrap_or(label);
            let completion = Completion {
                label: label.to_owned(),
                detail: detail.unwrap_or_default().to_owned(),
                insert: if snippet {
                    plain(insert)
                } else {
                    insert.to_owned()
                },
            };
            Some((text(item, "/sortText").unwrap_or(label), completion))
        })
        .collect();
    ranked.sort_by(|a, b| a.0.cmp(b.0));
    ranked
        .into_iter()
        .map(|(_, completion)| completion)
        .collect()
}

/// Turns snippet text into what it would insert with every placeholder left at its default: `greet(${1:\\$name})$0` becomes `greet($name)`. Some servers send snippets even when told the editor doesn't take them.
fn plain(snippet: &str) -> String {
    let mut text = String::with_capacity(snippet.len());
    let mut chars = snippet.chars().peekable();
    let mut open = 0;
    while let Some(c) = chars.next() {
        match c {
            '\\' => text.extend(chars.next()),
            '$' if chars.peek().is_some_and(char::is_ascii_digit) => {
                while chars.next_if(char::is_ascii_digit).is_some() {}
            }
            '$' if chars.peek() == Some(&'{') => {
                chars.next();
                while chars.next_if(char::is_ascii_digit).is_some() {}
                if chars.next_if_eq(&':').is_some() {
                    open += 1;
                } else {
                    while chars.next().is_some_and(|c| c != '}') {}
                }
            }
            '}' if open > 0 => open -= 1,
            _ => text.push(c),
        }
    }
    text
}

/// Reads a hover answer as plain text. Servers send a string, a marked-up value, or a list of either.
pub fn hover_text(response: &Value) -> Option<String> {
    fn text(contents: &Value) -> Option<String> {
        match contents {
            Value::String(text) => Some(text.clone()),
            Value::Array(parts) => {
                let parts: Vec<String> = parts.iter().filter_map(text).collect();
                Some(parts.join("\n\n"))
            }
            _ => contents.get("value")?.as_str().map(str::to_owned),
        }
    }
    let shown = text(response.pointer("/result/contents")?)?;
    let shown: Vec<&str> = shown
        .lines()
        .filter(|line| !line.trim_start().starts_with("```") && line.trim() != "<?php")
        .collect();
    let shown = shown.join("\n").trim().to_owned();
    (!shown.is_empty()).then_some(shown)
}

#[derive(Clone, PartialEq, Debug)]
pub struct Location {
    pub path: PathBuf,
    pub line: usize,
    /// In UTF-16 units.
    pub column: usize,
}

/// Reads a definition answer: one location, a list of them, or a list of links.
pub fn locations(response: &Value) -> Vec<Location> {
    let result = response.get("result");
    let one = result.filter(|result| result.is_object()).into_iter();
    let many = result.and_then(Value::as_array).into_iter().flatten();
    let number = |value: &Value, pointer: &str| value.pointer(pointer)?.as_u64();
    one.chain(many)
        .filter_map(|found| {
            let uri = found.get("uri").or(found.get("targetUri"))?.as_str()?;
            let start = found
                .pointer("/range/start")
                .or(found.pointer("/targetSelectionRange/start"))?;
            Some(Location {
                path: uri_path(uri)?,
                line: number(start, "/line")? as usize,
                column: number(start, "/character")? as usize,
            })
        })
        .collect()
}

/// A server can stall until each of its own requests is answered, and none of them need a real answer from this client. The exception is a question meant for the person at the keyboard: answering it for them can make a server act, such as writing a config file into the project, so it is left unanswered.
pub fn reply(request: &Value) -> Option<Value> {
    let id = request.get("id")?;
    if request.get("method")?.as_str()? == "window/showMessageRequest" {
        return None;
    }
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": null }))
}

/// Reads the answer to a diagnostic request.
pub fn diagnostics(response: &Value, source: &'static str) -> Option<Vec<Diagnostic>> {
    Some(problems(response.pointer("/result/items")?, source))
}

/// Reads problems a server sent without being asked, with the file they are for.
pub fn published(message: &Value, source: &'static str) -> Option<(PathBuf, Vec<Diagnostic>)> {
    if message.get("method")?.as_str()? != "textDocument/publishDiagnostics" {
        return None;
    }
    let path = uri_path(message.pointer("/params/uri")?.as_str()?)?;
    Some((
        path,
        problems(message.pointer("/params/diagnostics")?, source),
    ))
}

/// Hints are left out: servers use them for faded unused code, not for problems.
fn problems(items: &Value, source: &'static str) -> Vec<Diagnostic> {
    let number = |value: &Value, pointer: &str| {
        value
            .pointer(pointer)
            .and_then(Value::as_u64)
            .map(|number| number as usize)
    };
    let found = items.as_array().into_iter().flatten().filter_map(|entry| {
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
            message: entry.get("message")?.as_str()?.trim().to_owned(),
        })
    });
    found.collect()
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
        let question = json!({ "id": 9, "method": "window/showMessageRequest", "params": {} });
        assert!(reply(&question).is_none());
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

    #[test]
    fn pushed_problems_come_with_their_file() {
        let message = notification(
            "textDocument/publishDiagnostics",
            json!({ "uri": "file:///p/a%20b.php", "version": 2, "diagnostics": [
                { "range": { "start": { "line": 1, "character": 0 }, "end": { "line": 1, "character": 4 } }, "message": "\nParse error\n" }
            ] }),
        );
        let (path, found) = published(&message, "php").unwrap();
        assert_eq!(path, Path::new("/p/a b.php"));
        assert_eq!(
            (found[0].message.as_str(), found[0].severity),
            ("Parse error", Severity::Error)
        );
        assert!(published(&notification("window/logMessage", json!({})), "php").is_none());
    }

    #[test]
    fn completion_answers_are_read_in_ranked_order() {
        let list = json!({ "id": 4, "result": { "isIncomplete": false, "items": [
            { "label": "zeta", "sortText": "2", "detail": "const zeta: 1" },
            { "label": "alpha()", "sortText": "1", "insertText": "alpha", "labelDetails": { "description": "./a" } },
            { "label": "beta", "sortText": "1b", "textEdit": { "newText": "beta_edit", "range": {} } }
        ] } });
        let found = completions(&list);
        let labels: Vec<&str> = found.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, ["alpha()", "beta", "zeta"]);
        assert_eq!(
            (found[0].insert.as_str(), found[0].detail.as_str()),
            ("alpha", "./a")
        );
        assert_eq!(found[1].insert, "beta_edit");
        assert_eq!(found[2].insert, "zeta");
        let snippets = json!({ "id": 4, "result": [
            { "label": "greet($name)", "insertText": "greet(${1:\\$name})$0", "insertTextFormat": 2 },
            { "label": "each", "insertText": "foreach (${1} as ${2:\\$item}) {$0}", "insertTextFormat": 2 },
            { "label": "price", "insertText": "$price", "insertTextFormat": 1 }
        ] });
        let inserts: Vec<String> = completions(&snippets)
            .into_iter()
            .map(|i| i.insert)
            .collect();
        assert_eq!(
            inserts,
            ["foreach ( as $item) {}", "greet($name)", "$price"]
        );
        let bare = json!({ "id": 4, "result": [{ "label": "x" }] });
        assert_eq!(completions(&bare).len(), 1);
        assert!(completions(&json!({ "id": 4, "result": null })).is_empty());
        assert!(completions(&json!({ "id": 4, "error": {} })).is_empty());
    }

    #[test]
    fn hover_answers_become_plain_text() {
        let marked = json!({ "result": { "contents": { "kind": "markdown", "value": "```ts\nconst a: number\n```\nA number." } } });
        assert_eq!(hover_text(&marked).unwrap(), "const a: number\nA number.");
        let parts = json!({ "result": { "contents": ["plain", { "language": "php", "value": "function a()" }] } });
        assert_eq!(hover_text(&parts).unwrap(), "plain\n\nfunction a()");
        let php = json!({ "result": { "contents": { "kind": "markdown", "value": "```php\n<?php\nfunction a(): int;\n```" } } });
        assert_eq!(hover_text(&php).unwrap(), "function a(): int;");
        assert_eq!(hover_text(&json!({ "result": null })), None);
        assert_eq!(hover_text(&json!({ "result": { "contents": "" } })), None);
    }

    #[test]
    fn definition_answers_become_locations() {
        let range =
            json!({ "start": { "line": 3, "character": 6 }, "end": { "line": 3, "character": 9 } });
        let one = json!({ "result": { "uri": "file:///p/a.ts", "range": range } });
        let expected = Location {
            path: "/p/a.ts".into(),
            line: 3,
            column: 6,
        };
        assert_eq!(locations(&one), std::slice::from_ref(&expected));
        let many = json!({ "result": [{ "uri": "file:///p/a.ts", "range": range }, { "targetUri": "file:///p/a.ts", "targetSelectionRange": range }] });
        assert_eq!(locations(&many), [expected.clone(), expected]);
        assert!(locations(&json!({ "result": null })).is_empty());
    }

    #[test]
    fn workspace_edits_are_read_in_either_shape() {
        let edit = |text: &str| json!({ "range": { "start": { "line": 1, "character": 2 }, "end": { "line": 1, "character": 5 } }, "newText": text });
        let by_file = json!({ "changes": { "file:///p/a.ts": [edit("x"), edit("y")], "file:///p/b.ts": [] } });
        let found = workspace_edit(&by_file);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, Path::new("/p/a.ts"));
        let first = TextEdit {
            start: (1, 2),
            end: (1, 5),
            text: "x".into(),
        };
        assert_eq!(found[0].1[0], first);
        let by_document = json!({ "documentChanges": [
            { "textDocument": { "uri": "file:///p/a.ts", "version": 3 }, "edits": [edit("x")] },
            { "kind": "rename", "oldUri": "file:///p/a.ts", "newUri": "file:///p/c.ts" },
            { "textDocument": { "uri": "file:///p/a.ts" }, "edits": [edit("z")] }
        ] });
        let found = workspace_edit(&by_document);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1.len(), 2);
        assert!(workspace_edit(&Value::Null).is_empty());
    }

    #[test]
    fn code_actions_keep_their_edits_and_drop_bare_commands() {
        let response = json!({ "result": [
            { "title": "Add import", "kind": "quickfix", "edit": { "changes": { "file:///p/a.ts": [
                { "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 0 } }, "newText": "import x;\n" }
            ] } } },
            { "title": "Extract function", "kind": "refactor.extract", "data": { "id": 7 } },
            { "title": "Run a command", "command": "server.doThing" }
        ] });
        let found = actions(&response);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].edits.as_ref().unwrap()[0].1[0].text, "import x;\n");
        assert_eq!(found[1].edits, None);
        let resolve = found[1].resolve_request(9);
        assert_eq!(resolve["method"], "codeAction/resolve");
        assert_eq!(resolve["params"]["data"]["id"], 7);
        assert!(actions(&json!({ "result": null })).is_empty());
    }

    #[test]
    fn formatting_follows_the_files_indentation() {
        let tabs = formatting_request(4, Path::new("/p/a.php"), "\t");
        assert_eq!(
            tabs["params"]["options"],
            json!({ "tabSize": 1, "insertSpaces": false })
        );
        let spaces = formatting_request(4, Path::new("/p/a.ts"), "  ");
        assert_eq!(
            spaces["params"]["options"],
            json!({ "tabSize": 2, "insertSpaces": true })
        );
    }

    #[test]
    fn a_fix_request_carries_the_problems_on_its_lines() {
        let problem = |line: usize| json!({ "range": { "start": { "line": line, "character": 0 }, "end": { "line": line, "character": 3 } }, "code": 2304, "message": "x" });
        let all = [problem(1), problem(4), problem(9)];
        let request = code_action_request(5, Path::new("/p/a.ts"), (4, 0), (6, 2), &all);
        assert_eq!(
            request["params"]["context"]["diagnostics"],
            json!([problem(4)])
        );
        let pulled = json!({ "id": 3, "result": { "kind": "full", "items": [problem(1)] } });
        assert_eq!(reported(&pulled), Some((None, vec![problem(1)])));
        let pushed = notification(
            "textDocument/publishDiagnostics",
            json!({ "uri": "file:///p/a.ts", "diagnostics": [problem(2)] }),
        );
        assert_eq!(
            reported(&pushed),
            Some((Some("/p/a.ts".into()), vec![problem(2)]))
        );
        assert_eq!(reported(&json!({ "id": 3, "result": null })), None);
    }
}
