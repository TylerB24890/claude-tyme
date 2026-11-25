use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::Command;

use serde_json::Value;

use super::diagnostics::{Diagnostic, Severity};
use super::project_tool::{self, PHPCS_CONFIGS, has_any, package_has};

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

pub struct Linter {
    pub source: &'static str,
    parse: fn(&str) -> Option<Vec<Diagnostic>>,
    command: Command,
}

impl Linter {
    pub fn find(file: &Path, path: Option<&OsStr>) -> Option<Linter> {
        let extension = project_tool::extension(file)?;
        if extension == "php" {
            let configured = |dir: &Path| has_any(dir, &PHPCS_CONFIGS);
            let mut command = project_tool::command(file, "vendor/bin/phpcs", configured, path)?;
            let mut stdin_path = OsString::from("--stdin-path=");
            stdin_path.push(file);
            command
                .args(["-q", "--report=json"])
                .arg(stdin_path)
                .arg("-");
            return Some(Linter {
                source: "phpcs",
                parse: phpcs_diagnostics,
                command,
            });
        }
        if !ESLINT_EXTENSIONS.contains(&extension.as_str()) {
            return None;
        }
        let configured =
            |dir: &Path| has_any(dir, &ESLINT_CONFIGS) || package_has(dir, "eslintConfig");
        let mut command =
            project_tool::command(file, "node_modules/.bin/eslint", configured, path)?;
        command
            .args(["--stdin", "--format", "json", "--stdin-filename"])
            .arg(file);
        Some(Linter {
            source: "eslint",
            parse: eslint_diagnostics,
            command,
        })
    }

    pub fn run(self, text: &str) -> Vec<Diagnostic> {
        let output = match project_tool::run(self.command, text) {
            Ok(output) => output,
            Err(err) => return vec![Diagnostic::failure(self.source, &err.to_string())],
        };
        let report = String::from_utf8_lossy(&output.stdout);
        (self.parse)(&report).unwrap_or_else(|| {
            let errors = String::from_utf8_lossy(&output.stderr);
            let reason = errors.lines().chain(report.lines()).next();
            vec![Diagnostic::failure(
                self.source,
                reason.unwrap_or("no report"),
            )]
        })
    }
}

fn eslint_diagnostics(report: &str) -> Option<Vec<Diagnostic>> {
    let report: Value = serde_json::from_str(report).ok()?;
    let messages = report.get(0)?.get("messages")?.as_array()?;
    let number = |message: &Value, key: &str| message.get(key).and_then(Value::as_u64);
    let found = messages.iter().map(|message| {
        let line = number(message, "line").unwrap_or(1);
        let start = number(message, "column").unwrap_or(1).saturating_sub(1) as usize;
        let end = match number(message, "endColumn") {
            Some(end) if number(message, "endLine") == Some(line) => {
                (end as usize).saturating_sub(1)
            }
            _ => usize::MAX,
        };
        Diagnostic {
            source: "eslint",
            severity: if number(message, "severity") == Some(2) {
                Severity::Error
            } else {
                Severity::Warning
            },
            line: line.saturating_sub(1) as usize,
            columns: Some(start..end.max(start + 1)),
            message: with_rule(message, "message", "ruleId"),
        }
    });
    Some(found.collect())
}

/// phpcs counts a tab as several columns, so its column can't be placed in the text and the whole line is marked.
fn phpcs_diagnostics(report: &str) -> Option<Vec<Diagnostic>> {
    let report: Value = serde_json::from_str(&report[report.find('{')?..]).ok()?;
    let file = report.get("files")?.as_object()?.values().next()?;
    let found = file
        .get("messages")?
        .as_array()?
        .iter()
        .map(|message| Diagnostic {
            source: "phpcs",
            severity: if message.get("type").and_then(Value::as_str) == Some("ERROR") {
                Severity::Error
            } else {
                Severity::Warning
            },
            line: message
                .get("line")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .saturating_sub(1) as usize,
            columns: None,
            message: with_rule(message, "message", "source"),
        });
    Some(found.collect())
}

fn with_rule(message: &Value, text: &str, rule: &str) -> String {
    let text = message
        .get(text)
        .and_then(Value::as_str)
        .unwrap_or_default();
    match message.get(rule).and_then(Value::as_str) {
        Some(rule) => format!("{text} ({rule})"),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eslint_report_becomes_zero_based_ranges() {
        let report = r#"[{"filePath":"a.ts","messages":[
            {"ruleId":"eqeqeq","severity":2,"message":"Expected '==='.","line":2,"column":11,"endLine":2,"endColumn":13},
            {"ruleId":"no-var","severity":1,"message":"Unexpected var.","line":3,"column":1,"endLine":5,"endColumn":2},
            {"ruleId":null,"fatal":true,"severity":2,"message":"Parsing error"}
        ]}]"#;
        let found = eslint_diagnostics(report).unwrap();
        assert_eq!(found[0].line, 1);
        assert_eq!(found[0].columns, Some(10..12));
        assert_eq!(found[0].severity, Severity::Error);
        assert_eq!(found[0].message, "Expected '==='. (eqeqeq)");
        assert_eq!(found[1].columns, Some(0..usize::MAX));
        assert_eq!(found[1].severity, Severity::Warning);
        assert_eq!(
            (found[2].line, found[2].message.as_str()),
            (0, "Parsing error")
        );
        assert!(eslint_diagnostics("Oops, something went wrong").is_none());
    }

    #[test]
    fn phpcs_report_is_read_past_any_leading_output() {
        let report = "E 1 / 1 (100%)\n\n{\"totals\":{},\"files\":{\"a.php\":{\"messages\":[{\"message\":\"Missing file doc comment\",\"source\":\"Squiz.Commenting.FileComment.Missing\",\"type\":\"ERROR\",\"line\":1,\"column\":1},{\"message\":\"Unused\",\"source\":\"X.Y\",\"type\":\"WARNING\",\"line\":4,\"column\":9}]}}}";
        let found = phpcs_diagnostics(report).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(
            found[0].message,
            "Missing file doc comment (Squiz.Commenting.FileComment.Missing)"
        );
        assert_eq!((found[1].line, found[1].severity), (3, Severity::Warning));
        assert_eq!(found[1].columns, None);
        assert!(phpcs_diagnostics("ERROR: the standard is not installed").is_none());
    }
}
