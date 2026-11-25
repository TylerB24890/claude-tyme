pub mod install;
pub mod protocol;
pub mod server;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui;

use crate::editor::diagnostics::{self, Diagnostic};
use crate::editor::open_file::OpenFile;
use crate::editor::project_tool;
use crate::tab::in_background;
use protocol::{diagnostic_request, did_change, did_close, did_open};
use server::Server;

const SOURCE: &str = "ts";
const SERVER_ARGS: [&str; 2] = ["--lsp", "--stdio"];
const SETTLE: Duration = Duration::from_millis(300);
const IDLE: Duration = Duration::from_secs(60);

type Install = fn(&Path) -> Result<PathBuf, String>;

struct Running {
    server: Server,
    /// Each open document and the revision the server last received.
    documents: HashMap<PathBuf, u64>,
    /// Diagnostic requests still waiting for their answer.
    asked: HashMap<u64, PathBuf>,
    idle_since: Option<Instant>,
}

enum Slot {
    Installing(Receiver<Result<PathBuf, String>>),
    Running(Running),
    Failed(String),
}

/// One TypeScript server per project, shared by every tab. It starts when a JavaScript or TypeScript file of that project is first open and stops after none has been for a while.
pub struct LanguageServers {
    servers_dir: PathBuf,
    install: Install,
    slots: HashMap<PathBuf, Slot>,
    roots: HashMap<PathBuf, PathBuf>,
    fresh: Vec<(PathBuf, Vec<Diagnostic>)>,
    seen: HashSet<PathBuf>,
}

impl LanguageServers {
    pub fn new(servers_dir: PathBuf) -> LanguageServers {
        LanguageServers {
            servers_dir,
            install: install::install,
            slots: HashMap::new(),
            roots: HashMap::new(),
            fresh: Vec::new(),
            seen: HashSet::new(),
        }
    }

