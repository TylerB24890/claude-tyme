use std::io::{self, BufReader, BufWriter};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::protocol::{initialize, notification, read_message, reply, write_message};

const FIRST_REQUEST_ID: u64 = 3;

const INITIALIZE_ID: u64 = 1;
const SHUTDOWN_ID: u64 = 2;
const EXIT_POLL: Duration = Duration::from_millis(100);
const EXIT_POLLS: usize = 20;

pub struct Server {
    child: Option<Child>,
    pid: u32,
    /// Written on its own thread, so a server slow to read never stalls a frame.
    outgoing: Sender<Value>,
    incoming: Receiver<Value>,
    ready: bool,
    queued: Vec<Value>,
    next_id: u64,
    /// What the server said it can do, once it has answered `initialize`.
    capabilities: Value,
}

impl Server {
    pub fn start(
        mut command: Command,
        root: &Path,
        wake: impl Fn() + Send + 'static,
    ) -> io::Result<Server> {
        command
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn()?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        let (sender, incoming) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Ok(message) = read_message(&mut reader) {
                if sender.send(message).is_err() {
                    return;
                }
                wake();
            }
            drop(sender);
            wake();
        });
        let (outgoing, to_write) = mpsc::channel::<Value>();
        thread::spawn(move || {
            let mut writer = BufWriter::new(stdin);
            for message in to_write {
                if write_message(&mut writer, &message).is_err() {
                    return;
                }
            }
        });
        let server = Server {
            pid: child.id(),
            child: Some(child),
            outgoing,
            incoming,
            ready: false,
            queued: Vec::new(),
            next_id: FIRST_REQUEST_ID,
            capabilities: Value::Null,
        };
        server.write(initialize(INITIALIZE_ID, root));
        Ok(server)
    }

    /// A server ignores everything sent before it has answered `initialize`, so earlier messages wait.
    pub fn send(&mut self, message: Value) {
        if self.ready {
            self.write(message);
        } else {
            self.queued.push(message);
        }
    }

    /// True for a capability the server reported with anything but `false`. Before it has answered `initialize` nothing is supported yet.
    pub fn supports(&self, capability: &str) -> bool {
        self.capabilities
            .get(capability)
            .is_some_and(|value| *value != Value::Bool(false) && !value.is_null())
    }

    /// True when the server takes changes as ranges. Otherwise it wants the whole text each time.
    pub fn takes_ranges(&self) -> bool {
        let sync = &self.capabilities["textDocumentSync"];
        sync.get("change").unwrap_or(sync).as_u64() == Some(2)
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn ready(&self) -> bool {
        self.ready
    }

    /// The characters after which the server wants to be asked for completions.
    pub fn completion_triggers(&self) -> Vec<char> {
        let triggers = self
            .capabilities
            .pointer("/completionProvider/triggerCharacters")
            .and_then(Value::as_array);
        let first = |value: &Value| value.as_str()?.chars().next();
        triggers.into_iter().flatten().filter_map(first).collect()
    }

    /// Returns the id to build the next request with.
    pub fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id - 1
    }

    /// Returns everything the server sent, and false once it has exited. Its own requests are answered here and still passed on, since some of them are also news.
    pub fn poll(&mut self) -> (Vec<Value>, bool) {
        let mut messages = Vec::new();
        loop {
            let message = match self.incoming.try_recv() {
                Ok(message) => message,
                Err(TryRecvError::Empty) => return (messages, true),
                Err(TryRecvError::Disconnected) => return (messages, false),
            };
            let initialized = message.get("id").and_then(Value::as_u64) == Some(INITIALIZE_ID)
                && message.get("method").is_none();
            if initialized {
                self.ready = true;
                self.capabilities = message
                    .pointer("/result/capabilities")
                    .cloned()
                    .unwrap_or_default();
                self.write(notification("initialized", json!({})));
                for queued in std::mem::take(&mut self.queued) {
                    self.write(queued);
                }
            } else {
                if let Some(reply) = reply(&message) {
                    self.write(reply);
                }
                messages.push(message);
            }
        }
    }

    fn write(&self, message: Value) {
        let _ = self.outgoing.send(message);
    }
}

/// The server rejects `shutdown` and `exit` that carry a `params` field, even a null one.
impl Drop for Server {
    fn drop(&mut self) {
        self.write(json!({ "jsonrpc": "2.0", "id": SHUTDOWN_ID, "method": "shutdown" }));
        self.write(json!({ "jsonrpc": "2.0", "method": "exit" }));
        let Some(mut child) = self.child.take() else {
            return;
        };
        thread::spawn(move || {
            for _ in 0..EXIT_POLLS {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return;
                }
                thread::sleep(EXIT_POLL);
            }
            let _ = child.kill();
            let _ = child.wait();
        });
    }
}
