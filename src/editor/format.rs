use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::project_tool::{self, has_any, package_has};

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
    EslintFix,
    StylelintFix,
}

/// The project's tools that rewrite a file on save, run in turn: its linter's fixes first, then its formatter, as VS Code orders them.
pub struct Formatter {
    steps: Vec<(Tool, Command)>,
}

impl Formatter {
    pub fn projects(&self) -> impl Iterator<Item = PathBuf> {
        self.steps
            .iter()
            .map(|(_, command)| project_tool::project(command))
    }

    pub fn find(file: &Path, path: Option<&OsStr>) -> Option<Formatter> {
        let extension = project_tool::extension(file)?;
        if extension == "php" {
            let command = project_tool::phpcs(file, "vendor/bin/phpcbf", &["-q"], path)?;
            return Some(Formatter {
                steps: vec![(Tool::Phpcbf, command)],
            });
        }
        let mut steps = Vec::new();
        if let Some(mut command) = project_tool::eslint(file, path) {
            command.arg("--fix-dry-run");
            steps.push((Tool::EslintFix, command));
        }
        if let Some(mut command) = project_tool::stylelint(file, path)
            && project_tool::package_major(&command, "stylelint").is_some_and(|major| major >= 16)
        {
            command.arg("--fix");
            steps.push((Tool::StylelintFix, command));
        }
        if PRETTIER_EXTENSIONS.contains(&extension.as_str()) {
            let configured =
                |dir: &Path| has_any(dir, &PRETTIER_CONFIGS) || package_has(dir, "prettier");
            if let Some(mut command) =
                project_tool::command(file, "node_modules/.bin/prettier", configured, path)
            {
                command.arg("--stdin-filepath").arg(file);
                steps.push((Tool::Prettier, command));
            }
        }
        (!steps.is_empty()).then_some(Formatter { steps })
    }

    pub fn run(self, text: &str) -> Result<String, String> {
        let mut text = text.to_owned();
        for (tool, command) in self.steps {
            let output = project_tool::run(command, &text, Some(project_tool::TOOL_TIMEOUT))
                .map_err(|err| err.to_string())?;
            let stdout = String::from_utf8_lossy(&output.stdout);
            text = match accepted(tool, output.status.code(), &text, &stdout) {
                Some(rewritten) => rewritten,
                None => {
                    return Err(project_tool::first_line(&output)
                        .unwrap_or_else(|| "the formatter failed".to_owned()));
                }
            };
        }
        Ok(text)
    }
}

/// A step's rewritten text, or None when it failed. ESLint and Stylelint exit non-zero when problems are left after fixing, which still counts; ESLint only includes the text when it changed something.
fn accepted(tool: Tool, code: Option<i32>, input: &str, output: &str) -> Option<String> {
    match tool {
        Tool::EslintFix if matches!(code, Some(0 | 1)) => {
            let report: serde_json::Value = serde_json::from_str(output).ok()?;
            let fixed = report.get(0)?.get("output").and_then(|text| text.as_str());
            Some(fixed.unwrap_or(input).to_owned())
        }
        Tool::StylelintFix if matches!(code, Some(0 | 2)) => Some(output.to_owned()),
        Tool::Prettier | Tool::Phpcbf if accepts(tool, code, input, output) => {
            Some(output.to_owned())
        }
        _ => None,
    }
}