    /// Call once per frame before `sync`: collects the servers' answers and starts the ones that finished installing.
    pub fn begin(&mut self, ctx: &egui::Context) {
        self.fresh.clear();
        self.seen.clear();
        for (root, slot) in &mut self.slots {
            let next = match slot {
                Slot::Installing(program) => match program.try_recv() {
                    Ok(Ok(program)) => Some(start(&program, root, ctx)),
                    Ok(Err(reason)) => Some(Slot::Failed(reason)),
                    Err(TryRecvError::Disconnected) => {
                        Some(Slot::Failed("the install stopped".into()))
                    }
                    Err(TryRecvError::Empty) => None,
                },
                Slot::Running(running) => {
                    let (messages, alive) = running.server.poll();
                    for message in messages {
                        let id = message.get("id").and_then(serde_json::Value::as_u64);
                        let asked = id.and_then(|id| running.asked.remove(&id));
                        if let Some(path) = asked
                            && let Some(found) = protocol::diagnostics(&message, SOURCE)
                        {
                            self.fresh.push((path, found));
                        }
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
        for file in files {
            let Some(language) = language_id(&file.path) else {
                continue;
            };
            let root = self
                .roots
                .entry(file.path.clone())
                .or_insert_with(|| project_root(&file.path))
                .clone();
            let slot = self.slots.entry(root).or_insert_with(|| {
                let (ctx, install, servers_dir) =
                    (ctx.clone(), self.install, self.servers_dir.clone());
                Slot::Installing(in_background(move || {
                    let program = install(&servers_dir);
                    ctx.request_repaint();
                    program
                }))
            });
            self.seen.insert(file.path.clone());
            match slot {
                Slot::Installing(_) => {}
                Slot::Failed(reason) => {
                    if !file.diagnostics.iter().any(|found| found.source == SOURCE) {
                        let failure = Diagnostic::failure(SOURCE, reason);
                        diagnostics::replace(&mut file.diagnostics, SOURCE, vec![failure]);
                    }
                }
                Slot::Running(running) => {
                    running.send(ctx, file, language);
                    for (path, found) in &self.fresh {
                        if *path == file.path {
                            diagnostics::replace(&mut file.diagnostics, SOURCE, found.clone());
                        }
                    }
                }
            }
        }
    }

    /// Call once per frame after every `sync`: closes documents no tab has open and stops servers left with none.
    pub fn end(&mut self, ctx: &egui::Context) {
        let (seen, roots) = (&self.seen, &self.roots);
        self.slots.retain(|root, slot| {
            let Slot::Running(running) = slot else {
                return seen.iter().any(|path| roots.get(path) == Some(root));
            };
            running.documents.retain(|path, _| {
                let open = seen.contains(path);
                if !open {
                    running.server.send(did_close(path));
                }
                open
            });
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
    /// Sends the file when it is new or has changed and typing has paused, then asks for every open document's problems again, since a change in one file can add or clear problems in another.
    fn send(&mut self, ctx: &egui::Context, file: &mut OpenFile, language: &str) {
        match self.documents.get(&file.path) {
            Some(&sent) if sent == file.doc.revision() => return,
            Some(_) => {
                let waited = file.edited.elapsed();
                if waited < SETTLE {
                    ctx.request_repaint_after(SETTLE - waited);
                    return;
                }
                let change = did_change(&file.path, file.doc.revision(), file.doc.text());
                self.server.send(change);
            }
            None => {
                let open = did_open(&file.path, language, file.doc.revision(), file.doc.text());
                self.server.send(open);
            }
        }
        self.documents
            .insert(file.path.clone(), file.doc.revision());
        for path in self.documents.keys() {
            let id = self.server.next_id();
            self.server.send(diagnostic_request(id, path));
            self.asked.insert(id, path.clone());
        }
    }
}

fn start(program: &Path, root: &Path, ctx: &egui::Context) -> Slot {
    let mut command = Command::new(program);
    command.args(SERVER_ARGS);
    let ctx = ctx.clone();
    match Server::start(command, root, move || ctx.request_repaint()) {
        Ok(server) => Slot::Running(Running {
            server,
            documents: HashMap::new(),
            asked: HashMap::new(),
            idle_since: None,
        }),
        Err(err) => Slot::Failed(err.to_string()),
    }
}

/// The id the protocol uses for the file's language, for the files the TypeScript server understands.
fn language_id(file: &Path) -> Option<&'static str> {
    Some(match project_tool::extension(file)?.as_str() {
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "typescriptreact",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "javascriptreact",
        _ => return None,
    })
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
    use protocol::write_message;
    use serde_json::json;
    use server::FIRST_REQUEST_ID;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    /// Stands in for the server: it prints prepared answers, then records everything it is sent.
    fn fake_server(servers: &Path) -> Result<PathBuf, String> {
        let mut answers = Vec::new();
        let problem = json!({
            "range": { "start": { "line": 0, "character": 6 }, "end": { "line": 0, "character": 7 } },
            "severity": 1,
            "message": "Type 'string' is not assignable to type 'number'."
        });
        for answer in [
            json!({ "jsonrpc": "2.0", "id": 1, "result": { "capabilities": {} } }),
            json!({ "jsonrpc": "2.0", "id": "ts1", "method": "client/registerCapability", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": FIRST_REQUEST_ID, "result": { "kind": "full", "items": [problem] } }),
        ] {
            write_message(&mut answers, &answer).unwrap();
        }
        fs::write(servers.join("answers"), answers).unwrap();
        let program = servers.join("server");
        let script = "#!/bin/sh\ncd \"$(dirname \"$0\")\"\ncat answers\ncat > received\n";
        fs::write(&program, script).unwrap();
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

        files.remove(0);
        frames(&mut servers, &mut files, |_| true);
        drop(servers);
        let received = dir.join("received");
        let started = Instant::now();
        let sent = loop {
            let sent = fs::read_to_string(&received).unwrap_or_default();
            if sent.contains("\"exit\"") || started.elapsed() > Duration::from_secs(5) {
                break sent;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let order: Vec<usize> = [
            "\"initialize\"",
            "\"initialized\"",
            "textDocument/didOpen",
            "textDocument/diagnostic",
            "\"id\":\"ts1\",\"jsonrpc\":\"2.0\",\"result\":null",
            "textDocument/didClose",
            "\"shutdown\"",
            "\"exit\"",
        ]
        .iter()
        .map(|part| {
            sent.find(part)
                .unwrap_or_else(|| panic!("{part} missing in {sent}"))
        })
        .collect();
        assert!(order[..4].is_sorted() && order[5..].is_sorted());
        assert!(!sent.contains("notes.txt"));
    }

    #[test]
    fn a_failed_install_shows_as_a_problem_once() {
        let dir = fixture("lsp-install-fails");
        let mut servers = servers(&dir, |_| Err("no network".into()));
        let mut files = vec![open(&dir, "a.js")];
        frames(&mut servers, &mut files, |files| {
            !files[0].diagnostics.is_empty()
        });
        frames(&mut servers, &mut files, |_| true);
        assert_eq!(files[0].diagnostics.len(), 1);
        assert_eq!(
            files[0].diagnostics[0].message,
            "ts couldn't run: no network"
        );
    }

    #[test]
    fn language_ids_cover_javascript_and_typescript_only() {
        assert_eq!(language_id(Path::new("a.TSX")), Some("typescriptreact"));
        assert_eq!(language_id(Path::new("a.mjs")), Some("javascript"));
        assert_eq!(language_id(Path::new("a.php")), None);
        assert_eq!(language_id(Path::new("Makefile")), None);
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
        let loose = std::env::temp_dir().join("tyme-term-no-repo-here/a.ts");
        assert_eq!(project_root(&loose), loose.parent().unwrap());
    }
}
