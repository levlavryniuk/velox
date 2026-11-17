//! Syntax highlighting for code blocks.
//!
//! syntect parses; it does not colour. Each scope it reports is mapped to a code [`Part`] of the
//! theme, so the theme decides how code looks like everything else.

use std::sync::LazyLock;

use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxSet};

use crate::style::{Span, Style};
use crate::theme::Part;

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);

/// Scope prefixes and the style they get, most specific first. An operator is plain text, which
/// stays the text colour.
static STYLES: LazyLock<Vec<(Scope, Style)>> = LazyLock::new(|| {
    [
        ("comment", Style::part(Part::CodeComment)),
        ("string", Style::part(Part::CodeString)),
        ("constant.numeric", Style::part(Part::CodeConstant)),
        ("constant", Style::part(Part::CodeConstant)),
        ("keyword.operator", Style::PLAIN),
        ("keyword", Style::part(Part::CodeKeyword)),
        ("storage", Style::part(Part::CodeKeyword)),
    ]
    .into_iter()
    .filter_map(|(prefix, style)| Scope::new(prefix).ok().map(|scope| (scope, style)))
    .collect()
});

/// Highlights one code block, a line at a time: the parser carries state from line to line.
pub(crate) struct Highlighter {
    /// `None` when the language is unknown, which leaves the code plain.
    parser: Option<ParseState>,
    scopes: ScopeStack,
}

impl Highlighter {
    /// A highlighter for the language an info string such as `rust` or `py` names.
    pub(crate) fn new(language: &str) -> Self {
        let parser = SYNTAXES
            .find_syntax_by_token(language.trim())
            .map(ParseState::new);
        Self {
            parser,
            scopes: ScopeStack::new(),
        }
    }

    /// The spans of `line`, which has no line break.
    pub(crate) fn line(&mut self, line: &str) -> Vec<Span> {
        let Some(parser) = &mut self.parser else {
            return vec![Span::new(line, Style::PLAIN)];
        };
        let Ok(ops) = parser.parse_line(&format!("{line}\n"), &SYNTAXES) else {
            return vec![Span::new(line, Style::PLAIN)];
        };
        let mut spans = Vec::new();
        let mut start = 0;
        for (end, op) in ops {
            let end = end.min(line.len());
            if let Some(text) = line.get(start..end) {
                push(&mut spans, text, style_of(&self.scopes));
                start = end;
            }
            // An op that cannot apply leaves the scopes as they were; the line is still shown.
            self.scopes.apply(&op).ok();
        }
        if let Some(text) = line.get(start..) {
            push(&mut spans, text, style_of(&self.scopes));
        }
        spans
    }
}

/// Appends `text`, joining it to the last span when they share a style.
fn push(spans: &mut Vec<Span>, text: &str, style: Style) {
    match spans.last_mut() {
        Some(last) if last.style == style => last.text.push_str(text),
        _ if text.is_empty() => {}
        _ => spans.push(Span::new(text, style)),
    }
}

/// The style of the innermost scope that has one.
fn style_of(scopes: &ScopeStack) -> Style {
    scopes
        .as_slice()
        .iter()
        .rev()
        .find_map(|scope| {
            STYLES
                .iter()
                .find(|(prefix, _)| prefix.is_prefix_of(*scope))
                .map(|(_, style)| *style)
        })
        .unwrap_or(Style::PLAIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn styles(language: &str, line: &str) -> Vec<(String, Style)> {
        Highlighter::new(language)
            .line(line)
            .into_iter()
            .map(|span| (span.text, span.style))
            .collect()
    }

    #[test]
    fn rust_keywords_strings_numbers_and_comments_get_their_code_parts() {
        let spans = styles("rust", "let s = \"hi\"; // note 1");
        let number = styles("rust", "let n = 42;");

        for (text, part) in [
            ("let", Part::CodeKeyword),
            ("\"hi\"", Part::CodeString),
            ("// note 1", Part::CodeComment),
        ] {
            assert!(
                spans.contains(&(text.to_owned(), Style::part(part))),
                "{text}: {spans:?}"
            );
        }
        assert!(
            number.contains(&("42".to_owned(), Style::part(Part::CodeConstant))),
            "{number:?}"
        );
    }

    #[test]
    fn an_unknown_language_stays_plain() {
        assert_eq!(
            styles("no-such-language", "let x"),
            [("let x".to_owned(), Style::PLAIN)]
        );
    }

    #[test]
    fn a_multiline_string_keeps_its_role_on_the_next_line() {
        let mut highlighter = Highlighter::new("rust");
        highlighter.line("let s = \"one");

        let second = highlighter.line("two\";");

        assert_eq!(
            second.first().map(|span| span.style),
            Some(Style::part(Part::CodeString))
        );
    }
}
