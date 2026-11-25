use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

const PRETTIER_EXTENSIONS: [&str; 15] = [
    "js", "jsx", "mjs", "cjs", "ts", "tsx", "css", "scss", "less", "json", "html", "vue", "yaml",
    "yml", "md",
];
const PRETTIER_CONFIGS: [&str; 12] = [
    ".prettierrc",
    ".prettierrc.json",
    ".prettierrc.yaml",
    ".prettierrc.yml",
    ".prettierrc.toml",
    ".prettierrc.js",
    ".prettierrc.cjs",
    ".prettierrc.mjs",
    "prettier.config.js",
    "prettier.config.cjs",
    "prettier.config.mjs",
    "prettier.config.ts",
];
const PHPCS_CONFIGS: [&str; 4] = [
    ".phpcs.xml",
    "phpcs.xml",
    ".phpcs.xml.dist",
    "phpcs.xml.dist",
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tool {
    Prettier,
    Phpcbf,
}

pub struct Formatter {
    tool: Tool,
    command: Command,
}

impl Formatter {
    /// A formatter is used only when the file's project has both the tool and a config for it, so saving never reformats a file its project doesn't format.
    pub fn find(file: &Path, path: Option<&OsStr>) -> Option<Formatter> {
        let extension = file.extension()?.to_str()?.to_ascii_lowercase();
        let (tool, program, config_dir) = if extension == "php" {
            let config = find_up(file, |dir| has_any(dir, &PHPCS_CONFIGS))?;
            (Tool::Phpcbf, "vendor/bin/phpcbf", config)
        } else if PRETTIER_EXTENSIONS.contains(&extension.as_str()) {
            let config = find_up(file, |dir| {
                has_any(dir, &PRETTIER_CONFIGS) || package_configures_prettier(dir)
            })?;
            (Tool::Prettier, "node_modules/.bin/prettier", config)
        } else {
            return None;
        };
        let program = find_up(file, |dir| dir.join(program).is_file())?.join(program);
        let mut command = Command::new(program);
        match tool {
            Tool::Prettier => command.arg("--stdin-filepath").arg(file),
            Tool::Phpcbf => {
                let mut stdin_path = OsString::from("--stdin-path=");
                stdin_path.push(file);
                command.arg(stdin_path).arg("-")
            }
        };
        command.current_dir(config_dir);
        if let Some(path) = path {
            command.env("PATH", path);
        }
        Some(Formatter { tool, command })
    }

    pub fn run(mut self, text: &str) -> Result<String, String> {
        self.command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = self.command.spawn().map_err(|err| err.to_string())?;
        let mut stdin = child.stdin.take();
        let input = text.to_owned();
        thread::spawn(move || {
            if let Some(stdin) = &mut stdin {
                let _ = stdin.write_all(input.as_bytes());
            }
        });
        let output = child.wait_with_output().map_err(|err| err.to_string())?;
        let formatted = String::from_utf8_lossy(&output.stdout);
        if accepts(self.tool, output.status.code(), text, &formatted) {
            return Ok(formatted.into_owned());
        }
        let errors = String::from_utf8_lossy(&output.stderr);
        let reason = errors.lines().chain(formatted.lines()).next();
        Err(reason.unwrap_or("the formatter failed").to_owned())
    }
}

/// phpcbf exits non-zero even when it worked, and PHP can print warnings ahead of the file, so its output only counts when it starts the way the input did.
fn accepts(tool: Tool, code: Option<i32>, input: &str, output: &str) -> bool {
    match tool {
        Tool::Prettier => code == Some(0),
        Tool::Phpcbf => {
            let start = |text: &str| text.chars().take(2).collect::<String>();
            code.is_some_and(|code| code < 16)
                && !output.is_empty()
                && start(input) == start(output)
        }
    }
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

fn has_any(dir: &Path, names: &[&str]) -> bool {
    names.iter().any(|name| dir.join(name).is_file())
}

fn package_configures_prettier(dir: &Path) -> bool {
    std::fs::read(dir.join("package.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|package| package.get("prettier").is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fixture;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    fn tool(dir: &Path, program: &str, script: &str) {
        let path = dir.join(program);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn project(name: &str) -> PathBuf {
        let dir = fixture(name);
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::create_dir_all(dir.join("src")).unwrap();
        dir
    }

    #[test]
    fn prettier_needs_the_tool_and_a_config() {
        let dir = project("format-prettier");
        let file = dir.join("src/a.ts");
        assert!(Formatter::find(&file, None).is_none());
        tool(&dir, "node_modules/.bin/prettier", "tr a-z A-Z");
        assert!(Formatter::find(&file, None).is_none());
        fs::write(dir.join("package.json"), r#"{"prettier": {}}"#).unwrap();
        let formatter = Formatter::find(&file, None).unwrap();
        assert_eq!(formatter.tool, Tool::Prettier);
        assert_eq!(formatter.run("let a;").unwrap(), "LET A;");
        assert!(Formatter::find(&dir.join("src/a.rs"), None).is_none());
    }

    #[test]
    fn the_search_stops_at_the_repository_root() {
        let outer = fixture("format-outer");
        fs::write(outer.join(".prettierrc"), "{}").unwrap();
        tool(&outer, "node_modules/.bin/prettier", "cat");
        let inner = outer.join("repo");
        fs::create_dir_all(inner.join(".git")).unwrap();
        assert!(Formatter::find(&inner.join("a.js"), None).is_none());
        assert!(Formatter::find(&outer.join("a.js"), None).is_some());
    }

    #[test]
    fn a_failing_formatter_reports_its_first_error_line() {
        let dir = project("format-fails");
        fs::write(dir.join(".prettierrc"), "{}").unwrap();
        tool(
            &dir,
            "node_modules/.bin/prettier",
            "cat >/dev/null; echo 'SyntaxError: nope' >&2; echo more >&2; exit 2",
        );
        let formatter = Formatter::find(&dir.join("a.js"), None).unwrap();
        assert_eq!(formatter.run("x").unwrap_err(), "SyntaxError: nope");
    }

    #[test]
    fn phpcbf_output_counts_only_when_it_looks_like_the_file() {
        let dir = project("format-phpcbf");
        fs::write(dir.join("phpcs.xml.dist"), "").unwrap();
        tool(&dir, "vendor/bin/phpcbf", "tr a-z A-Z; exit 1");
        let file = dir.join("src/a.php");
        let formatter = Formatter::find(&file, None).unwrap();
        assert_eq!(formatter.tool, Tool::Phpcbf);
        assert_eq!(formatter.run("<?php echo 1;").unwrap(), "<?PHP ECHO 1;");
        tool(
            &dir,
            "vendor/bin/phpcbf",
            "cat >/dev/null; echo 'ERROR: no standard'; exit 3",
        );
        let formatter = Formatter::find(&file, None).unwrap();
        assert_eq!(
            formatter.run("<?php echo 1;").unwrap_err(),
            "ERROR: no standard"
        );
        assert!(!accepts(
            Tool::Phpcbf,
            Some(1),
            "<?php",
            "\nDeprecated: x\n<?php"
        ));
        assert!(!accepts(Tool::Phpcbf, Some(16), "<?php", "<?php"));
    }
}
