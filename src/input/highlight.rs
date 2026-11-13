use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;

use alacritty_terminal::vte::ansi::NamedColor;
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{Color32, FontId};

use crate::render::palette::{ansi, foreground};
use crate::render::theme::STATUS_COLOR;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Token {
    Command,
    UnknownCommand,
    Flag,
    Quoted,
    Variable,
    Operator,
    Comment,
    Plain,
}

const OPERATORS: [&str; 11] = ["||", "&&", ">>", "2>", "|", "&", ";", ">", "<", "(", ")"];
const COMMAND_SEPARATORS: [&str; 6] = ["||", "&&", "|", "&", ";", "("];
const WORD_STOPS: &str = "|&;<>()'\"$";

pub fn tokenize(text: &str, is_known: &dyn Fn(&str) -> bool) -> Vec<(Range<usize>, Token)> {
    let mut tokens = Vec::new();
    let mut command_position = true;
    let mut start = 0;

    while let Some(first) = text[start..].chars().next() {
        let rest = &text[start..];
        let (len, token) = if first == '\n' {
            command_position = true;
            (1, Token::Plain)
        } else if first.is_whitespace() {
            (whitespace_len(rest), Token::Plain)
        } else if first == '#' {
            (rest.find('\n').unwrap_or(rest.len()), Token::Comment)
        } else if let Some(operator) = OPERATORS.iter().find(|op| rest.starts_with(**op)) {
            command_position = COMMAND_SEPARATORS.contains(operator);
            (operator.len(), Token::Operator)
        } else if first == '\'' || first == '"' {
            command_position = false;
            (quoted_len(rest, first), Token::Quoted)
        } else if first == '$' {
            command_position = false;
            (variable_len(rest), Token::Variable)
        } else {
            let len = word_len(rest);
            let word = &rest[..len];
            let token = if command_position && is_assignment(word) {
                Token::Plain
            } else if command_position {
                command_position = false;
                if is_known(&word.replace('\\', "")) {
                    Token::Command
                } else {
                    Token::UnknownCommand
                }
            } else if word.starts_with('-') {
                Token::Flag
            } else {
                Token::Plain
            };
            (len, token)
        };
        tokens.push((start..start + len, token));
        start += len;
    }
    tokens
}

pub fn layout_job(
    text: &str,
    tokens: &[(Range<usize>, Token)],
    font: FontId,
    wrap_width: f32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (range, token) in tokens {
        let format = TextFormat::simple(font.clone(), color(*token));
        job.append(&text[range.clone()], 0.0, format);
    }
    job.wrap.max_width = wrap_width;
    job
}

