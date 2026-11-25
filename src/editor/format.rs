use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::Command;

use super::project_tool::{self, PHPCS_CONFIGS, has_any, package_has};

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
    pub fn find(file: &Path, path: Option<&OsStr>) -> Option<Formatter> {
        let extension = project_tool::extension(file)?;
        if extension == "php" {
            let configured = |dir: &Path| has_any(dir, &PHPCS_CONFIGS);
            let mut command = project_tool::command(file, "vendor/bin/phpcbf", configured, path)?;
            let mut stdin_path = OsString::from("--stdin-path=");
            stdin_path.push(file);
            command.arg("-q").arg(stdin_path).arg("-");
            return Some(Formatter {
                tool: Tool::Phpcbf,
                command,
            });
        }
        if !PRETTIER_EXTENSIONS.contains(&extension.as_str()) {
            return None;
        }
        let configured =
            |dir: &Path| has_any(dir, &PRETTIER_CONFIGS) || package_has(dir, "prettier");
        let mut command =
            project_tool::command(file, "node_modules/.bin/prettier", configured, path)?;
        command.arg("--stdin-filepath").arg(file);
        Some(Formatter {
            tool: Tool::Prettier,
            command,
        })
    }

    pub fn run(self, text: &str) -> Result<String, String> {
        let output = project_tool::run(self.command, text).map_err(|err| err.to_string())?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fixture;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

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
