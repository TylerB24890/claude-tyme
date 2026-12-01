pub mod install;
pub mod protocol;
pub mod server;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui;
use serde_json::Value;

use crate::background::in_background;
use crate::editor::assist::indent_unit;
use crate::editor::diagnostics::{self, Diagnostic};
use crate::editor::document::position;
use crate::editor::open_file::OpenFile;
use crate::editor::project_tool;
use protocol::{
    Action, Completion, FileEdits, Location, diagnostic_request, did_change, did_close, did_open,
    position_request,
};
use server::Server;

const SETTLE: Duration = Duration::from_millis(300);
const IDLE: Duration = Duration::from_secs(60);

/// The language servers the editor knows how to fetch and run.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    TypeScript,
    Php,
}

impl Kind {
    /// The server for a file, and the id the protocol uses for the file's language.
    fn of(file: &Path) -> Option<(Kind, &'static str)> {
        Some(match project_tool::extension(file)?.as_str() {
            "ts" | "mts" | "cts" => (Kind::TypeScript, "typescript"),
            "tsx" => (Kind::TypeScript, "typescriptreact"),
            "js" | "mjs" | "cjs" => (Kind::TypeScript, "javascript"),
            "jsx" => (Kind::TypeScript, "javascriptreact"),
            "php" => (Kind::Php, "php"),
            _ => return None,
        })
    }

    /// The name problems from this server are shown under.
    fn source(self) -> &'static str {
        match self {
            Kind::TypeScript => "ts",
            Kind::Php => "php",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::TypeScript => "TypeScript",
            Kind::Php => "PHP",
        }
    }

    fn arguments(self) -> &'static [&'static str] {
        match self {
            Kind::TypeScript => &["--lsp", "--stdio"],
            Kind::Php => &[],
        }
    }
}

/// Something the editor wants to know about a place in a file, given as a character offset.
#[derive(Clone, PartialEq, Debug)]
pub enum Ask {
    Completion(usize),
    Hover(usize),
    Definition(usize),
    /// Rename the symbol at an offset to a new name, everywhere it is used.
    Rename(usize, String),
    /// What the server offers to do about a range of text.
    Actions(usize, usize),
    /// The changes an action makes, for one the server listed without them.
    Resolve(Action),
    Format,
}

/// A server's reply to an `Ask`. The offset is the one that was asked about, so the editor can drop a reply that arrives after the cursor has moved on.
#[derive(Clone, PartialEq, Debug)]
pub enum Answer {
    Completion {
        at: usize,
        items: Vec<Completion>,
    },
    Hover {
        at: usize,
        text: String,
    },
    Definition(Vec<Location>),
    Actions(Vec<Action>),
    /// Changes to make, possibly across several files.
    Edits(FileEdits),
}

/// One server as the server panel lists it.
#[derive(Clone, PartialEq, Debug)]
pub struct Status {
    pub kind: Kind,
    pub root: PathBuf,
    /// What it is doing, in words.
    pub state: String,
    /// The process, once there is one.
    pub pid: Option<u32>,
}

type Install = fn(Kind, &Path) -> Result<PathBuf, String>;

enum Asked {
    Problems(PathBuf),
    About(PathBuf, Ask),
}

enum News {
    Problems(Vec<Diagnostic>),
    Answer(Answer),
}

struct Running {
    server: Server,
    program: PathBuf,
    /// Package folders the server was told to read in addition to what it finds by itself.
    includes: Vec<PathBuf>,
    /// Each open document and the revision the server last received.
    documents: HashMap<PathBuf, u64>,
    /// Requests still waiting for their answer.
    asked: HashMap<u64, Asked>,
    /// The problems last reported for each document, as the server sent them.
    reported: HashMap<PathBuf, Vec<Value>>,
    idle_since: Option<Instant>,
}

enum Slot {
    /// The install in progress, and the package folders to start the server with.
    Installing(Receiver<Result<PathBuf, String>>, Vec<PathBuf>),
    Running(Box<Running>),
    Failed(String),
}

