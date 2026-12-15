use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::editor::open_file::MAX_OPEN_BYTES;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Status {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub path: PathBuf,
    pub label: String,
    pub status: Status,
    /// The path a renamed file had before.
    pub from: Option<PathBuf>,
    /// Everything changed in the file is in the index.
    pub staged: bool,
}

/// Which of a repository's changes are listed.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum View {
    /// Since the last commit.
    #[default]
    Uncommitted,
    /// Since the branch split from the main branch.
    Branch,
    /// What the worktree at this path changed since it split from the project's own checkout.
    Worktree(PathBuf),
}

#[derive(Clone)]
pub enum Source {
    Git {
        root: PathBuf,
        view: View,
    },
    Session {
        session_dir: PathBuf,
        root: PathBuf,
        home: PathBuf,
    },
}

/// Lines added and removed across all changed files.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Totals {
    pub added: usize,
    pub removed: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineKind {
    Context,
    Added,
    Removed,
    Hunk,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiffRow {
    pub kind: LineKind,
    /// The row's line in the new file, or in the old file for a removed line. None for a hunk header.
    pub line: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Diff {
    pub text: String,
    pub rows: Vec<DiffRow>,
    /// The whole file before the change, so removed rows can be highlighted in their full context.
    pub old: String,
    /// The whole file after the change, for every other row.
    pub new: String,
}

/// Context wide enough that a diff holds every line of both files.
const WHOLE_FILES: &str = "--unified=100000000";

pub fn list(source: &Source) -> Vec<Change> {
    let mut changes = match source {
        Source::Git { root, view } => {
            let dir = work_dir(root, view);
            let dir = &dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
            let status = git(
                dir,
                &["status", "--porcelain", "-z", "--untracked-files=all"],
            )
            .map(|out| parse_status(&out, dir))
            .unwrap_or_default();

            match base(root, view) {
                Some(base) => {
                    let committed =
                        git(dir, &["diff", "--name-status", "-z", "--no-renames", &base])
                            .map(|out| parse_name_status(&out, dir))
                            .unwrap_or_default();
                    let untracked = status.into_iter().filter(|c| c.status == Status::Untracked);
                    committed.into_iter().chain(untracked).collect()
                }
                None => status,
            }
        }
        Source::Session {
            session_dir,
            root,
            home,
        } => session_changes(session_dir, root, home),
    };
    changes.sort_by(|a, b| a.label.cmp(&b.label));
    changes
}

pub fn diff(source: &Source, change: &Change) -> Diff {
    let mut diff = parse_diff(&unified(source, change, &[]));
    (diff.old, diff.new) = whole_files(&unified(source, change, &[WHOLE_FILES]));
    diff
}

fn unified(source: &Source, change: &Change, flags: &[&str]) -> String {
    let empty = Path::new("/dev/null");
    let path = change.path.as_path();
    let output = match source {
        Source::Git { root, view } => match against(root, view) {
            Some(base) if change.status != Status::Untracked => {
                let paths: Vec<_> = [Some(path), change.from.as_deref()]
                    .into_iter()
                    .flatten()
                    .map(Path::to_string_lossy)
                    .collect();
                let mut args = vec![
                    "--literal-pathspecs",
                    "diff",
                    "--no-color",
                    "--no-ext-diff",
                    "-M",
                    &base,
                ];
                args.extend_from_slice(flags);
                args.push("--");
                args.extend(paths.iter().map(AsRef::as_ref));
                git(work_dir(root, view), &args)
            }
            _ => git_diff(work_dir(root, view), flags, &[empty, path]),
        }
        .filter(|out| !out.is_empty())
        .or_else(|| staged_then_deleted(work_dir(root, view), change, flags)),
        Source::Session { session_dir, .. } => {
            let (before, after) = session_pair(session_dir, change);
            git_diff(session_dir, flags, &[&before, &after])
        }
    };
    String::from_utf8_lossy(&output.unwrap_or_default()).into_owned()
}

/// A file added to the index and then deleted from disk exists only in the index, so it is shown against the index.
fn staged_then_deleted(root: &Path, change: &Change, flags: &[&str]) -> Option<Vec<u8>> {
    if change.status != Status::Deleted {
        return None;
    }
    let path = change.path.to_string_lossy();
    let mut args = vec!["--literal-pathspecs", "diff", "--no-color", "--no-ext-diff"];
    args.extend_from_slice(flags);
    args.extend(["--", &path]);
    git(root, &args)
}

/// Local branch names, the most recently committed first; empty outside a repo.
pub fn branches(dir: &Path) -> Vec<String> {
    let refs = git(
        dir,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:lstrip=2)",
            "refs/heads",
        ],
    );
    String::from_utf8_lossy(&refs.unwrap_or_default())
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Untracked files aren't in git's numbers, so their lines are counted from disk, skipping any too large to open.
pub fn totals(source: &Source, changes: &[Change]) -> Totals {
    match source {
        Source::Git { root, view } => {
            let base = against(root, view).unwrap_or_else(|| "--cached".to_owned());
            let dir = work_dir(root, view);
            let numstat = git(dir, &["diff", "--numstat", "--no-ext-diff", &base]);
            let mut sum = parse_numstat(&String::from_utf8_lossy(&numstat.unwrap_or_default()));
            for change in changes.iter().filter(|c| c.status == Status::Untracked) {
                if fs::metadata(&change.path).is_ok_and(|meta| meta.len() <= MAX_OPEN_BYTES)
                    && let Ok(bytes) = fs::read(&change.path)
                    && !bytes.contains(&0)
                {
                    let unterminated = !bytes.is_empty() && !bytes.ends_with(b"\n");
                    sum.added +=
                        bytes.iter().filter(|b| **b == b'\n').count() + usize::from(unterminated);
                }
            }
            sum
        }
        Source::Session { session_dir, .. } => {
            let mut sum = Totals::default();
            for change in changes {
                let (before, after) = session_pair(session_dir, change);
                let numstat = git_diff(session_dir, &["--numstat"], &[&before, &after]);
                let found = parse_numstat(&String::from_utf8_lossy(&numstat.unwrap_or_default()));
                sum.added += found.added;
                sum.removed += found.removed;
            }
            sum
        }
    }
}

/// The worktrees Claude made under the project's `.claude/worktrees` folder.
pub fn worktrees(root: &Path) -> Vec<PathBuf> {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let made_in = root.join(".claude/worktrees");
    let listed = git(&root, &["worktree", "list", "--porcelain"]).unwrap_or_default();

    String::from_utf8_lossy(&listed)
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(PathBuf::from)
        .filter(|path| path.starts_with(&made_in))
        .collect()
}

/// The folder git runs in: the viewed worktree, else the project.
fn work_dir<'a>(root: &'a Path, view: &'a View) -> &'a Path {
    match view {
        View::Worktree(path) => path,
        View::Uncommitted | View::Branch => root,
    }
}

/// The commit a view's changes are measured from, when that isn't HEAD.
fn base(root: &Path, view: &View) -> Option<String> {
    match view {
        View::Uncommitted => None,
        View::Branch => branch_base(root),
        View::Worktree(path) => fork_point(path, root),
    }
}

/// What changes are measured from: the view's base when it has one and it is found, else HEAD, or None in a repository with no commits.
fn against(root: &Path, view: &View) -> Option<String> {
    base(root, view).or_else(|| {
        git(
            work_dir(root, view),
            &["rev-parse", "--verify", "-q", "HEAD"],
        )
        .map(|_| "HEAD".to_owned())
    })
}

/// The commit where a worktree split from what the project has checked out.
fn fork_point(worktree: &Path, root: &Path) -> Option<String> {
    let head = git(root, &["rev-parse", "--verify", "-q", "HEAD"]).map(text)?;
    git(worktree, &["merge-base", "HEAD", &head])
        .map(text)
        .filter(|base| !base.is_empty())
}

fn text(out: Vec<u8>) -> String {
    String::from_utf8_lossy(&out).trim().to_owned()
}

/// The commit where HEAD's branch split from the main branch: the remote's default branch, else a local main, master or trunk.
fn branch_base(root: &Path) -> Option<String> {
    let main = git(
        root,
        &["symbolic-ref", "-q", "--short", "refs/remotes/origin/HEAD"],
    )
    .map(text)
    .or_else(|| {
        ["main", "master", "trunk"]
            .into_iter()
            .find(|name| {
                git(
                    root,
                    &["rev-parse", "--verify", "-q", &format!("refs/heads/{name}")],
                )
                .is_some()
            })
            .map(str::to_owned)
    })?;
    git(root, &["merge-base", "HEAD", &main])
        .map(text)
        .filter(|base| !base.is_empty())
}

/// Entries from `git diff --name-status -z`: a status letter, then the path.
fn parse_name_status(output: &[u8], root: &Path) -> Vec<Change> {
    let fields: Vec<&[u8]> = output.split(|byte| *byte == 0).collect();
    let (pairs, _) = fields.as_chunks::<2>();
    pairs
        .iter()
        .map(|[code, path]| {
            let label = String::from_utf8_lossy(path).into_owned();
            let status = match code.first() {
                Some(b'A') => Status::Added,
                Some(b'D') => Status::Deleted,
                _ => Status::Modified,
            };
            Change {
                path: root.join(&label),
                label,
                status,
                from: None,
                staged: false,
            }
        })
        .collect()
}

pub fn parse_numstat(numstat: &str) -> Totals {
    let mut sum = Totals::default();
    for line in numstat.lines() {
        let mut fields = line.split('\t');
        if let (Some(Ok(added)), Some(Ok(removed))) = (
            fields.next().map(str::parse::<usize>),
            fields.next().map(str::parse::<usize>),
        ) {
            sum.added += added;
            sum.removed += removed;
        }
    }
    sum
}

pub fn parse_status(porcelain: &[u8], root: &Path) -> Vec<Change> {
    let mut entries = porcelain
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty());
    let mut changes = Vec::new();
    while let Some(entry) = entries.next() {
        if entry.len() < 4 {
            continue;
        }
        let code = &entry[..2];
        let label = String::from_utf8_lossy(&entry[3..]).into_owned();
        let mut from = None;
        let status = match code {
            b"??" => Status::Untracked,
            b"DD" | b"AU" | b"UD" | b"UA" | b"DU" | b"AA" | b"UU" => Status::Conflicted,
            [b'R', _] | [_, b'R'] => {
                from = entries
                    .next()
                    .map(|old| root.join(String::from_utf8_lossy(old).as_ref()));
                Status::Renamed
            }
            [b'D', _] | [_, b'D'] => Status::Deleted,
            [b'A', _] => Status::Added,
            _ => Status::Modified,
        };
        let staged = !matches!(code[0], b' ' | b'?') && code[1] == b' ';
        changes.push(Change {
            path: root.join(&label),
            label,
            status,
            from,
            staged,
        });
    }
    changes
}

