use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::ops::DerefMut;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, OnResize, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty::{self, Pty};
use alacritty_terminal::vte::ansi::{ClearMode, Handler, Processor};

use crate::terminal::signals::{Signal, SignalScanner, parse_claude_event};

pub type Waker = Arc<dyn Fn() + Send + Sync>;

const KILL_AFTER: Duration = Duration::from_secs(2);
const EXIT_POLL: Duration = Duration::from_millis(20);
const EVENTS_POLL_MS: i32 = 500;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct GridSize {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows as usize
    }

    fn screen_lines(&self) -> usize {
        self.rows as usize
    }

    fn columns(&self) -> usize {
        self.cols as usize
    }
}

impl From<GridSize> for WindowSize {
    fn from(size: GridSize) -> WindowSize {
        WindowSize {
            num_lines: size.rows,
            num_cols: size.cols,
            cell_width: size.cell_width,
            cell_height: size.cell_height,
        }
    }
}

pub struct Listener {
    events: Sender<Event>,
    waker: Waker,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let _ = self.events.send(event);
        (self.waker)();
    }
}

pub struct Emulator {
    pub term: Term<Listener>,
    processor: Processor,
}

pub struct Session {
    emulator: Arc<FairMutex<Emulator>>,
    pty: Pty,
    input: Sender<Vec<u8>>,
    events: Receiver<Event>,
    signals: Receiver<Signal>,
}

impl Session {
    /// Shell marks are read from the terminal output when they carry `token`; Claude's hook events from the `claude_events` FIFO, when there is one.
    pub fn spawn(
        options: &tty::Options,
        size: GridSize,
        waker: Waker,
        token: &str,
        claude_events: &Path,
    ) -> io::Result<Session> {
        let pty = tty::new(options, size.into(), 0)?;
        set_blocking(pty.file())?;

        let (event_tx, events) = mpsc::channel();
        let listener = Listener {
            events: event_tx.clone(),
            waker: waker.clone(),
        };
        let emulator = Arc::new(FairMutex::new(Emulator {
            term: Term::new(Config::default(), &size, listener),
            processor: Processor::new(),
        }));

        let reader = pty.file().try_clone()?;
        let reader_emulator = emulator.clone();
        let (signal_tx, signals) = mpsc::channel();
        if let Ok(fifo) = OpenOptions::new()
            .read(true)
            .write(true)
            .open(claude_events)
        {
            let path = claude_events.to_path_buf();
            let (signals, waker) = (signal_tx.clone(), waker.clone());
            thread::spawn(move || read_claude_events(fifo, &path, signals, waker));
        }
        let scanner = SignalScanner::new(token);
        thread::spawn(move || {
            read_loop(reader, reader_emulator, event_tx, signal_tx, scanner, waker)
        });

        let writer = pty.file().try_clone()?;
        let (input, input_rx) = mpsc::channel();
        thread::spawn(move || write_loop(writer, input_rx));

        Ok(Session {
            emulator,
            pty,
            input,
            events,
            signals,
        })
    }

    /// Dropping a `Pty` waits for the child to exit, which a process that ignores SIGHUP never does, so it gets SIGKILL after a grace period.
    /// The shell's descendants are gathered first: once the shell is gone, launchd adopts them and they would outlive the app.
    pub fn close(self) -> JoinHandle<()> {
        thread::spawn(move || {
            let pid = self.pty.child().id() as libc::pid_t;
            let tree = descendants(pid);
            for &each in tree.iter().chain([&pid]) {
                unsafe { libc::kill(each, libc::SIGHUP) };
            }
            let deadline = Instant::now() + KILL_AFTER;
            while !exited(pid) || tree.iter().any(|&each| unsafe { libc::kill(each, 0) } == 0) {
                if Instant::now() >= deadline {
                    for &each in tree.iter().chain([&pid]) {
                        unsafe { libc::kill(each, libc::SIGKILL) };
                    }
                    break;
                }
                thread::sleep(EXIT_POLL);
            }
            drop(self);
        })
    }

    pub fn write(&self, bytes: Vec<u8>) {
        let _ = self.input.send(bytes);
    }

    pub fn resize(&mut self, size: GridSize) {
        self.emulator.lock().term.resize(size);
        self.pty.on_resize(size.into());
    }

