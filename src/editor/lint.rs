use std::ffi::OsStr;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use super::diagnostics::{Diagnostic, Severity};
use super::project_tool;

pub struct Linter {
    pub source: &'static str,
    parse: fn(&str) -> Option<Vec<Diagnostic>>,
    command: Command,
}

impl Linter {
    pub fn project(&self) -> PathBuf {
        project_tool::project(&self.command)
    }

    pub fn find(file: &Path, path: Option<&OsStr>) -> Option<Linter> {
        let extension = project_tool::extension(file)?;
        if extension == "php" {
            let command =
                project_tool::phpcs(file, "vendor/bin/phpcs", &["-q", "--report=json"], path)?;
            return Some(Linter {
                source: "phpcs",
                parse: phpcs_diagnostics,
                command,
            });
        }
        if let Some(command) = project_tool::eslint(file, path) {
            return Some(Linter {
                source: "eslint",
                parse: eslint_diagnostics,
                command,
            });
        }
        let mut command = project_tool::stylelint(file, path)?;
        command.args(["--formatter", "json"]);
        Some(Linter {
            source: "stylelint",
            parse: stylelint_diagnostics,
            command,
        })
    }

    pub fn run(self, text: &str) -> Vec<Diagnostic> {
        let output = match project_tool::run(self.command, text, Some(project_tool::TOOL_TIMEOUT)) {
            Ok(output) => output,
            Err(err) => return vec![Diagnostic::failure(self.source, &err.to_string())],
        };
        let report = String::from_utf8_lossy(&output.stdout);
        let errors = String::from_utf8_lossy(&output.stderr);
        (self.parse)(&report)
            .or_else(|| (self.parse)(&errors))
            .unwrap_or_else(|| {
                let reason = project_tool::first_line(&output);
                vec![Diagnostic::failure(
                    self.source,
                    reason.as_deref().unwrap_or("no report"),
                )]
            })
    }
}

fn eslint_diagnostics(report: &str) -> Option<Vec<Diagnostic>> {
    let report: Value = serde_json::from_str(report).ok()?;
    let messages = report.get(0)?.get("messages")?.as_array()?;
    let found = messages.iter().map(|message| {
        let (line, columns) = span(message);
        Diagnostic {
            source: "eslint",
            severity: if number(message, "severity") == Some(2) {
                Severity::Error
            } else {
                Severity::Warning
            },
            line,
            columns: Some(columns),
            message: with_rule(message, "message", "ruleId"),
        }
    });
    Some(found.collect())
}

/// Stylelint 16 writes its report to stderr and older versions to stdout, so the caller tries both. Its messages already name their rule.
fn stylelint_diagnostics(report: &str) -> Option<Vec<Diagnostic>> {
    let report: Value = serde_json::from_str(report).ok()?;
    let warnings = report.get(0)?.get("warnings")?.as_array()?;
    let found = warnings.iter().map(|warning| {
        let (line, columns) = span(warning);
        Diagnostic {
            source: "stylelint",
            severity: if warning.get("severity").and_then(Value::as_str) == Some("error") {
                Severity::Error
            } else {
                Severity::Warning
            },
            line,
            columns: Some(columns),
            message: warning
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        }
    });
    Some(found.collect())
}

fn number(entry: &Value, key: &str) -> Option<u64> {
    entry.get(key).and_then(Value::as_u64)
}

/// The zero-based line and columns of an ESLint or Stylelint entry; one running onto a later line is marked to the end of its first.
fn span(entry: &Value) -> (usize, Range<usize>) {
    let line = number(entry, "line").unwrap_or(1);
    let start = number(entry, "column").unwrap_or(1).saturating_sub(1) as usize;
    let end = match number(entry, "endColumn") {
        Some(end) if number(entry, "endLine") == Some(line) => (end as usize).saturating_sub(1),
        _ => usize::MAX,
    };
    (line.saturating_sub(1) as usize, start..end.max(start + 1))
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

    #[test]
    fn stylelint_problems_are_read_from_stderr() {
        let dir = crate::test_support::fixture();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join(".stylelintrc.json"), "{}").unwrap();
        crate::test_support::tool(
            &dir,
            "node_modules/.bin/stylelint",
            r#"cat >/dev/null; echo '[{"warnings":[{"line":2,"column":3,"endLine":2,"endColumn":8,"rule":"color-no-invalid-hex","severity":"error","text":"Unexpected invalid hex color (color-no-invalid-hex)"}]}]' >&2; exit 2"#,
        );
        let found = Linter::find(&dir.join("a.css"), None).unwrap().run("a {}");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].source, "stylelint");
        assert_eq!(found[0].line, 1);
        assert_eq!(found[0].columns, Some(2..7));
        assert_eq!(found[0].severity, Severity::Error);
        assert_eq!(
            found[0].message,
            "Unexpected invalid hex color (color-no-invalid-hex)"
        );
    }
}
