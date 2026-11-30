use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;

const PHPCS_CONFIGS: [&str; 4] = [
    ".phpcs.xml",
    "phpcs.xml",
    ".phpcs.xml.dist",
    "phpcs.xml.dist",
];

/// A tool is used only when the file's project has both the program and a config for it, so a project is never checked or rewritten by a tool it doesn't use.
pub fn command(
    file: &Path,
    program: &str,
    configured: impl Fn(&Path) -> bool,
    path: Option<&OsStr>,
) -> Option<Command> {
    let config_dir = find_up(file, configured)?;
    let program = find_up(file, |dir| dir.join(program).is_file())?.join(program);
    let mut command = Command::new(program);
    command.current_dir(config_dir);
    if let Some(path) = path {
        command.env("PATH", path);
    }
    Some(command)
}

/// phpcs and phpcbf read the file from stdin and are told its path, so the project's rules for that path apply.
pub fn phpcs(file: &Path, program: &str, args: &[&str], path: Option<&OsStr>) -> Option<Command> {
    let mut command = command(file, program, |dir| has_any(dir, &PHPCS_CONFIGS), path)?;
    let mut stdin_path = OsString::from("--stdin-path=");
    stdin_path.push(file);
    command.args(args).arg(stdin_path).arg("-");
    Some(command)
}

pub fn run(mut command: Command, input: &str) -> io::Result<Output> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let mut stdin = child.stdin.take();
    let input = input.to_owned();
    thread::spawn(move || {
        if let Some(stdin) = &mut stdin {
            let _ = stdin.write_all(input.as_bytes());
        }
    });
    child.wait_with_output()
}

/// A failed tool's reason: its first line of errors, or else of output.
pub fn first_line(output: &Output) -> Option<String> {
    let errors = String::from_utf8_lossy(&output.stderr);
    let report = String::from_utf8_lossy(&output.stdout);
    errors
        .lines()
        .chain(report.lines())
        .next()
        .map(str::to_owned)
}

pub fn has_any(dir: &Path, names: &[&str]) -> bool {
    names.iter().any(|name| dir.join(name).is_file())
}

pub fn package_has(dir: &Path, key: &str) -> bool {
    std::fs::read(dir.join("package.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|package| package.get(key).is_some())
}

pub fn extension(file: &Path) -> Option<String> {
    Some(file.extension()?.to_str()?.to_ascii_lowercase())
}

fn find_up(file: &Path, found: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    for dir in file.ancestors().skip(1) {
        if found(dir) {
            return Some(dir.to_path_buf());
        }
        if dir.join(".git").exists() {
            return None;
        }
    }
    None
}
