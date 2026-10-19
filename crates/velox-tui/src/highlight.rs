//! Syntax highlighting for code blocks.
//!
//! syntect parses; it does not colour. Each scope it reports is mapped to a [`Role`], so code
//! takes the terminal's 16 colours like everything else.

use std::sync::LazyLock;

use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxSet};

use crate::style::{Role, Span, Style};

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);

/// Scope prefixes and the role they get, most specific first.
static ROLES: LazyLock<Vec<(Scope, Role)>> = LazyLock::new(|| {
    [
        ("comment", Role::Dim),
        ("string", Role::Success),
        ("constant.numeric", Role::Warning),
        ("constant", Role::Warning),
        ("keyword.operator", Role::Text),
        ("keyword", Role::Accent),
        ("storage", Role::Accent),
    ]
    .into_iter()
    .filter_map(|(prefix, role)| Scope::new(prefix).ok().map(|scope| (scope, role)))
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
                push(&mut spans, text, role_of(&self.scopes));
                start = end;
            }
            // An op that cannot apply leaves the scopes as they were; the line is still shown.
            self.scopes.apply(&op).ok();
        }
        if let Some(text) = line.get(start..) {
            push(&mut spans, text, role_of(&self.scopes));
        }
        spans
    }
}

/// Appends `text`, joining it to the last span when they share a role.
fn push(spans: &mut Vec<Span>, text: &str, role: Role) {
    let style = Style::of(role);
    match spans.last_mut() {
        Some(last) if last.style == style => last.text.push_str(text),
        _ if text.is_empty() => {}
        _ => spans.push(Span::new(text, style)),
    }
}

/// The role of the innermost scope that has one.
fn role_of(scopes: &ScopeStack) -> Role {
    scopes
        .as_slice()
        .iter()
        .rev()
        .find_map(|scope| {
            ROLES
                .iter()
                .find(|(prefix, _)| prefix.is_prefix_of(*scope))
                .map(|(_, role)| *role)
        })
        .unwrap_or(Role::Text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(language: &str, line: &str) -> Vec<(String, Role)> {
        Highlighter::new(language)
            .line(line)
            .into_iter()
            .map(|span| (span.text, span.style.role))
            .collect()
    }

    #[test]
    fn rust_keywords_strings_and_comments_get_roles() {
        let spans = roles("rust", "let s = \"hi\"; // note");

        assert!(
            spans.contains(&("let".to_owned(), Role::Accent)),
            "{spans:?}"
        );
        assert!(
            spans.contains(&("\"hi\"".to_owned(), Role::Success)),
            "{spans:?}"
        );
        assert!(
            spans.contains(&("// note".to_owned(), Role::Dim)),
            "{spans:?}"
        );
    }

    #[test]
    fn an_unknown_language_stays_plain() {
        assert_eq!(
            roles("no-such-language", "let x"),
            [("let x".to_owned(), Role::Text)]
        );
    }

    #[test]
    fn a_multiline_string_keeps_its_role_on_the_next_line() {
        let mut highlighter = Highlighter::new("rust");
        highlighter.line("let s = \"one");

        let second = highlighter.line("two\";");

        assert_eq!(
            second.first().map(|span| span.style.role),
            Some(Role::Success)
        );
    }
}