pub fn parse_diff(unified: &str) -> Diff {
    if unified
        .lines()
        .take_while(|line| !line.starts_with("@@"))
        .any(|line| line.starts_with("Binary files"))
    {
        return Diff {
            text: "Binary files differ".to_owned(),
            rows: vec![DiffRow {
                kind: LineKind::Context,
                line: None,
            }],
            ..Diff::default()
        };
    }
    let mut lines = Vec::new();
    let mut rows = Vec::new();
    let mut in_hunk = false;
    let (mut old, mut new) = (0, 0);
    for line in unified.lines() {
        let (kind, text, number) = if line.starts_with("@@") {
            in_hunk = true;
            (old, new) = hunk_starts(line);
            (LineKind::Hunk, line, None)
        } else if line.starts_with("diff --git ") {
            in_hunk = false;
            continue;
        } else if !in_hunk || line.starts_with('\\') {
            continue;
        } else if let Some(rest) = line.strip_prefix('+') {
            new += 1;
            (LineKind::Added, rest, Some(new - 1))
        } else if let Some(rest) = line.strip_prefix('-') {
            old += 1;
            (LineKind::Removed, rest, Some(old - 1))
        } else {
            old += 1;
            new += 1;
            let rest = line.strip_prefix(' ').unwrap_or(line);
            (LineKind::Context, rest, Some(new - 1))
        };
        lines.push(text);
        rows.push(DiffRow { kind, line: number });
    }
    Diff {
        text: lines.join("\n"),
        rows,
        ..Diff::default()
    }
}