/// One server per language and project, shared by every tab. It starts when a file of that language in that project is first open and stops after none has been for a while.
pub struct LanguageServers {
    servers_dir: PathBuf,
    install: Install,
    slots: HashMap<(Kind, PathBuf), Slot>,
    /// For each open file, its project root and the package folders it needs, found once since both mean looking at the disk.
    roots: HashMap<PathBuf, (PathBuf, Vec<PathBuf>)>,
    news: Vec<(Kind, PathBuf, News)>,
    seen: HashSet<PathBuf>,
}

impl LanguageServers {
    pub fn new(servers_dir: PathBuf) -> LanguageServers {
        LanguageServers {
            servers_dir,
            install: install::install,
            slots: HashMap::new(),
            roots: HashMap::new(),
            news: Vec::new(),
            seen: HashSet::new(),
        }
    }

    pub fn statuses(&self) -> Vec<Status> {
        let mut statuses: Vec<Status> = self
            .slots
            .iter()
            .map(|((kind, root), slot)| {
                let (state, pid) = match slot {
                    Slot::Installing(..) => ("Downloading".to_owned(), None),
                    Slot::Failed(reason) => (format!("Failed: {reason}"), None),
                    Slot::Running(running) if !running.server.ready() => {
                        ("Starting".to_owned(), Some(running.server.pid()))
                    }
                    Slot::Running(running) => {
                        let open = running.documents.len();
                        let files = if open == 1 { "file" } else { "files" };
                        (
                            format!("Running, {open} {files} open"),
                            Some(running.server.pid()),
                        )
                    }
                };
                Status {
                    kind: *kind,
                    root: root.clone(),
                    state,
                    pid,
                }
            })
            .collect();
        statuses.sort_by(|a, b| (a.kind.name(), &a.root).cmp(&(b.kind.name(), &b.root)));
        statuses
    }

    /// Stops a server. It starts again on the next frame if one of its files is still open, which also retries a failed download.
    pub fn restart(&mut self, kind: Kind, root: &Path) {
        self.slots.remove(&(kind, root.to_path_buf()));
    }

    /// Call once per frame before `sync`: collects what the servers sent and starts the ones that finished installing.
    pub fn begin(&mut self, ctx: &egui::Context) {
        self.news.clear();
        self.seen.clear();
        for ((kind, root), slot) in &mut self.slots {
            let next = match slot {
                Slot::Installing(program, includes) => match program.try_recv() {
                    Ok(Ok(program)) => {
                        let includes = std::mem::take(includes);
                        Some(start(
                            *kind,
                            program,
                            root,
                            includes,
                            &self.servers_dir,
                            ctx,
                        ))
                    }
                    Ok(Err(reason)) => Some(Slot::Failed(reason)),
                    Err(TryRecvError::Disconnected) => {
                        Some(Slot::Failed("the install stopped".into()))
                    }
                    Err(TryRecvError::Empty) => None,
                },
                Slot::Running(running) => {
                    let (messages, alive) = running.server.poll();
                    for message in messages {
                        let news = running.read(&message, kind.source());
                        self.news
                            .extend(news.map(|(path, news)| (*kind, path, news)));
                    }
                    (!alive).then(|| Slot::Failed("the server stopped".into()))
                }
                Slot::Failed(_) => None,
            };
            if let Some(next) = next {
                *slot = next;
            }
        }
    }

