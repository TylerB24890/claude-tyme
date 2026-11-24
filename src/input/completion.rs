use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
#[derive(Clone, Debug, PartialEq)]
pub struct AtQuery {
    pub start: usize,
    pub end: usize,
    pub query: String,
}

pub fn find_query(text: &str, cursor: usize) -> Option<AtQuery> {
    let chars: Vec<char> = text.chars().collect();
    if cursor > chars.len() {
        return None;
    }
    let start = chars[..cursor]
        .iter()
        .rposition(|c| c.is_whitespace())
        .map_or(0, |space| space + 1);
    if start == cursor || chars[start] != '@' {
        return None;
    }
    let end = chars[cursor..]
        .iter()
        .position(|c| c.is_whitespace())
        .map_or(chars.len(), |offset| cursor + offset);
    Some(AtQuery {
        start,
        end,
        query: chars[start + 1..cursor].iter().collect(),
    })
}

pub fn insert_text(path: &str) -> String {
    if path.contains(char::is_whitespace) {
        format!("@\"{path}\" ")
    } else {
        format!("@{path} ")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: String,
    pub under_cwd: bool,
}

pub fn entries(root: &Path, cwd: &Path, files: &[String]) -> Vec<Entry> {
    let cwd_rel = cwd.strip_prefix(root).unwrap_or(Path::new(""));
    let mut folders = BTreeSet::new();
    for file in files {
        for ancestor in Path::new(file).ancestors().skip(1) {
            if !ancestor.as_os_str().is_empty() && !cwd_rel.starts_with(ancestor) {
                folders.insert(ancestor.to_path_buf());
            }
        }
    }
    let folders = folders.into_iter().map(|folder| (folder, "/"));
    let files = files.iter().map(|file| (PathBuf::from(file), ""));
    folders
        .chain(files)
        .map(|(path, suffix)| Entry {
            under_cwd: path.starts_with(cwd_rel),
            path: format!("{}{suffix}", relative(&path, cwd_rel)),
        })
        .collect()
}

pub(crate) fn relative(path: &Path, cwd: &Path) -> String {
    let path: Vec<_> = path.components().collect();
    let cwd: Vec<_> = cwd.components().collect();
    let common = path.iter().zip(&cwd).take_while(|(a, b)| a == b).count();
    let parts = std::iter::repeat_n("..".into(), cwd.len() - common).chain(
        path[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy()),
    );
    parts.collect::<Vec<Cow<str>>>().join("/")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub entry: usize,
    pub hit: Range<usize>,
}

fn name_start(path: &str) -> usize {
    let trimmed = path.strip_suffix('/').unwrap_or(path);
    trimmed.rfind('/').map_or(0, |slash| slash + 1)
}

/// Compares char by char rather than lowercasing the whole path, so the byte range stays valid for the original path.
fn find_ignoring_case(path: &str, from: usize, query: &str) -> Option<Range<usize>> {
    if query.is_empty() {
        return Some(from..from);
    }
    'start: for (offset, _) in path[from..].char_indices() {
        let start = from + offset;
        let mut rest = path[start..].chars();
        let mut end = start;
        for wanted in query.chars() {
            let c = rest.next()?;
            if !c.to_lowercase().eq(wanted.to_lowercase()) {
                continue 'start;
            }
            end += c.len_utf8();
        }
        return Some(start..end);
    }
    None
}