/// Both sides of a diff made with `WHOLE_FILES`, which are the whole files.
fn whole_files(unified: &str) -> (String, String) {
    let (mut old, mut new) = (Vec::new(), Vec::new());
    let body = unified.lines().skip_while(|line| !line.starts_with("@@"));
    for line in body.skip(1) {
        if let Some(rest) = line.strip_prefix('-') {
            old.push(rest);
        } else if let Some(rest) = line.strip_prefix('+') {
            new.push(rest);
        } else if !line.starts_with('\\') {
            let rest = line.strip_prefix(' ').unwrap_or(line);
            old.push(rest);
            new.push(rest);
        }
    }
    (old.join("\n"), new.join("\n"))
}

/// The first old and new line numbers from a hunk header such as `@@ -10,3 +12,4 @@`.
fn hunk_starts(header: &str) -> (usize, usize) {
    let start = |sign: char| {
        header
            .split_whitespace()
            .find_map(|part| part.strip_prefix(sign))
            .and_then(|range| range.split(',').next()?.parse().ok())
            .unwrap_or(1)
    };
    (start('-'), start('+'))
}

/// Git's output, or None when it fails. `diff --no-index` exits 1 when the files differ, so that counts as success.
fn git(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    let differ = args.contains(&"--no-index") && output.status.code() == Some(1);
    (output.status.success() || differ).then_some(output.stdout)
}