    /// Call for each tab's open files.
    pub fn sync(&mut self, ctx: &egui::Context, files: &mut [OpenFile]) {
        for file in files.iter_mut().filter(|file| file.diff.is_none()) {
            let Some((kind, language)) = Kind::of(&file.path) else {
                continue;
            };
            let (root, wanted) = self
                .roots
                .entry(file.path.clone())
                .or_insert_with(|| {
                    let root = project_root(&file.path);
                    let wanted = match kind {
                        Kind::Php => nested_packages(&file.path, &root),
                        Kind::TypeScript => Vec::new(),
                    };
                    (root, wanted)
                })
                .clone();
            let slot = self.slots.entry((kind, root.clone())).or_insert_with(|| {
                let (ctx, install, servers_dir) =
                    (ctx.clone(), self.install, self.servers_dir.clone());
                let program = in_background(move || {
                    let program = install(kind, &servers_dir);
                    ctx.request_repaint();
                    program
                });
                Slot::Installing(program, wanted.clone())
            });
            self.seen.insert(file.path.clone());
            let source = kind.source();
            match slot {
                Slot::Installing(_, includes) => {
                    add_missing(includes, wanted);
                }
                Slot::Running(running)
                    if wanted.iter().any(|dir| !running.includes.contains(dir)) =>
                {
                    let mut includes = std::mem::take(&mut running.includes);
                    add_missing(&mut includes, wanted);
                    let program = running.program.clone();
                    *slot = start(kind, program, &root, includes, &self.servers_dir, ctx);
                }
                Slot::Failed(reason) => {
                    file.ask = None;
                    if !file.diagnostics.iter().any(|found| found.source == source) {
                        let failure = Diagnostic::failure(source, reason);
                        diagnostics::replace(&mut file.diagnostics, source, vec![failure]);
                    }
                }
                Slot::Running(running) => {
                    running.send(ctx, file, language);
                    let mine = |(from, path, _): &&(Kind, PathBuf, News)| {
                        *from == kind && *path == file.path
                    };
                    for (_, _, news) in self.news.iter().filter(mine) {
                        match news {
                            News::Problems(found) => {
                                diagnostics::replace(&mut file.diagnostics, source, found.clone());
                            }
                            News::Answer(answer) => file.answer = Some(answer.clone()),
                        }
                    }
                }
            }
        }
    }

    /// Call once per frame after every `sync`: closes documents no tab has open and stops servers left with none.
    pub fn end(&mut self, ctx: &egui::Context) {
        let (seen, roots) = (&self.seen, &self.roots);
        self.slots.retain(|(kind, root), slot| {
            let Slot::Running(running) = slot else {
                return seen.iter().any(|path| {
                    roots.get(path).is_some_and(|(found, _)| found == root)
                        && Kind::of(path).is_some_and(|(found, _)| found == *kind)
                });
            };
            running.documents.retain(|path, _| {
                let open = seen.contains(path);
                if !open {
                    running.server.send(did_close(path));
                }
                open
            });
            running.reported.retain(|path, _| seen.contains(path));
            if !running.documents.is_empty() {
                running.idle_since = None;
                return true;
            }
            let idle = running
                .idle_since
                .get_or_insert_with(Instant::now)
                .elapsed();
            if idle < IDLE {
                ctx.request_repaint_after(IDLE - idle);
            }
            idle < IDLE
        });
        self.roots.retain(|path, _| self.seen.contains(path));
    }
}

impl Running {
    /// Brings the server's copy of the file up to date, then passes on what the editor asked about. A change waits for a pause in typing unless there is a question that depends on it.
    fn send(&mut self, ctx: &egui::Context, file: &mut OpenFile, language: &str) {
        let revision = file.doc.revision();
        let sent = self.documents.get(&file.path).copied();
        let waited = file.edited.elapsed();
        let hold = sent.is_some() && file.ask.is_none() && waited < SETTLE;
        if sent != Some(revision) && hold {
            ctx.request_repaint_after(SETTLE - waited);
        } else if sent != Some(revision) {
            let changes = file
                .doc
                .take_changes()
                .filter(|_| self.server.takes_ranges());
            let update = match (sent, changes) {
                (Some(_), Some(changes)) => {
                    protocol::did_change_ranges(&file.path, revision, &changes)
                }
                (Some(_), None) => did_change(&file.path, revision, file.doc.text()),
                (None, _) => did_open(&file.path, language, revision, file.doc.text()),
            };
            self.server.send(update);
            self.documents.insert(file.path.clone(), revision);
            self.ask_for_problems();
        }
        if !self.server.ready() {
            return;
        }
        if file.triggers.is_none() {
            file.triggers = Some(self.server.completion_triggers());
        }
        let Some(ask) = file.ask.take() else {
            return;
        };
        let rope = file.doc.rope();
        let place = |at: usize| position(rope, at);
        let id = self.server.next_id();
        let (capability, request) = match &ask {
            Ask::Completion(at) => (
                "completionProvider",
                position_request(id, "textDocument/completion", &file.path, place(*at)),
            ),
            Ask::Hover(at) => (
                "hoverProvider",
                position_request(id, "textDocument/hover", &file.path, place(*at)),
            ),
            Ask::Definition(at) => (
                "definitionProvider",
                position_request(id, "textDocument/definition", &file.path, place(*at)),
            ),
            Ask::Rename(at, name) => (
                "renameProvider",
                protocol::rename_request(id, &file.path, place(*at), name),
            ),
            Ask::Actions(start, end) => {
                let reported = self.reported.get(&file.path).map_or(&[][..], Vec::as_slice);
                let (start, end) = (place(*start), place(*end));
                let request = protocol::code_action_request(id, &file.path, start, end, reported);
                ("codeActionProvider", request)
            }
            Ask::Resolve(action) => ("codeActionProvider", action.resolve_request(id)),
            Ask::Format => (
                "documentFormattingProvider",
                protocol::formatting_request(id, &file.path, &indent_unit(rope)),
            ),
        };
        if !self.server.supports(capability) {
            return;
        }
        self.server.send(request);
        self.asked.insert(id, Asked::About(file.path.clone(), ask));
    }