pub fn load_names(path: &Path) -> HashSet<String> {
    std::fs::read_to_string(path)
        .map(|names| names.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

fn color(token: Token) -> Color32 {
    match token {
        Token::Command => ansi(NamedColor::BrightGreen),
        Token::UnknownCommand => ansi(NamedColor::BrightRed),
        Token::Flag => ansi(NamedColor::BrightBlue),
        Token::Quoted => ansi(NamedColor::Yellow),
        Token::Variable => ansi(NamedColor::BrightMagenta),
        Token::Operator => ansi(NamedColor::BrightCyan),
        Token::Comment => STATUS_COLOR,
        Token::Plain => foreground(),
    }
}

fn whitespace_len(rest: &str) -> usize {
    rest.chars()
        .take_while(|c| c.is_whitespace() && *c != '\n')
        .map(char::len_utf8)
        .sum()
}

fn quoted_len(rest: &str, quote: char) -> usize {
    let mut chars = rest.char_indices().skip(1);
    while let Some((i, c)) = chars.next() {
        if c == quote {
            return i + 1;
        }
        if c == '\\' && quote == '"' {
            chars.next();
        }
    }
    rest.len()
}

fn variable_len(rest: &str) -> usize {
    if rest.starts_with("${") {
        return rest.find('}').map_or(rest.len(), |end| end + 1);
    }
    if rest.starts_with("$#") {
        return 2;
    }
    let name: usize = rest[1..]
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .map(char::len_utf8)
        .sum();
    1 + name
}

fn word_len(rest: &str) -> usize {
    let mut chars = rest.char_indices();
    while let Some((i, c)) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if c.is_whitespace() || WORD_STOPS.contains(c) {
            return i;
        }
    }
    rest.len()
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.chars()
            .next()
            .is_some_and(|c| c.is_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_alphanumeric() || c == '_')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<(&str, Token)> {
        let known = |word: &str| word == "git" || word == "ls";
        tokenize(text, &known)
            .into_iter()
            .map(|(range, token)| (&text[range], token))
            .filter(|(slice, _)| !slice.trim().is_empty())
            .collect()
    }

    #[test]
    fn known_and_unknown_commands() {
        assert_eq!(
            kinds("git status"),
            vec![("git", Token::Command), ("status", Token::Plain)]
        );
        assert_eq!(
            kinds("gti status"),
            vec![("gti", Token::UnknownCommand), ("status", Token::Plain)]
        );
    }

    #[test]
    fn flags_strings_variables() {
        assert_eq!(
            kinds("ls -la \"a b\" $HOME"),
            vec![
                ("ls", Token::Command),
                ("-la", Token::Flag),
                ("\"a b\"", Token::Quoted),
                ("$HOME", Token::Variable),
            ]
        );
    }

    #[test]
    fn command_position_after_operators() {
        assert_eq!(
            kinds("ls | git && nope"),
            vec![
                ("ls", Token::Command),
                ("|", Token::Operator),
                ("git", Token::Command),
                ("&&", Token::Operator),
                ("nope", Token::UnknownCommand),
            ]
        );
    }

    #[test]
    fn redirect_target_is_not_a_command() {
        assert_eq!(
            kinds("ls > out"),
            vec![
                ("ls", Token::Command),
                (">", Token::Operator),
                ("out", Token::Plain)
            ]
        );
    }

    #[test]
    fn assignment_prefix_keeps_command_position() {
        assert_eq!(
            kinds("FOO=1 git"),
            vec![("FOO=1", Token::Plain), ("git", Token::Command)]
        );
    }

    #[test]
    fn unterminated_quote_runs_to_end() {
        assert_eq!(
            kinds("ls 'abc def"),
            vec![("ls", Token::Command), ("'abc def", Token::Quoted)]
        );
    }

    #[test]
    fn ranges_cover_text_including_unicode() {
        let text = "ls 🚀 -a\necho é";
        let tokens = tokenize(text, &|_| true);
        assert_eq!(tokens.first().unwrap().0.start, 0);
        assert_eq!(tokens.last().unwrap().0.end, text.len());
        assert!(
            tokens
                .windows(2)
                .all(|pair| pair[0].0.end == pair[1].0.start)
        );
    }

    #[test]
    fn backslash_escapes_the_next_character() {
        assert_eq!(
            kinds("ls a\\ b\\|c"),
            vec![("ls", Token::Command), ("a\\ b\\|c", Token::Plain)]
        );
        assert_eq!(
            kinds("ls \"a\\\"b\" c"),
            vec![
                ("ls", Token::Command),
                ("\"a\\\"b\"", Token::Quoted),
                ("c", Token::Plain)
            ]
        );
        assert_eq!(kinds("\\git"), vec![("\\git", Token::Command)]);
    }

    #[test]
    fn hash_at_word_start_comments_to_end_of_line() {
        assert_eq!(
            kinds("ls # all files\ngit"),
            vec![
                ("ls", Token::Command),
                ("# all files", Token::Comment),
                ("git", Token::Command)
            ]
        );
        assert_eq!(
            kinds("ls a#b $#"),
            vec![
                ("ls", Token::Command),
                ("a#b", Token::Plain),
                ("$#", Token::Variable)
            ]
        );
    }

    #[test]
    fn escaped_unicode_and_trailing_backslash_keep_ranges_whole() {
        let text = "ls a\\é b\\";
        let tokens = tokenize(text, &|_| true);
        assert_eq!(tokens.last().unwrap().0.end, text.len());
        assert!(
            tokens
                .windows(2)
                .all(|pair| pair[0].0.end == pair[1].0.start)
        );
    }

    #[test]
    fn newline_starts_a_new_command() {
        assert_eq!(
            kinds("ls\ngit"),
            vec![("ls", Token::Command), ("git", Token::Command)]
        );
    }
}
