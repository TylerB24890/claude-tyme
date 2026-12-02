use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

pub const TOOL_TIMEOUT: Duration = Duration::from_secs(20);

const PHPCS_CONFIGS: [&str; 4] = [
    ".phpcs.xml",
    "phpcs.xml",
    ".phpcs.xml.dist",
    "phpcs.xml.dist",
];

const ESLINT_EXTENSIONS: [&str; 9] = ["js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts", "vue"];
const ESLINT_CONFIGS: [&str; 12] = [
    "eslint.config.js",
    "eslint.config.mjs",
    "eslint.config.cjs",
    "eslint.config.ts",
    "eslint.config.mts",
    "eslint.config.cts",
    ".eslintrc",
    ".eslintrc.js",
    ".eslintrc.cjs",
    ".eslintrc.json",
    ".eslintrc.yml",
    ".eslintrc.yaml",
];
const STYLELINT_EXTENSIONS: [&str; 3] = ["css", "scss", "less"];
const STYLELINT_CONFIGS: [&str; 10] = [
    ".stylelintrc",
    ".stylelintrc.json",
    ".stylelintrc.yaml",
    ".stylelintrc.yml",
    ".stylelintrc.js",
    ".stylelintrc.cjs",
    ".stylelintrc.mjs",
    "stylelint.config.js",
    "stylelint.config.cjs",
    "stylelint.config.mjs",
];

/// The project's ESLint for a file it checks, with the file's text read from stdin.
pub fn eslint(file: &Path, path: Option<&OsStr>) -> Option<Command> {
    if !ESLINT_EXTENSIONS.contains(&extension(file)?.as_str()) {
        return None;
    }
    let configured = |dir: &Path| has_any(dir, &ESLINT_CONFIGS) || package_has(dir, "eslintConfig");
    let mut command = command(file, "node_modules/.bin/eslint", configured, path)?;
    command
        .args(["--stdin", "--format", "json", "--stdin-filename"])
        .arg(file);
    Some(command)
}

/// The project's Stylelint for a file it checks, with the file's text read from stdin.
pub fn stylelint(file: &Path, path: Option<&OsStr>) -> Option<Command> {
    if !STYLELINT_EXTENSIONS.contains(&extension(file)?.as_str()) {
        return None;
    }
    let configured = |dir: &Path| has_any(dir, &STYLELINT_CONFIGS) || package_has(dir, "stylelint");
    let mut command = command(file, "node_modules/.bin/stylelint", configured, path)?;
    command.args(["--stdin", "--stdin-filename"]).arg(file);
    Some(command)
}

/// The folder whose code a tool runs: the outer of the one holding its program and the one holding its config.
pub fn project(command: &Command) -> PathBuf {
    let program = Path::new(command.get_program())
        .ancestors()
        .nth(3)
        .unwrap_or(Path::new("/"));
    match command.get_current_dir() {
        Some(config) if program.starts_with(config) => config.to_path_buf(),
        _ => program.to_path_buf(),
    }
}

/// The major version of the npm package installed beside a project tool's program in `node_modules/.bin`.
pub fn package_major(command: &Command, package: &str) -> Option<u64> {
    let modules = Path::new(command.get_program()).parent()?.parent()?;
    let bytes = std::fs::read(modules.join(package).join("package.json")).ok()?;
    let manifest: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    manifest
        .get("version")?
        .as_str()?
        .split('.')
        .next()?
        .parse()
        .ok()
}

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

/// A program still running after `limit` is killed with its whole process group, so a hung tool can't hold a file's save or lint forever.
pub fn run(mut command: Command, input: &str, limit: Option<Duration>) -> io::Result<Output> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = command.spawn()?;
    let group = child.id() as libc::pid_t;
    let mut stdin = child.stdin.take();
    let input = input.to_owned();
    thread::spawn(move || {
        if let Some(stdin) = &mut stdin {
            let _ = stdin.write_all(input.as_bytes());
        }
    });
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || sender.send(child.wait_with_output()));
    let output = match limit {
        Some(limit) => receiver.recv_timeout(limit).ok(),
        None => receiver.recv().ok(),
    };
    output.unwrap_or_else(|| {
        unsafe { libc::kill(-group, libc::SIGKILL) };
        Err(io::Error::new(io::ErrorKind::TimedOut, "timed out"))
    })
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