pub fn rank(entries: &[Entry], query: &str) -> Vec<Match> {
    let mut found: Vec<_> = entries
        .iter()
        .enumerate()
        .filter_map(|(entry, e)| {
            let name = name_start(&e.path);
            let (hit, in_name) = match find_ignoring_case(&e.path, name, query) {
                Some(hit) => (hit, true),
                None => (find_ignoring_case(&e.path, 0, query)?, false),
            };
            Some((
                (!e.under_cwd, !in_name, e.path.len(), &e.path),
                Match { entry, hit },
            ))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found.into_iter().map(|(_, m)| m).collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Span {
    Folder,
    Name,
    Hit,
}

pub fn row_spans(path: &str, hit: Range<usize>) -> Vec<(Range<usize>, Span)> {
    let name = name_start(path);
    let mut cuts = vec![0, name, hit.start, hit.end, path.len()];
    cuts.sort_unstable();
    cuts.dedup();
    cuts.windows(2)
        .map(|w| {
            let piece = w[0]..w[1];
            let span = if piece.start >= hit.start && piece.end <= hit.end {
                Span::Hit
            } else if piece.start >= name {
                Span::Name
            } else {
                Span::Folder
            };
            (piece, span)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str, cursor: usize) -> Option<(usize, usize, String)> {
        find_query(text, cursor).map(|q| (q.start, q.end, q.query))
    }

    #[test]
    fn query_at_start_or_after_whitespace() {
        assert_eq!(found("@side", 5), Some((0, 5, "side".into())));
        assert_eq!(found("fix @side", 9), Some((4, 9, "side".into())));
        assert_eq!(found("a\n@x", 4), Some((2, 4, "x".into())));
        assert_eq!(found("@", 1), Some((0, 1, "".into())));
    }

    #[test]
    fn no_query_inside_a_word_or_after_a_space() {
        assert_eq!(found("me@x", 4), None);
        assert_eq!(found("@side now", 9), None);
        assert_eq!(found("@x", 0), None);
        assert_eq!(found("plain", 5), None);
    }

    #[test]
    fn query_stops_at_the_cursor_but_the_token_runs_on() {
        assert_eq!(found("@src/foo bar", 4), Some((0, 8, "src".into())));
    }

    #[test]
    fn query_may_contain_an_at() {
        assert_eq!(
            found("@node_modules/@types", 20),
            Some((0, 20, "node_modules/@types".into()))
        );
    }

    #[test]
    fn query_counts_chars_not_bytes() {
        assert_eq!(found("é @ü", 4), Some((2, 4, "ü".into())));
    }

    #[test]
    fn insert_text_quotes_paths_with_spaces() {
        assert_eq!(insert_text("src/a.rs"), "@src/a.rs ");
        assert_eq!(insert_text("src/"), "@src/ ");
        assert_eq!(insert_text("my docs/a.md"), "@\"my docs/a.md\" ");
    }

    #[test]
    fn relative_paths_from_cwd() {
        assert_eq!(relative(Path::new("src/a.rs"), Path::new("")), "src/a.rs");
        assert_eq!(relative(Path::new("src/a.rs"), Path::new("src")), "a.rs");
        assert_eq!(
            relative(Path::new("docs/n.md"), Path::new("src/render")),
            "../../docs/n.md"
        );
    }

    fn paths(entries: &[Entry]) -> Vec<(&str, bool)> {
        let mut out: Vec<_> = entries
            .iter()
            .map(|e| (e.path.as_str(), e.under_cwd))
            .collect();
        out.sort();
        out
    }

    #[test]
    fn entries_add_folders_and_skip_cwd_and_its_parents() {
        let files = vec!["src/x/y.rs".to_owned(), "README.md".to_owned()];
        assert_eq!(
            paths(&entries(Path::new("/r"), Path::new("/r"), &files)),
            vec![
                ("README.md", true),
                ("src/", true),
                ("src/x/", true),
                ("src/x/y.rs", true)
            ]
        );
        assert_eq!(
            paths(&entries(Path::new("/r"), Path::new("/r/src"), &files)),
            vec![("../README.md", false), ("x/", true), ("x/y.rs", true)]
        );
    }

    fn ranked(paths: &[(&str, bool)], query: &str) -> Vec<String> {
        let entries: Vec<Entry> = paths
            .iter()
            .map(|(path, under_cwd)| Entry {
                path: (*path).into(),
                under_cwd: *under_cwd,
            })
            .collect();
        rank(&entries, query)
            .into_iter()
            .map(|m| entries[m.entry].path.clone())
            .collect()
    }

    #[test]
    fn rank_puts_cwd_first_then_name_hits_then_short_then_alphabetical() {
        assert_eq!(
            ranked(&[("../side.rs", false), ("sub/side.rs", true)], "side"),
            vec!["sub/side.rs", "../side.rs"]
        );
        assert_eq!(
            ranked(
                &[("render/a.rs", true), ("src/render_view.rs", true)],
                "render"
            ),
            vec!["src/render_view.rs", "render/a.rs"]
        );
        assert_eq!(
            ranked(
                &[("b/side.rs", true), ("a/side.rs", true), ("side.rs", true)],
                "side"
            ),
            vec!["side.rs", "a/side.rs", "b/side.rs"]
        );
    }

    #[test]
    fn rank_ignores_ascii_case_and_drops_non_matches() {
        assert_eq!(
            ranked(&[("sidebar.rs", true), ("main.rs", true)], "SIDE"),
            vec!["sidebar.rs"]
        );
    }

    #[test]
    fn rank_ignores_case_beyond_ascii() {
        let entries = vec![Entry {
            path: "é/side.rs".into(),
            under_cwd: true,
        }];
        let hits: Vec<_> = rank(&entries, "É").into_iter().map(|m| m.hit).collect();
        assert_eq!(hits, vec![0..2]);
    }

    #[test]
    fn rank_hit_prefers_the_name_and_counts_bytes() {
        let entries = vec![
            Entry {
                path: "side/side.rs".into(),
                under_cwd: true,
            },
            Entry {
                path: "é/side.rs".into(),
                under_cwd: true,
            },
        ];
        let hits: Vec<_> = rank(&entries, "side").into_iter().map(|m| m.hit).collect();
        assert_eq!(hits, vec![3..7, 5..9]);
    }

    #[test]
    fn empty_query_lists_everything() {
        assert_eq!(
            ranked(&[("b.rs", true), ("a.rs", true)], ""),
            vec!["a.rs", "b.rs"]
        );
    }

    #[test]
    fn row_spans_split_folder_name_and_hit() {
        assert_eq!(
            row_spans("src/render/sidebar.rs", 11..15),
            vec![
                (0..11, Span::Folder),
                (11..15, Span::Hit),
                (15..21, Span::Name)
            ]
        );
        assert_eq!(
            row_spans("src/render/", 4..10),
            vec![
                (0..4, Span::Folder),
                (4..10, Span::Hit),
                (10..11, Span::Name)
            ]
        );
        assert_eq!(row_spans("a.rs", 0..0), vec![(0..4, Span::Name)]);
    }
}