    /// Some servers send problems unprompted and some only when asked. Every open document is asked about, since a change in one file can add or clear problems in another. A server that doesn't take the question answers with an error, which is ignored.
    fn ask_for_problems(&mut self) {
        if self.server.ready() && !self.server.supports("diagnosticProvider") {
            return;
        }
        for path in self.documents.keys() {
            let id = self.server.next_id();
            self.server.send(diagnostic_request(id, path));
            self.asked.insert(id, Asked::Problems(path.clone()));
        }
    }

    fn read(&mut self, message: &Value, source: &'static str) -> Option<(PathBuf, News)> {
        if let Some(method) = message.get("method").and_then(Value::as_str) {
            if method == "workspace/diagnostic/refresh" {
                self.ask_for_problems();
                return None;
            }
            let (path, found) = protocol::published(message, source)?;
            if let Some(reported) = protocol::reported(message) {
                self.reported.insert(path.clone(), reported);
            }
            return Some((path, News::Problems(found)));
        }
        let id = message.get("id").and_then(Value::as_u64)?;
        Some(match self.asked.remove(&id)? {
            Asked::Problems(path) => {
                let found = protocol::diagnostics(message, source)?;
                if let Some(reported) = protocol::reported(message) {
                    self.reported.insert(path.clone(), reported);
                }
                (path, News::Problems(found))
            }
            Asked::About(path, ask) => {
                let answer = match ask {
                    Ask::Completion(at) => Answer::Completion {
                        at,
                        items: protocol::completions(message),
                    },
                    Ask::Hover(at) => Answer::Hover {
                        at,
                        text: protocol::hover_text(message)?,
                    },
                    Ask::Definition(_) => Answer::Definition(protocol::locations(message)),
                    Ask::Actions(..) => Answer::Actions(protocol::actions(message)),
                    Ask::Rename(..) => {
                        Answer::Edits(protocol::workspace_edit(message.get("result")?))
                    }
                    Ask::Resolve(_) => {
                        Answer::Edits(protocol::workspace_edit(message.pointer("/result/edit")?))
                    }
                    Ask::Format => {
                        let edits = protocol::text_edits(message.get("result")?);
                        Answer::Edits(vec![(path.clone(), edits)])
                    }
                };
                (path, News::Answer(answer))
            }
        })
    }
}

fn start(
    kind: Kind,
    program: PathBuf,
    root: &Path,
    includes: Vec<PathBuf>,
    servers_dir: &Path,
    ctx: &egui::Context,
) -> Slot {
    let mut command = Command::new(&program);
    command.args(kind.arguments());
    if kind == Kind::Php
        && let Ok(config) = write_php_config(servers_dir, root, &includes)
    {
        command.env("XDG_CONFIG_HOME", config);
    }
    let ctx = ctx.clone();
    match Server::start(command, root, move || ctx.request_repaint()) {
        Ok(server) => Slot::Running(Box::new(Running {
            server,
            program,
            includes,
            documents: HashMap::new(),
            asked: HashMap::new(),
            reported: HashMap::new(),
            idle_since: None,
        })),
        Err(err) => Slot::Failed(err.to_string()),
    }
}