fn git_diff(dir: &Path, flags: &[&str], files: &[&Path; 2]) -> Option<Vec<u8>> {
    let before = files[0].to_string_lossy();
    let after = files[1].to_string_lossy();
    let mut args = vec!["diff", "--no-color", "--no-ext-diff", "--no-index"];
    args.extend_from_slice(flags);
    args.extend([before.as_ref(), after.as_ref()]);
    git(dir, &args)
}

/// What a session change is diffed between: its saved copy and the file, with a missing side read as empty.
fn session_pair(session_dir: &Path, change: &Change) -> (PathBuf, PathBuf) {
    let empty = PathBuf::from("/dev/null");
    let before = if change.status == Status::Added {
        empty.clone()
    } else {
        baseline_path(session_dir, &change.path)
    };
    let after = if change.status == Status::Deleted {
        empty
    } else {
        change.path.clone()
    };
    (before, after)
}

fn baseline_path(session_dir: &Path, path: &Path) -> PathBuf {
    session_dir.join(format!("baseline{}", path.display()))
}

/// The marker the baseline hook leaves for a file Claude created.
fn created_path(session_dir: &Path, path: &Path) -> PathBuf {
    session_dir.join(format!("created{}", path.display()))
}

fn session_changes(session_dir: &Path, root: &Path, home: &Path) -> Vec<Change> {
    let base = session_dir.join("baseline");
    let mut copies = Vec::new();
    collect_files(&base, &mut copies);
    copies
        .into_iter()
        .filter_map(|copy| {
            let path = Path::new("/").join(copy.strip_prefix(&base).ok()?);
            let created = created_path(session_dir, &path).exists();
            let status = match fs::read(&path) {
                Err(_) if created => return None,
                Err(_) => Status::Deleted,
                Ok(now) if fs::read(&copy).is_ok_and(|before| before == now) => return None,
                Ok(_) if created => Status::Added,
                Ok(_) => Status::Modified,
            };
            Some(Change {
                label: label(&path, root, home),
                path,
                status,
                from: None,
                staged: false,
            })
        })
        .collect()
}

fn collect_files(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, found);
        } else {
            found.push(path);
        }
    }
}

