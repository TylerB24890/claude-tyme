use std::path::Path;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{Color32, FontId};
use syntect::highlighting::{Color, HighlightIterator, HighlightState, Highlighter, Theme};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};
use two_face::theme::EmbeddedThemeName;

use crate::render::palette::foreground;

const BUDGET: Duration = Duration::from_millis(8);

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);
static THEME: LazyLock<Theme> = LazyLock::new(|| {
    two_face::theme::extra()
        .get(EmbeddedThemeName::TwoDark)
        .clone()
});

type State = (ParseState, HighlightState);

struct Line {
    hash: u64,
    spans: Vec<(usize, Color32)>,
    end: Option<State>,
}

/// Tokenizing a whole file is too slow to repeat on every edit, so each line keeps the state at its end and an edit restarts from the first changed line.
pub struct Highlight {
    syntax: Option<&'static SyntaxReference>,
    lines: Vec<Line>,
    seen: u64,
    dirty_from: usize,
    /// The first line where tokenizing may stop once a line ends in the state it already holds. None when it must run to the end.
    settle_at: Option<usize>,
}

impl Highlight {
    pub fn for_file(path: &Path, text: &str) -> Highlight {
        Highlight {
            syntax: find_syntax(path, text),
            lines: Vec::new(),
            seen: hash(""),
            dirty_from: 0,
            settle_at: None,
        }
    }

    pub fn pending(&self) -> bool {
        self.dirty_from < self.lines.len()
    }

    pub fn layout(&mut self, text: &str, font: FontId, wrap_width: f32) -> LayoutJob {
        if let Some(syntax) = self.syntax {
            self.sync(text);
            self.tokenize(text, syntax, BUDGET);
        }
        let plain = THEME.settings.foreground.map_or_else(foreground, color);
        let plain = TextFormat::simple(font.clone(), plain);
        let mut job = LayoutJob::default();
        let mut lines = self.lines.iter();
        for line in text.split_inclusive('\n') {
            let mut start = 0;
            for &(len, color) in lines.next().map_or(&[][..], |line| &line.spans) {
                let format = TextFormat::simple(font.clone(), color);
                job.append(&line[start..start + len], 0.0, format);
                start += len;
            }
            job.append(&line[start..], 0.0, plain.clone());
        }
        job.wrap.max_width = wrap_width;
        job
    }

    fn sync(&mut self, text: &str) {
        let seen = hash(text);
        if seen == self.seen {
            return;
        }
        self.seen = seen;
        let hashes: Vec<u64> = text.split_inclusive('\n').map(hash).collect();
        let prefix = self
            .lines
            .iter()
            .zip(&hashes)
            .take_while(|(line, hash)| line.hash == **hash)
            .count();
        let suffix = self.lines[prefix..]
            .iter()
            .rev()
            .zip(hashes[prefix..].iter().rev())
            .take_while(|(line, hash)| line.hash == **hash)
            .count();
        let changed = prefix..hashes.len() - suffix;
        self.settle_at = (!self.pending()).then_some(changed.end);
        self.dirty_from = self.dirty_from.min(prefix);
        self.lines.splice(
            prefix..self.lines.len() - suffix,
            hashes[changed].iter().map(|&hash| Line {
                hash,
                spans: Vec::new(),
                end: None,
            }),
        );
    }

    fn tokenize(&mut self, text: &str, syntax: &SyntaxReference, budget: Duration) {
        if !self.pending() {
            return;
        }
        let highlighter = Highlighter::new(&THEME);
        let mut state = match self.dirty_from.checked_sub(1) {
            Some(previous) => self.lines[previous].end.clone().unwrap(),
            None => (
                ParseState::new(syntax),
                HighlightState::new(&highlighter, ScopeStack::new()),
            ),
        };
        let started = Instant::now();
        for text in text.split_inclusive('\n').skip(self.dirty_from) {
            let ops = state.0.parse_line(text, &SYNTAXES).unwrap_or_default();
            let line = &mut self.lines[self.dirty_from];
            line.spans = HighlightIterator::new(&mut state.1, &ops, text, &highlighter)
                .map(|(style, piece)| (piece.len(), color(style.foreground)))
                .collect();
            let settled = self.settle_at.is_some_and(|at| self.dirty_from >= at)
                && line.end.as_ref() == Some(&state);
            if settled {
                self.dirty_from = self.lines.len();
                return;
            }
            line.end = Some(state.clone());
            self.dirty_from += 1;
            if started.elapsed() >= budget {
                return;
            }
        }
    }
}

fn find_syntax(path: &Path, text: &str) -> Option<&'static SyntaxReference> {
    let name = path.file_name()?.to_str()?;
    let extension = path.extension().and_then(|ext| ext.to_str());
    SYNTAXES
        .find_syntax_by_extension(name)
        .or_else(|| SYNTAXES.find_syntax_by_extension(extension?))
        .or_else(|| SYNTAXES.find_syntax_by_first_line(text))
}

fn color(color: Color) -> Color32 {
    Color32::from_rgb(color.r, color.g, color.b)
}

fn hash(text: &str) -> u64 {
    eframe::egui::util::hash(text)
}