/// The PHP server skips folders git ignores, which hides the `vendor` folder of a theme or plugin that has its own Composer packages, and it then reports those classes as missing. It only takes a list of extra folders from a config file, read when it starts. That file is kept here, in the app's own folder, so nothing is written into the project. Returns the folder to point the server's config lookup at.
fn write_php_config(
    servers_dir: &Path,
    root: &Path,
    includes: &[PathBuf],
) -> std::io::Result<PathBuf> {
    let mut hasher = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(root, &mut hasher);
    let name = format!("{:016x}", std::hash::Hasher::finish(&hasher));
    let config = servers_dir.join("phpantom-config").join(name);
    let folder = config.join("phpantom_lsp");
    std::fs::create_dir_all(&folder)?;
    let quoted: Vec<String> = includes
        .iter()
        .map(|dir| Value::from(dir.to_string_lossy()).to_string())
        .collect();
    let text = format!("[indexing]\ninclude = [{}]\n", quoted.join(", "));
    std::fs::write(folder.join(".phpantom.toml"), text)?;
    Ok(config)
}

fn add_missing(includes: &mut Vec<PathBuf>, wanted: Vec<PathBuf>) {
    for dir in wanted {
        if !includes.contains(&dir) {
            includes.push(dir);
        }
    }
}

/// The `vendor` folder of the innermost Composer project that holds a file, when that project is nested inside the project root. Outer ones are left to the server, which finds the project's main packages by itself, and listing those again costs memory.
fn nested_packages(file: &Path, root: &Path) -> Vec<PathBuf> {
    file.ancestors()
        .skip(1)
        .take_while(|dir| *dir != root && dir.starts_with(root))
        .map(|dir| dir.join("vendor"))
        .find(|vendor| vendor.join("autoload.php").is_file())
        .into_iter()
        .collect()
}