    /// Claude repaints every visible row after a resize but never clears scrollback, so reflowing the rows it is about to repaint leaves a stale copy in history.
    /// The screen is blanked first, and rows the resize pulls down from history are scrolled back up, so only Claude's repaint lands on screen.
    pub fn resize_for_repaint(&mut self, size: GridSize) {
        let mut emulator = self.emulator.lock();
        let term = &mut emulator.term;

        if term.mode().contains(TermMode::ALT_SCREEN) {
            term.resize(size);
        } else {
            term.goto(0, 0);
            term.clear_screen(ClearMode::Below);
            term.resize(size);

            let pulled = (0..term.screen_lines())
                .rev()
                .find(|&line| !term.grid()[Line(line as i32)].is_clear());
            if let Some(last) = pulled {
                term.scroll_up(last + 1);
                term.goto(0, 0);
            }
        }

        drop(emulator);
        self.pty.on_resize(size.into());
    }

    pub fn emulator(&self) -> impl DerefMut<Target = Emulator> + '_ {
        self.emulator.lock()
    }

    pub fn screen_text(&self) -> String {
        let term = &self.emulator.lock().term;
        let end = Point::new(Line(term.screen_lines() as i32 - 1), term.last_column());
        term.bounds_to_string(Point::new(Line(0), Column(0)), end)
    }

    pub fn events(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }

    pub fn signals(&self) -> Vec<Signal> {
        self.signals.try_iter().collect()
    }

    pub fn flush_sync_timeout(&self) -> Option<Instant> {
        let mut emulator = self.emulator.lock();
        let Emulator { term, processor } = &mut *emulator;
        let deadline = processor.sync_timeout().sync_timeout()?;
        if Instant::now() < deadline {
            return Some(deadline);
        }
        processor.stop_sync(term);
        None
    }
}

fn read_loop(
    mut file: File,
    emulator: Arc<FairMutex<Emulator>>,
    events: Sender<Event>,
    signals: Sender<Signal>,
    mut scanner: SignalScanner,
    waker: Waker,
) {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let mut emulator = emulator.lock();
                let Emulator { term, processor } = &mut *emulator;
                processor.advance(term, &buf[..n]);
                drop(emulator);
                for signal in scanner.scan(&buf[..n]) {
                    let _ = signals.send(signal);
                }
                waker();
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let _ = events.send(Event::Exit);
    waker();
}

/// The FIFO is opened for writing as well as reading, so it never reports an end; the loop stops once the FIFO is removed with the tab's session folder.
fn read_claude_events(mut fifo: File, path: &Path, signals: Sender<Signal>, waker: Waker) {
    let mut pending = Vec::new();
    let mut buf = [0u8; 4096];
    while path.exists() {
        let mut poll = libc::pollfd {
            fd: fifo.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        if unsafe { libc::poll(&mut poll, 1, EVENTS_POLL_MS) } <= 0 {
            continue;
        }
        let Ok(n) = fifo.read(&mut buf) else {
            continue;
        };
        pending.extend_from_slice(&buf[..n]);
        while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = pending.drain(..=end).collect();
            if let Some(signal) = parse_claude_event(&String::from_utf8_lossy(&line[..end])) {
                let _ = signals.send(signal);
            }
        }
        waker();
    }
}

fn write_loop(mut file: File, input: Receiver<Vec<u8>>) {
    for bytes in input {
        if file.write_all(&bytes).is_err() {
            break;
        }
    }
}

/// WNOWAIT leaves the child unreaped, so its pid can't be reused before `Pty`'s own wait.
fn exited(pid: libc::pid_t) -> bool {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
    let result = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, flags) };
    result != 0 || info.si_pid != 0
}

fn descendants(pid: libc::pid_t) -> Vec<libc::pid_t> {
    let mut children = [0 as libc::pid_t; 1024];
    let size = std::mem::size_of_val(&children) as libc::c_int;
    let count = unsafe { libc::proc_listchildpids(pid, children.as_mut_ptr().cast(), size) };
    children[..usize::try_from(count).unwrap_or(0)]
        .iter()
        .flat_map(|&child| std::iter::once(child).chain(descendants(child)))
        .collect()
}

/// alacritty_terminal opens the PTY non-blocking; our reader and writer threads block instead.
fn set_blocking(file: &File) -> io::Result<()> {
    let fd = file.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