/// phpcbf exits non-zero even when it worked, and PHP can print warnings ahead of the file, so its output only counts when it starts the way the input did.
fn accepts(tool: Tool, code: Option<i32>, input: &str, output: &str) -> bool {
    match tool {
        Tool::Phpcbf => {
            let start = |text: &str| text.chars().take(2).collect::<String>();
            code.is_some_and(|code| code < 16)
                && !output.is_empty()
                && start(input) == start(output)
        }
        _ => code == Some(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{Fixture, fixture, tool};
    use std::fs;

    fn tools(formatter: &Formatter) -> Vec<Tool> {
        formatter.steps.iter().map(|(tool, _)| *tool).collect()
    }

    fn project() -> Fixture {
        let dir = fixture();
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::create_dir_all(dir.join("src")).unwrap();
        dir
    }

    #[test]
    fn prettier_needs_the_tool_and_a_config() {
        let dir = project();
        let file = dir.join("src/a.ts");
        assert!(Formatter::find(&file, None).is_none());
        tool(&dir, "node_modules/.bin/prettier", "tr a-z A-Z");
        assert!(Formatter::find(&file, None).is_none());
        fs::write(dir.join("package.json"), r#"{"prettier": {}}"#).unwrap();
        let formatter = Formatter::find(&file, None).unwrap();
        assert_eq!(tools(&formatter), [Tool::Prettier]);
        assert_eq!(formatter.run("let a;").unwrap(), "LET A;");
        assert!(Formatter::find(&dir.join("src/a.rs"), None).is_none());
    }

    #[test]
    fn the_search_stops_at_the_repository_root() {
        let outer = fixture();
        fs::write(outer.join(".prettierrc"), "{}").unwrap();
        tool(&outer, "node_modules/.bin/prettier", "cat");
        let inner = outer.join("repo");
        fs::create_dir_all(inner.join(".git")).unwrap();
        assert!(Formatter::find(&inner.join("a.js"), None).is_none());
        assert!(Formatter::find(&outer.join("a.js"), None).is_some());
    }

    #[test]
    fn a_failing_formatter_reports_its_first_error_line() {
        let dir = project();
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
        let dir = project();
        fs::write(dir.join("phpcs.xml.dist"), "").unwrap();
        tool(&dir, "vendor/bin/phpcbf", "tr a-z A-Z; exit 1");
        let file = dir.join("src/a.php");
        let formatter = Formatter::find(&file, None).unwrap();
        assert_eq!(tools(&formatter), [Tool::Phpcbf]);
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

    #[test]
    fn eslint_fixes_run_before_prettier() {
        let dir = project();
        fs::write(dir.join("eslint.config.js"), "").unwrap();
        fs::write(dir.join(".prettierrc"), "{}").unwrap();
        tool(
            &dir,
            "node_modules/.bin/eslint",
            r#"cat >/dev/null; echo '[{"output":"fixed;"}]'; exit 1"#,
        );
        tool(&dir, "node_modules/.bin/prettier", "tr a-z A-Z");
        let formatter = Formatter::find(&dir.join("src/a.js"), None).unwrap();
        assert_eq!(tools(&formatter), [Tool::EslintFix, Tool::Prettier]);
        assert!(
            formatter
                .projects()
                .all(|project| project == dir.to_path_buf())
        );
        assert_eq!(formatter.run("broken").unwrap(), "FIXED;");
    }

    #[test]
    fn eslint_with_nothing_to_fix_leaves_the_text() {
        let dir = project();
        fs::write(dir.join("eslint.config.js"), "").unwrap();
        tool(
            &dir,
            "node_modules/.bin/eslint",
            r#"cat >/dev/null; echo '[{"messages":[]}]'"#,
        );
        let formatter = Formatter::find(&dir.join("src/a.js"), None).unwrap();
        assert_eq!(formatter.run("let a;").unwrap(), "let a;");
    }

    #[test]
    fn stylelint_fixes_only_from_version_16() {
        let dir = project();
        fs::write(dir.join(".stylelintrc.json"), "{}").unwrap();
        tool(&dir, "node_modules/.bin/stylelint", "tr a-z A-Z; exit 2");
        let version = |v: &str| {
            fs::create_dir_all(dir.join("node_modules/stylelint")).unwrap();
            fs::write(
                dir.join("node_modules/stylelint/package.json"),
                format!(r#"{{"version":"{v}"}}"#),
            )
            .unwrap();
        };
        let file = dir.join("src/a.scss");
        version("15.11.0");
        assert!(Formatter::find(&file, None).is_none());
        version("16.2.1");
        let formatter = Formatter::find(&file, None).unwrap();
        assert_eq!(tools(&formatter), [Tool::StylelintFix]);
        assert_eq!(formatter.run("a {}").unwrap(), "A {}");
    }
}