fn label(path: &Path, root: &Path, home: &Path) -> String {
    if let Ok(inside) = path.strip_prefix(root) {
        inside.display().to_string()
    } else if let Ok(inside) = path.strip_prefix(home) {
        format!("~/{}", inside.display())
    } else {
        path.display().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{fixture, git};

    fn kinds(diff: &Diff) -> Vec<LineKind> {
        diff.rows.iter().map(|row| row.kind).collect()
    }

    #[test]
    fn diff_rows_carry_their_line_numbers() {
        let rows = parse_diff("@@ -10,3 +10,3 @@ fn a\n a\n-b\n+c\n d\n").rows;
        let lines: Vec<Option<usize>> = rows.iter().map(|row| row.line).collect();
        assert_eq!(lines, [None, Some(10), Some(11), Some(11), Some(12)]);
    }

    fn change(path: &str, label: &str, status: Status) -> Change {
        Change {
            path: PathBuf::from(path),
            label: label.to_owned(),
            status,
            from: None,
            staged: false,
        }
    }

    #[test]
    fn parse_status_reads_z_entries() {
        let porcelain =
            b" M src/a.rs\0?? new file.txt\0D  gone.rs\0R  to.rs\0from.rs\0AM added.rs\0M  staged.rs\0UU both.rs\0";
        assert_eq!(
            parse_status(porcelain, Path::new("/r")),
            vec![
                change("/r/src/a.rs", "src/a.rs", Status::Modified),
                change("/r/new file.txt", "new file.txt", Status::Untracked),
                Change {
                    staged: true,
                    ..change("/r/gone.rs", "gone.rs", Status::Deleted)
                },
                Change {
                    from: Some(PathBuf::from("/r/from.rs")),
                    staged: true,
                    ..change("/r/to.rs", "to.rs", Status::Renamed)
                },
                change("/r/added.rs", "added.rs", Status::Added),
                Change {
                    staged: true,
                    ..change("/r/staged.rs", "staged.rs", Status::Modified)
                },
                change("/r/both.rs", "both.rs", Status::Conflicted),
            ]
        );
    }

    #[test]
    fn parse_diff_strips_prefixes_and_marks_lines() {
        let unified = "diff --git a/x b/x\nindex 1..2 100644\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n a\n-b\n+c\ndiff --git a/old b/old\ndeleted file mode 100644\n--- a/old\n+++ /dev/null\n@@ -1 +0,0 @@\n-d\n";
        assert_eq!(
            parse_diff(unified).text,
            "@@ -1,2 +1,2 @@\na\nb\nc\n@@ -1 +0,0 @@\nd"
        );
        assert_eq!(
            kinds(&parse_diff(unified)),
            [
                LineKind::Hunk,
                LineKind::Context,
                LineKind::Removed,
                LineKind::Added,
                LineKind::Hunk,
                LineKind::Removed
            ]
        );
    }

    #[test]
    fn parse_diff_skips_no_newline_markers() {
        let unified = "@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+b\n";
        assert_eq!(
            kinds(&parse_diff(unified)),
            vec![LineKind::Hunk, LineKind::Removed, LineKind::Added]
        );
    }

    #[test]
    fn parse_diff_reports_binary() {
        for unified in [
            "Binary files a/x and b/x differ\n",
            "diff --git a/x b/x\nindex 1..2 100644\nBinary files a/x and b/x differ\n",
        ] {
            let diff = parse_diff(unified);
            assert_eq!(diff.text, "Binary files differ");
            assert_eq!(kinds(&diff), [LineKind::Context]);
        }
    }

    #[test]
    fn parse_numstat_sums_lines_and_skips_binary_files() {
        assert_eq!(
            parse_numstat("3\t1\ta.rs\n-\t-\timage.png\n0\t2\tb.rs\n"),
            Totals {
                added: 3,
                removed: 3
            }
        );
    }

    #[test]
    fn git_totals_count_tracked_and_untracked_lines() {
        let root = fixture();
        git(&root, &["init", "-q"]);
        fs::write(root.join("kept.txt"), "one\ntwo\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "first"]);
        fs::write(root.join("kept.txt"), "one\n2\nthree\n").unwrap();
        fs::write(root.join("new.txt"), "a\n\nc").unwrap();
        let source = Source::Git {
            root: root.to_path_buf(),
            view: View::Uncommitted,
        };
        let changes = list(&source);
        assert_eq!(
            totals(&source, &changes),
            Totals {
                added: 5,
                removed: 1
            }
        );
    }

    #[test]
    fn git_source_lists_and_diffs_against_head() {
        let dir = fixture();
        let root = dir.join("repo");
        let link = dir.join("link");
        fs::create_dir(&root).unwrap();
        std::os::unix::fs::symlink(&root, &link).unwrap();
        git(&root, &["init", "-q"]);
        fs::write(root.join("kept.txt"), "one\n").unwrap();
        fs::write(root.join("old.txt"), "a\nb\nc\nd\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "first"]);
        fs::write(root.join("kept.txt"), "two\n").unwrap();
        fs::write(root.join("new.txt"), "a\nb\n").unwrap();
        git(&root, &["mv", "old.txt", "moved.txt"]);
        fs::write(root.join("moved.txt"), "a\nb\nc\nD\n").unwrap();
        fs::write(root.join("staged.txt"), "s\n").unwrap();
        git(&root, &["add", "staged.txt"]);
        fs::remove_file(root.join("staged.txt")).unwrap();
        let source = Source::Git {
            root: link,
            view: View::Uncommitted,
        };
        let changes = list(&source);
        assert_eq!(
            changes,
            vec![
                change(
                    root.join("kept.txt").to_str().unwrap(),
                    "kept.txt",
                    Status::Modified
                ),
                Change {
                    from: Some(root.join("old.txt")),
                    ..change(
                        root.join("moved.txt").to_str().unwrap(),
                        "moved.txt",
                        Status::Renamed,
                    )
                },
                change(
                    root.join("new.txt").to_str().unwrap(),
                    "new.txt",
                    Status::Untracked
                ),
                change(
                    root.join("staged.txt").to_str().unwrap(),
                    "staged.txt",
                    Status::Deleted
                ),
            ]
        );
        assert_eq!(
            kinds(&diff(&source, &changes[0])),
            vec![LineKind::Hunk, LineKind::Removed, LineKind::Added]
        );
        assert_eq!(
            kinds(&diff(&source, &changes[1])),
            vec![
                LineKind::Hunk,
                LineKind::Context,
                LineKind::Context,
                LineKind::Context,
                LineKind::Removed,
                LineKind::Added
            ]
        );
        assert_eq!(
            kinds(&diff(&source, &changes[2])),
            vec![LineKind::Hunk, LineKind::Added, LineKind::Added]
        );
        assert_eq!(
            kinds(&diff(&source, &changes[3])),
            vec![LineKind::Hunk, LineKind::Removed]
        );
    }

    #[test]
    fn parse_status_keeps_the_entry_after_a_short_rename_source() {
        let porcelain = b"R  long.rs\0a.c\0 M next.rs\0";
        let labels: Vec<String> = parse_status(porcelain, Path::new("/r"))
            .into_iter()
            .map(|change| change.label)
            .collect();
        assert_eq!(labels, ["long.rs", "next.rs"]);
    }

    #[test]
    fn git_diff_reads_glob_characters_literally() {
        let root = fixture();
        git(&root, &["init", "-q"]);
        fs::write(root.join("[id].tsx"), "a\n1\n2\n3\n4\n").unwrap();
        fs::write(root.join("i.tsx"), "b\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "first"]);
        fs::write(root.join("[id].tsx"), "A\n1\n2\n3\n4\n").unwrap();
        fs::write(root.join("i.tsx"), "B\n").unwrap();
        let source = Source::Git {
            root: root.to_path_buf(),
            view: View::Uncommitted,
        };
        let change = list(&source)
            .into_iter()
            .find(|change| change.label == "[id].tsx")
            .unwrap();
        let diff = diff(&source, &change);
        assert_eq!(diff.text, "@@ -1,4 +1,4 @@\na\nA\n1\n2\n3");
        assert_eq!(diff.old, "a\n1\n2\n3\n4");
        assert_eq!(diff.new, "A\n1\n2\n3\n4");
    }

    #[test]
    fn git_diff_ignores_an_external_diff_tool() {
        let root = fixture();
        git(&root, &["init", "-q"]);
        fs::write(root.join("a.txt"), "a\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "first"]);
        git(&root, &["config", "diff.external", "echo"]);
        fs::write(root.join("a.txt"), "b\n").unwrap();
        let source = Source::Git {
            root: root.to_path_buf(),
            view: View::Uncommitted,
        };
        let changes = list(&source);
        assert_eq!(
            kinds(&diff(&source, &changes[0])),
            vec![LineKind::Hunk, LineKind::Removed, LineKind::Added]
        );
    }

    #[test]
    fn branch_and_worktree_views_list_everything_since_they_split() {
        let root = fixture();
        git(&root, &["init", "-q", "-b", "main"]);
        fs::write(root.join("a.txt"), "one\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "base"]);
        git(&root, &["checkout", "-q", "-b", "feature"]);
        fs::write(root.join("a.txt"), "two\n").unwrap();
        fs::write(root.join("b.txt"), "new\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "work"]);
        fs::write(root.join("c.txt"), "loose\n").unwrap();
        let branch = Source::Git {
            root: root.to_path_buf(),
            view: View::Branch,
        };
        let labels = |source: &Source| -> Vec<(String, Status)> {
            list(source)
                .into_iter()
                .map(|change| (change.label, change.status))
                .collect()
        };
        assert_eq!(
            labels(&branch),
            [
                ("a.txt".to_owned(), Status::Modified),
                ("b.txt".to_owned(), Status::Added),
                ("c.txt".to_owned(), Status::Untracked),
            ]
        );
        let uncommitted = Source::Git {
            root: root.to_path_buf(),
            view: View::Uncommitted,
        };
        assert_eq!(
            labels(&uncommitted),
            [("c.txt".to_owned(), Status::Untracked)]
        );
        let changes = list(&branch);
        assert_eq!(
            kinds(&diff(&branch, &changes[0])),
            vec![LineKind::Hunk, LineKind::Removed, LineKind::Added]
        );
        assert_eq!(
            totals(&branch, &changes),
            Totals {
                added: 3,
                removed: 1
            }
        );

        let agent = root.join(".claude/worktrees/agent-1");
        let made = agent.to_string_lossy().into_owned();
        git(&root, &["worktree", "add", "-q", "-b", "agent", &made]);
        fs::write(agent.join("b.txt"), "changed\n").unwrap();
        git(&agent, &["commit", "-q", "-am", "agent work"]);
        fs::write(agent.join("d.txt"), "loose\n").unwrap();
        let found = worktrees(&root);
        assert_eq!(found, [agent.canonicalize().unwrap()]);
        let worktree = Source::Git {
            root: root.to_path_buf(),
            view: View::Worktree(found[0].clone()),
        };
        assert_eq!(
            labels(&worktree),
            [
                ("b.txt".to_owned(), Status::Modified),
                ("d.txt".to_owned(), Status::Untracked),
            ]
        );
        assert_eq!(
            totals(&worktree, &list(&worktree)),
            Totals {
                added: 2,
                removed: 1
            }
        );
    }

    #[test]
    fn git_source_without_commits_diffs_against_empty() {
        let root = fixture();
        git(&root, &["init", "-q"]);
        fs::write(root.join("a.txt"), "x\n").unwrap();
        fs::write(root.join("b.txt"), "y\n").unwrap();
        git(&root, &["add", "."]);
        fs::remove_file(root.join("b.txt")).unwrap();
        let source = Source::Git {
            root: root.to_path_buf(),
            view: View::Uncommitted,
        };
        let changes = list(&source);
        assert_eq!(changes.len(), 2);
        assert_eq!(
            kinds(&diff(&source, &changes[0])),
            vec![LineKind::Hunk, LineKind::Added]
        );
        assert_eq!(
            kinds(&diff(&source, &changes[1])),
            vec![LineKind::Hunk, LineKind::Removed]
        );
    }

    #[test]
    fn session_source_lists_baselines_and_hides_unchanged() {
        let dir = fixture();
        let home = dir.join("home");
        let root = home.join("project");
        let elsewhere = dir.join("elsewhere");
        let session_dir = dir.join("session");
        let baseline = |path: &Path, text: &str| {
            let copy = baseline_path(&session_dir, path);
            fs::create_dir_all(copy.parent().unwrap()).unwrap();
            fs::write(copy, text).unwrap();
        };
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(home.join("notes")).unwrap();
        fs::create_dir_all(&elsewhere).unwrap();

        let changed = root.join("changed.txt");
        fs::write(&changed, "after\n").unwrap();
        baseline(&changed, "before\n");

        let same = root.join("same.txt");
        fs::write(&same, "same\n").unwrap();
        baseline(&same, "same\n");

        let created = home.join("notes/new.txt");
        fs::write(&created, "new\n").unwrap();
        baseline(&created, "");
        let marker = created_path(&session_dir, &created);
        fs::create_dir_all(marker.parent().unwrap()).unwrap();
        fs::write(marker, "").unwrap();

        let gone = elsewhere.join("gone.txt");
        baseline(&gone, "old\n");

        let source = Source::Session {
            session_dir,
            root,
            home,
        };
        let changes = list(&source);
        let gone_label = gone.display().to_string();
        assert_eq!(
            changes,
            vec![
                change(gone.to_str().unwrap(), &gone_label, Status::Deleted),
                change(changed.to_str().unwrap(), "changed.txt", Status::Modified),
                change(created.to_str().unwrap(), "~/notes/new.txt", Status::Added),
            ]
        );
        assert_eq!(
            kinds(&diff(&source, &changes[1])),
            vec![LineKind::Hunk, LineKind::Removed, LineKind::Added]
        );
        assert_eq!(
            kinds(&diff(&source, &changes[0])),
            vec![LineKind::Hunk, LineKind::Removed]
        );
        assert_eq!(
            totals(&source, &changes),
            Totals {
                added: 2,
                removed: 2
            }
        );
    }
}