/// The repository that holds the file, or the file's own folder outside one.
fn project_root(file: &Path) -> PathBuf {
    let folder = file.parent().unwrap_or(file);
    let repository = folder.ancestors().find(|dir| dir.join(".git").exists());
    repository.unwrap_or(folder).to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::diagnostics::Severity;
    use crate::test_support::fixture;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    /// Stands in for a server: it records everything it is sent and answers each request with the reply prepared for that method.
    const FAKE_SERVER: &str = r#"#!/usr/bin/perl
use strict;
chdir($0 =~ s{/[^/]*$}{}r);
$| = 1;
open(my $started, '>>', 'started'); print $started ($ENV{XDG_CONFIG_HOME} // ''), "\n"; close $started;
my %reply = (
    'initialize' => '{"capabilities":{"completionProvider":{"triggerCharacters":[".",">"]},"hoverProvider":true,"definitionProvider":true,"diagnosticProvider":{},"renameProvider":true,"documentFormattingProvider":true,"codeActionProvider":{"resolveProvider":true},"textDocumentSync":{"openClose":true,"change":2}}}',
    'textDocument/diagnostic' => '{"kind":"full","items":[{"range":{"start":{"line":0,"character":6},"end":{"line":0,"character":7}},"severity":1,"message":"Type error."}]}',
    'textDocument/completion' => '{"items":[{"label":"beta","sortText":"2"},{"label":"alpha","sortText":"1","detail":"const alpha: 1"}]}',
    'textDocument/hover' => '{"contents":{"kind":"markdown","value":"const a: number"}}',
    'textDocument/definition' => '[{"uri":"file:///p/other.ts","range":{"start":{"line":4,"character":2},"end":{"line":4,"character":3}}}]',
    'textDocument/rename' => '{"changes":{"file:///p/other.ts":[{"range":{"start":{"line":0,"character":6},"end":{"line":0,"character":7}},"newText":"renamed"}]}}',
    'textDocument/formatting' => '[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":"  "}]',
    'textDocument/codeAction' => '[{"title":"Fix it","data":1}]',
    'codeAction/resolve' => '{"title":"Fix it","edit":{"changes":{"file:///p/other.ts":[{"range":{"start":{"line":2,"character":0},"end":{"line":2,"character":0}},"newText":"fixed"}]}}}',
    'shutdown' => 'null',
);
sub say_json { my ($json) = @_; print "Content-Length: " . length($json) . "\r\n\r\n$json"; }
my $buffer = '';
while (sysread(STDIN, my $chunk, 65536)) {
    open(my $log, '>>', 'received'); print $log $chunk; close $log;
    $buffer .= $chunk;
    while ($buffer =~ s/^.*?\{"id":(\d+),"jsonrpc":"2\.0","method":"([^"]+)"//s) {
        my ($id, $method) = ($1, $2);
        say_json(qq({"jsonrpc":"2.0","id":$id,"result":$reply{$method}})) if exists $reply{$method};
        if ($method eq 'initialize') {
            say_json('{"jsonrpc":"2.0","id":"ts1","method":"client/registerCapability","params":{}}');
            say_json('{"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":"file:///p/pushed.ts","diagnostics":[]}}');
            say_json('{"jsonrpc":"2.0","id":"r1","method":"workspace/diagnostic/refresh"}');
        }
    }
}
"#;

    fn fake_server(_: Kind, servers: &Path) -> Result<PathBuf, String> {
        let program = servers.join("server");
        fs::write(&program, FAKE_SERVER).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        Ok(program)
    }

    fn frames(
        servers: &mut LanguageServers,
        files: &mut [OpenFile],
        done: impl Fn(&[OpenFile]) -> bool,
    ) {
        let ctx = egui::Context::default();
        let started = Instant::now();
        loop {
            servers.begin(&ctx);
            servers.sync(&ctx, files);
            servers.end(&ctx);
            if done(files) {
                return;
            }
            assert!(started.elapsed() < Duration::from_secs(10), "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn servers(dir: &Path, install: Install) -> LanguageServers {
        let mut servers = LanguageServers::new(dir.to_path_buf());
        servers.install = install;
        servers
    }

    fn open(dir: &Path, name: &str) -> OpenFile {
        fs::create_dir_all(dir.join(".git")).unwrap();
        let path = dir.join(name);
        fs::write(&path, "const a: number = 'x';\n").unwrap();
        OpenFile::open(path, name.into()).unwrap()
    }

    fn received(dir: &Path, until: &str) -> String {
        let started = Instant::now();
        loop {
            let sent = fs::read_to_string(dir.join("received")).unwrap_or_default();
            if sent.contains(until) || started.elapsed() > Duration::from_secs(5) {
                return sent;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn an_open_file_gets_the_servers_problems() {
        let dir = fixture("lsp-problems");
        let mut servers = servers(&dir, fake_server);
        let mut files = vec![open(&dir, "a.ts"), open(&dir, "notes.txt")];
        frames(&mut servers, &mut files, |files| {
            !files[0].diagnostics.is_empty()
        });
        let found = &files[0].diagnostics[0];
        assert_eq!((found.source, found.severity), ("ts", Severity::Error));
        assert_eq!((found.line, found.columns.clone()), (0, Some(6..7)));
        assert!(files[1].diagnostics.is_empty());
        assert_eq!(files[0].triggers.as_deref(), Some(&['.', '>'][..]));

        let listed = servers.statuses();
        assert_eq!(listed.len(), 1);
        assert_eq!(
            (listed[0].kind, listed[0].root.as_path()),
            (Kind::TypeScript, dir.as_path())
        );
        assert_eq!(listed[0].state, "Running, 1 file open");
        assert!(listed[0].pid.is_some());
        servers.restart(Kind::TypeScript, &dir);
        assert!(servers.statuses().is_empty());
        files[0].diagnostics.clear();
        frames(&mut servers, &mut files, |files| {
            !files[0].diagnostics.is_empty()
        });
        assert_ne!(servers.statuses()[0].pid, listed[0].pid);

        files.remove(0);
        frames(&mut servers, &mut files, |_| true);
        drop(servers);
        let started = Instant::now();
        let sent = loop {
            let sent = received(&dir, "\"exit\"");
            if sent.matches("\"exit\"").count() == 2 || started.elapsed() > Duration::from_secs(5) {
                break sent;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let at = |part: &str, last: bool| {
            let found = if last {
                sent.rfind(part)
            } else {
                sent.find(part)
            };
            found.unwrap_or_else(|| panic!("{part} missing in {sent}"))
        };
        let opening = [
            "\"initialize\"",
            "\"initialized\"",
            "textDocument/didOpen",
            "textDocument/diagnostic",
        ];
        assert!(opening.map(|part| at(part, false)).is_sorted());
        let closing = ["textDocument/didClose", "\"shutdown\"", "\"exit\""];
        assert!(closing.map(|part| at(part, true)).is_sorted());
        at("\"id\":\"ts1\",\"jsonrpc\":\"2.0\",\"result\":null", false);
        assert!(sent.contains(r#"{"id":"r1","jsonrpc":"2.0","result":null}"#));
        assert!(sent.matches("textDocument/diagnostic").count() >= 2);
        assert!(!sent.contains("notes.txt"));
    }

    #[test]
    fn questions_are_answered_after_the_latest_text_is_sent() {
        let dir = fixture("lsp-questions");
        let mut servers = servers(&dir, fake_server);
        let mut files = vec![open(&dir, "a.ts")];
        frames(&mut servers, &mut files, |files| {
            files[0].triggers.is_some()
        });

        files[0].set_text("const a: number = b.\n");
        files[0].ask = Some(Ask::Completion(20));
        frames(&mut servers, &mut files, |files| files[0].answer.is_some());
        let Some(Answer::Completion { at, items }) = files[0].answer.take() else {
            panic!("expected completions");
        };
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!((at, labels), (20, vec!["alpha", "beta"]));

        files[0].ask = Some(Ask::Hover(6));
        frames(&mut servers, &mut files, |files| files[0].answer.is_some());
        let hover = Answer::Hover {
            at: 6,
            text: "const a: number".into(),
        };
        assert_eq!(files[0].answer.take(), Some(hover));

        files[0].ask = Some(Ask::Definition(6));
        frames(&mut servers, &mut files, |files| files[0].answer.is_some());
        let Some(Answer::Definition(found)) = files[0].answer.take() else {
            panic!("expected a definition");
        };
        assert_eq!(
            (found[0].path.as_path(), found[0].line),
            (Path::new("/p/other.ts"), 4)
        );

        files[0].ask = Some(Ask::Rename(6, "renamed".into()));
        frames(&mut servers, &mut files, |files| files[0].answer.is_some());
        let Some(Answer::Edits(edits)) = files[0].answer.take() else {
            panic!("expected edits");
        };
        assert_eq!(edits[0].0, Path::new("/p/other.ts"));
        assert_eq!(edits[0].1[0].text, "renamed");

        files[0].ask = Some(Ask::Format);
        frames(&mut servers, &mut files, |files| files[0].answer.is_some());
        let Some(Answer::Edits(edits)) = files[0].answer.take() else {
            panic!("expected formatting edits");
        };
        assert_eq!(edits[0].0, files[0].path);
        assert_eq!(edits[0].1.len(), 1);

        files[0].ask = Some(Ask::Actions(0, 5));
        frames(&mut servers, &mut files, |files| files[0].answer.is_some());
        let Some(Answer::Actions(found)) = files[0].answer.take() else {
            panic!("expected actions");
        };
        assert_eq!(
            (found[0].title.as_str(), &found[0].edits),
            ("Fix it", &None)
        );
        files[0].ask = Some(Ask::Resolve(found[0].clone()));
        frames(&mut servers, &mut files, |files| files[0].answer.is_some());
        let Some(Answer::Edits(edits)) = files[0].answer.take() else {
            panic!("expected the action's edits");
        };
        assert_eq!(edits[0].1[0].text, "fixed");

        let sent = received(&dir, "codeAction/resolve");
        let changed = sent.find("textDocument/didChange").unwrap();
        let asked = sent.find("textDocument/completion").unwrap();
        assert!(changed < asked);
        assert!(sent.contains(r#""position":{"character":20,"line":0}"#));
        assert!(sent.contains(r#""contentChanges":[{"range":{"end":{"character":22,"line":0},"start":{"character":18,"line":0}},"text":"b."}]"#));
    }

    #[test]
    fn a_failed_install_shows_as_a_problem_once() {
        let dir = fixture("lsp-install-fails");
        let mut servers = servers(&dir, |_, _| Err("no network".into()));
        let mut files = vec![open(&dir, "a.php")];
        files[0].ask = Some(Ask::Hover(0));
        frames(&mut servers, &mut files, |files| {
            !files[0].diagnostics.is_empty()
        });
        frames(&mut servers, &mut files, |_| true);
        assert_eq!(files[0].diagnostics.len(), 1);
        assert_eq!(
            files[0].diagnostics[0].message,
            "php couldn't run: no network"
        );
        assert_eq!(files[0].ask, None);
    }

    #[test]
    fn each_language_goes_to_its_own_server() {
        let kind = |name: &str| Kind::of(Path::new(name));
        assert_eq!(kind("a.TSX"), Some((Kind::TypeScript, "typescriptreact")));
        assert_eq!(kind("a.mjs"), Some((Kind::TypeScript, "javascript")));
        assert_eq!(kind("a.php"), Some((Kind::Php, "php")));
        assert_eq!(kind("a.vue"), None);
        assert_eq!(kind("Makefile"), None);
    }

    #[test]
    fn the_project_root_is_the_repository_or_the_files_folder() {
        let dir = fixture("lsp-root");
        fs::create_dir_all(dir.join("repo/.git")).unwrap();
        fs::create_dir_all(dir.join("repo/src/deep")).unwrap();
        assert_eq!(
            project_root(&dir.join("repo/src/deep/a.ts")),
            dir.join("repo")
        );
        let loose = std::env::temp_dir().join("claude-tyme-no-repo-here/a.ts");
        assert_eq!(project_root(&loose), loose.parent().unwrap());
    }

    #[test]
    fn a_php_server_is_told_about_packages_nested_in_the_project() {
        let dir = fixture("lsp-nested-packages");
        fs::create_dir_all(dir.join(".git")).unwrap();
        for part in ["themes/a", "plugins/b"] {
            fs::create_dir_all(dir.join(part).join("vendor")).unwrap();
            fs::create_dir_all(dir.join(part).join("src")).unwrap();
            fs::write(dir.join(part).join("vendor/autoload.php"), "<?php").unwrap();
            fs::write(dir.join(part).join("src/x.php"), "<?php\n").unwrap();
        }
        fs::create_dir_all(dir.join("vendor")).unwrap();
        fs::write(dir.join("vendor/autoload.php"), "<?php").unwrap();
        let theme = dir.join("themes/a/src/x.php");
        fs::create_dir_all(dir.join("themes/vendor")).unwrap();
        fs::write(dir.join("themes/vendor/autoload.php"), "<?php").unwrap();
        assert_eq!(nested_packages(&theme, &dir), [dir.join("themes/a/vendor")]);
        assert!(nested_packages(&dir.join("index.php"), &dir).is_empty());

        let mut servers = servers(&dir, fake_server);
        let open = |path: PathBuf| OpenFile::open(path, "x.php".into()).unwrap();
        let mut files = vec![open(theme)];
        frames(&mut servers, &mut files, |files| {
            files[0].triggers.is_some()
        });
        let config = |started: &str| {
            let folder = started.lines().last().unwrap().to_owned();
            fs::read_to_string(Path::new(&folder).join("phpantom_lsp/.phpantom.toml")).unwrap()
        };
        let started = fs::read_to_string(dir.join("started")).unwrap();
        assert_eq!(started.lines().count(), 1);
        let expected = format!(
            "[indexing]\ninclude = [\"{}\"]\n",
            dir.join("themes/a/vendor").display()
        );
        assert_eq!(config(&started), expected);

        files.push(open(dir.join("plugins/b/src/x.php")));
        files[1].triggers = None;
        frames(&mut servers, &mut files, |files| {
            files[1].triggers.is_some()
        });
        let started = fs::read_to_string(dir.join("started")).unwrap();
        assert_eq!(started.lines().count(), 2);
        assert!(config(&started).contains("plugins/b/vendor"));
        assert!(config(&started).contains("themes/a/vendor"));
        frames(&mut servers, &mut files, |_| true);
        assert_eq!(
            fs::read_to_string(dir.join("started"))
                .unwrap()
                .lines()
                .count(),
            2
        );
    }
}
