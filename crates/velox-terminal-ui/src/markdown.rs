//! Streaming markdown: assistant text in, finished styled lines out.
//!
//! Text is committed a line at a time, so a half-written construct never reaches scrollback.
//! A small line-based chunker keeps the work linear: a prose block is parsed by pulldown-cmark
//! and left behind when the next one starts, and fenced code is highlighted a line at a time as
//! it arrives. Committed lines are never revised, so a construct that only a later line
//! reveals (a setext heading, a table's delimiter row) shows up as plain text first.

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::highlight::Highlighter;
use crate::style::{Line, Role, Span, Style};
use crate::theme::Part;

/// Turns streamed markdown into lines as each line of it completes.
pub(crate) struct MarkdownStream {
    /// Text since the last line break.
    partial: String,
    block: Block,
    /// Whether any line was emitted; a block that follows one is set off by a blank line.
    emitted: bool,
    /// Whether the open block has emitted its first line.
    block_started: bool,
}

enum Block {
    /// No block is open.
    Between,
    Prose(Prose),
    Code(Code),
}

/// The lines of the prose block being read, and how many of them were already emitted.
struct Prose {
    source: String,
    emitted: usize,
    /// A blank line was read; whether it ends the block depends on the next line.
    blank_pending: bool,
}

struct Code {
    fence: Fence,
    highlighter: Highlighter,
}

impl MarkdownStream {
    pub(crate) fn new() -> Self {
        Self {
            partial: String::new(),
            block: Block::Between,
            emitted: false,
            block_started: false,
        }
    }

    /// The lines that `delta` completed.
    pub(crate) fn push(&mut self, delta: &str) -> Vec<Line> {
        self.partial.push_str(delta);
        let mut out = Vec::new();
        while let Some(end) = self.partial.find('\n') {
            let line: String = self.partial.drain(..=end).collect();
            self.accept(line.trim_end_matches(['\n', '\r']), &mut out);
        }
        out
    }

    /// The text of the line still being written, which is not markdown yet.
    pub(crate) fn tail(&self) -> &str {
        &self.partial
    }

    /// The lines of the text that has no line break after it, and of anything held back.
    pub(crate) fn finish(mut self) -> Vec<Line> {
        let mut out = Vec::new();
        let last = std::mem::take(&mut self.partial);
        if !last.is_empty() {
            self.accept(&last, &mut out);
        }
        self.open(Block::Between, &mut out);
        out
    }

    fn accept(&mut self, line: &str, out: &mut Vec<Line>) {
        match &mut self.block {
            Block::Code(code) => {
                if code.fence.closes(line) {
                    self.open(Block::Between, out);
                } else {
                    let spans = code.highlighter.line(line);
                    self.emit(vec![code_line(spans)], out);
                }
            }
            Block::Prose(_) | Block::Between => self.accept_prose(line, out),
        }
    }

    fn accept_prose(&mut self, line: &str, out: &mut Vec<Line>) {
        if let Some((fence, language)) = Fence::opening(line) {
            let code = Code {
                fence,
                highlighter: Highlighter::new(language),
            };
            self.open(Block::Code(code), out);
        } else if line.trim().is_empty() {
            if let Block::Prose(prose) = &mut self.block {
                prose.blank_pending = true;
            }
        } else {
            let continues = matches!(&self.block, Block::Prose(prose)
                if !prose.blank_pending || line.starts_with(char::is_whitespace));
            if !continues {
                self.open(Block::Prose(Prose::new()), out);
            }
            if let Block::Prose(prose) = &mut self.block {
                let lines = prose.push(line);
                self.emit(lines, out);
            }
        }
    }

    /// Closes the open block, emitting what it held back, and starts `block`.
    fn open(&mut self, block: Block, out: &mut Vec<Line>) {
        if let Block::Prose(prose) = &mut self.block {
            let rest = prose.finish();
            self.emit(rest, out);
        }
        self.block = block;
        self.block_started = false;
    }

    fn emit(&mut self, lines: Vec<Line>, out: &mut Vec<Line>) {
        if lines.is_empty() {
            return;
        }
        if self.emitted && !self.block_started {
            out.push(Line::blank());
        }
        self.block_started = true;
        self.emitted = true;
        out.extend(lines);
    }
}

impl Prose {
    fn new() -> Self {
        Self {
            source: String::new(),
            emitted: 0,
            blank_pending: false,
        }
    }

    /// Adds `line` and returns the lines it completed.
    ///
    /// A line holding a `|` is held back one line, because it may be a table header, which
    /// only the delimiter row after it reveals. A table that has formed emits nothing until
    /// its last row arrives, because only then can its columns be aligned.
    fn push(&mut self, line: &str) -> Vec<Line> {
        if std::mem::take(&mut self.blank_pending) {
            self.source.push('\n');
        }
        self.source.push_str(line);
        self.source.push('\n');
        let all = render(&self.source).len();
        let ready = if line.contains('|') {
            all.saturating_sub(1)
        } else {
            all
        };
        self.take(ready)
    }

    /// The lines that were held back.
    fn finish(&mut self) -> Vec<Line> {
        self.take(render(&self.source).len())
    }

    /// The not yet emitted `all` lines of a fresh render of the source.
    fn take(&mut self, all: usize) -> Vec<Line> {
        let mut lines = render(&self.source);
        let from = self.emitted.min(all);
        let new: Vec<Line> = lines.drain(from..all.min(lines.len())).collect();
        self.emitted = from + new.len();
        new
    }
}

/// The opening or closing line of a fenced code block.
struct Fence {
    marker: char,
    len: usize,
}

impl Fence {
    /// The fence an opening line starts, and the language of its info string.
    fn opening(line: &str) -> Option<(Self, &str)> {
        let (fence, info) = Self::parse(line)?;
        let language = info.split_whitespace().next().unwrap_or("");
        (fence.marker != '`' || !info.contains('`')).then_some((fence, language))
    }

    /// Whether `line` closes a block this fence opened.
    fn closes(&self, line: &str) -> bool {
        Self::parse(line).is_some_and(|(fence, info)| {
            fence.marker == self.marker && fence.len >= self.len && info.trim().is_empty()
        })
    }

    /// A line of up to three spaces, a run of three or more backticks or tildes, and the rest.
    fn parse(line: &str) -> Option<(Self, &str)> {
        let trimmed = line.trim_start_matches(' ');
        if line.len() - trimmed.len() > 3 {
            return None;
        }
        let marker = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'))?;
        let rest = trimmed.trim_start_matches(marker);
        let len = trimmed.len() - rest.len();
        (len >= 3).then_some((Self { marker, len }, rest.trim()))
    }
}

/// Code is indented under the prose around it.
fn code_indent() -> Vec<Span> {
    vec![Span::new("  ", Style::PLAIN)]
}

fn code_line(spans: Vec<Span>) -> Line {
    let mut all = code_indent();
    all.extend(spans);
    Line::new(all).with_hang(code_indent())
}

/// The lines of a markdown document with no streaming: all of `text`, rendered at once.
pub(crate) fn render_all(text: &str) -> Vec<Line> {
    let mut stream = MarkdownStream::new();
    let mut lines = stream.push(text);
    lines.extend(stream.finish());
    lines
}

/// Renders one block of prose with pulldown-cmark.
fn render(source: &str) -> Vec<Line> {
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut renderer = Renderer::default();
    for event in Parser::new_ext(source, options) {
        renderer.event(event);
    }
    renderer.finish()
}

/// Joins `cells` with `separator` as one run of spans.
fn join_cells(cells: impl IntoIterator<Item = Vec<Span>>, separator: &Span) -> Vec<Span> {
    let mut joined: Vec<Span> = Vec::new();
    for cell in cells {
        if !joined.is_empty() {
            joined.push(separator.clone());
        }
        joined.extend(cell);
    }
    joined
}

const BULLET: &str = "• ";
const QUOTE_BAR: &str = "│ ";
const RULE: &str = "───";
const CELL_SEPARATOR: &str = " │ ";

#[derive(Default)]
struct Renderer {
    lines: Vec<Line>,
    /// The line being built.
    spans: Vec<Span>,
    /// Inline styles, each including the ones below it.
    styles: Vec<Style>,
    lists: Vec<List>,
    quotes: usize,
    code: Option<CodeBlock>,
    links: Vec<Link>,
    /// Whether the next block starts with a blank line.
    gap: bool,
    /// The table being read, kept until it is complete so its columns can be aligned.
    table: Option<Table>,
}

/// A table's rows, each a list of cells, each cell a list of spans.
struct Table {
    rows: Vec<Vec<Vec<Span>>>,
    row: Vec<Vec<Span>>,
    cell: Vec<Span>,
}

struct List {
    /// The number of the next item; `None` for a bullet list.
    next: Option<u64>,
    /// The marker of an item whose first line is not out yet.
    marker: Option<String>,
    /// How far the current item's text is indented: the width of its marker.
    indent: usize,
}

impl Table {
    fn empty() -> Self {
        Self {
            rows: Vec::new(),
            row: Vec::new(),
            cell: Vec::new(),
        }
    }
}

struct CodeBlock {
    language: String,
    text: String,
}

struct Link {
    url: String,
    /// Where in `Renderer::spans` the link's text starts.
    text_from: usize,
}

impl Renderer {
    fn finish(mut self) -> Vec<Line> {
        self.flush();
        self.lines
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.text(&text),
            Event::Code(code) => {
                let style = self.style().with_role(Role::Accent);
                self.spans.push(Span::new(&code, style));
            }
            Event::SoftBreak | Event::HardBreak => self.flush(),
            Event::Rule => {
                self.begin_block();
                self.spans.push(Span::new(RULE, Style::part(Part::Border)));
                self.flush();
                self.gap = true;
            }
            Event::TaskListMarker(done) => {
                let mark = if done { "[x] " } else { "[ ] " };
                self.spans.push(Span::new(mark, Style::of(Role::Muted)));
            }
            Event::Html(html) => {
                for line in html.lines() {
                    self.text(line);
                    self.flush();
                }
            }
            Event::InlineHtml(html) | Event::InlineMath(html) | Event::DisplayMath(html) => {
                self.text(&html);
            }
            Event::FootnoteReference(label) => self.text(&format!("[^{label}]")),
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph | Tag::Table(_) => self.begin_block(),
            Tag::Heading { level, .. } => {
                self.begin_block();
                self.push_style(|style| style.bold().with_role(Role::Accent));
                self.text(&format!("{} ", "#".repeat(level as usize)));
            }
            Tag::BlockQuote(_) => {
                self.begin_block();
                self.quotes += 1;
            }
            Tag::CodeBlock(kind) => {
                self.begin_block();
                let language = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("").to_owned()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                self.code = Some(CodeBlock {
                    language,
                    text: String::new(),
                });
            }
            Tag::List(first) => {
                if self.lists.is_empty() {
                    self.begin_block();
                } else {
                    self.flush();
                }
                self.lists.push(List {
                    next: first,
                    marker: None,
                    indent: 0,
                });
            }
            Tag::Item => self.start_item(),
            Tag::Emphasis => self.push_style(Style::italic),
            Tag::Strong => self.push_style(Style::bold),
            Tag::TableHead => {
                self.begin_row();
                self.push_style(Style::bold);
            }
            Tag::Strikethrough => self.push_style(Style::strikethrough),
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                self.push_style(Style::underline);
                self.links.push(Link {
                    url: dest_url.into_string(),
                    text_from: self.spans.len(),
                });
            }
            Tag::TableRow => self.begin_row(),
            Tag::TableCell => self.begin_cell(),
            Tag::HtmlBlock
            | Tag::FootnoteDefinition(_)
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition
            | Tag::Superscript
            | Tag::Subscript
            | Tag::MetadataBlock(_) => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => {
                self.flush();
                self.gap = true;
            }
            TagEnd::Heading(_) => {
                self.flush();
                self.styles.pop();
                self.gap = true;
            }
            TagEnd::BlockQuote(_) => {
                self.quotes -= 1;
                self.gap = true;
            }
            TagEnd::CodeBlock => self.end_code_block(),
            TagEnd::List(_) => {
                self.lists.pop();
                self.gap = self.lists.is_empty();
            }
            TagEnd::Item => self.flush(),
            TagEnd::TableRow => self.end_row(),
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                self.styles.pop();
            }
            TagEnd::Link | TagEnd::Image => self.end_link(),
            TagEnd::TableCell => {
                if let Some(table) = &mut self.table {
                    table.row.push(std::mem::take(&mut table.cell));
                }
            }
            TagEnd::TableHead => {
                self.styles.pop();
                self.end_row();
            }
            TagEnd::Table => self.end_table(),
            TagEnd::HtmlBlock
            | TagEnd::FootnoteDefinition
            | TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition
            | TagEnd::Superscript
            | TagEnd::Subscript
            | TagEnd::MetadataBlock(_) => {}
        }
    }

    fn style(&self) -> Style {
        self.styles.last().copied().unwrap_or(Style::PLAIN)
    }

    fn push_style(&mut self, change: impl FnOnce(Style) -> Style) {
        let style = change(self.style());
        self.styles.push(style);
    }

    fn text(&mut self, text: &str) {
        // Inline text only arrives inside a cell while a table is open.
        if self.table.is_some() {
            let span = Span::new(text, self.style());
            if let Some(table) = &mut self.table {
                table.cell.push(span);
            }
            return;
        }
        match &mut self.code {
            Some(code) => code.text.push_str(text),
            None => self.spans.push(Span::new(text, self.style())),
        }
    }

    fn begin_row(&mut self) {
        self.table.get_or_insert_with(Table::empty).row = Vec::new();
    }

    fn begin_cell(&mut self) {
        if let Some(table) = &mut self.table {
            table.cell = Vec::new();
        }
    }

    fn end_row(&mut self) {
        if let Some(table) = &mut self.table {
            table.rows.push(std::mem::take(&mut table.row));
        }
    }

    /// Lays the table out once it is complete: every cell padded to its column's width, a
    /// divider under the header. An incomplete table (a stream that has not seen its last row
    /// yet) emits nothing, so it is never shown half-laid-out.
    fn end_table(&mut self) {
        let Some(table) = self.table.take() else {
            return;
        };
        // A table with a header but no body row yet is still forming.
        if table.rows.len() < 2 {
            return;
        }
        let columns = table.rows.iter().map(std::vec::Vec::len).max().unwrap_or(0);
        let widths: Vec<usize> = (0..columns)
            .map(|column| {
                table
                    .rows
                    .iter()
                    .filter_map(|row| row.get(column))
                    .map(|cell| cell.iter().map(Span::width).sum::<usize>())
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        for (index, row) in table.rows.into_iter().enumerate() {
            if index == 1 {
                let divider: Vec<Span> = join_cells(
                    widths.iter().map(|width| {
                        vec![Span::new(&"─".repeat(*width), Style::part(Part::Border))]
                    }),
                    &Span::new("─┼─", Style::part(Part::Border)),
                );
                self.emit(Line::new(divider));
            }
            let line = Line::new(join_cells(
                row.into_iter().enumerate().map(|(column, cell)| {
                    let width = widths.get(column).copied().unwrap_or(0);
                    let mut padded = cell;
                    let used: usize = padded.iter().map(Span::width).sum();
                    if used < width {
                        padded.push(Span::new(&" ".repeat(width - used), Style::PLAIN));
                    }
                    padded
                }),
                &Span::new(CELL_SEPARATOR, Style::part(Part::Border)),
            ));
            self.emit(line);
        }
        self.gap = true;
    }

    fn start_item(&mut self) {
        if let Some(list) = self.lists.last_mut() {
            let marker = match &mut list.next {
                Some(number) => {
                    let marker = format!("{number}. ");
                    *number += 1;
                    marker
                }
                None => BULLET.to_owned(),
            };
            list.indent = Span::new(&marker, Style::PLAIN).width();
            list.marker = Some(marker);
        }
    }

    fn end_code_block(&mut self) {
        let Some(code) = self.code.take() else { return };
        let mut highlighter = Highlighter::new(&code.language);
        for line in code.text.lines() {
            let spans = highlighter.line(line);
            self.emit(code_line(spans));
        }
        self.gap = true;
    }

    /// Closes a link, showing where it goes unless its text already says.
    fn end_link(&mut self) {
        self.styles.pop();
        let Some(link) = self.links.pop() else { return };
        let text: String = self
            .spans
            .iter()
            .skip(link.text_from)
            .map(|span| span.text.as_str())
            .collect();
        if !link.url.is_empty() && text != link.url {
            let target = format!(" ({})", link.url);
            self.spans.push(Span::new(&target, Style::of(Role::Muted)));
        }
    }

    fn begin_block(&mut self) {
        if std::mem::take(&mut self.gap) {
            let bars = self.quote_prefix();
            self.lines.push(Line::new(bars));
        }
    }

    fn flush(&mut self) {
        let has_marker = self.lists.iter().any(|list| list.marker.is_some());
        if self.spans.is_empty() && !has_marker {
            return;
        }
        let spans = std::mem::take(&mut self.spans);
        self.emit(Line::new(spans));
    }

    /// Adds `line` to the output, inside the quotes and lists it is in.
    fn emit(&mut self, body: Line) {
        let mut prefix = self.quote_prefix();
        let mut hang = prefix.clone();
        for list in &mut self.lists {
            let indent = Span::new(&" ".repeat(list.indent), Style::PLAIN);
            match list.marker.take() {
                Some(marker) => prefix.push(Span::new(&marker, Style::of(Role::Muted))),
                None => prefix.push(indent.clone()),
            }
            hang.push(indent);
        }
        prefix.extend(body.spans);
        hang.extend(body.hang);
        self.lines.push(Line::new(prefix).with_hang(hang));
    }

    fn quote_prefix(&self) -> Vec<Span> {
        (0..self.quotes)
            .map(|_| Span::new(QUOTE_BAR, Style::part(Part::Border)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rendered(text: &str) -> String {
        render_all(text)
            .iter()
            .map(Line::annotated)
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn inline_styles_and_blocks() {
        insta::assert_snapshot!(rendered(
            "# Title\n\nSome *emphasis*, **strong**, `code` and ~~gone~~.\n\n---\n\nSee [the docs](https://example.com)."
        ));
    }

    #[test]
    fn a_link_whose_text_is_its_url_is_not_repeated() {
        assert_eq!(
            rendered("<https://example.com>"),
            "‹underline: https://example.com›"
        );
    }

    #[test]
    fn lists_nest_and_number() {
        insta::assert_snapshot!(rendered(
            "- one\n- two\n  - nested\n\n1. first\n2. second\n\n- [x] done\n- [ ] todo"
        ));
    }

    #[test]
    fn block_quotes_carry_their_bar() {
        insta::assert_snapshot!(rendered("> quoted\n> text\n\nafter"));
    }

    #[test]
    fn fenced_code_is_highlighted_and_indented() {
        insta::assert_snapshot!(rendered(
            "before\n```rust\nlet s = \"hi\"; // note\n```\nafter"
        ));
    }

    #[test]
    fn code_in_a_list_item_is_rendered_in_place() {
        insta::assert_snapshot!(rendered("- item\n\n      indented code\n\n- next"));
    }

    #[test]
    fn tables_are_aligned_with_a_divider_under_the_header() {
        insta::assert_snapshot!(rendered("| a | b |\n|---|---|\n| 1 | 2 |\n\nafter"));
    }

    #[test]
    fn a_table_is_emitted_aligned_once_its_last_row_arrives() {
        let mut stream = MarkdownStream::new();

        assert_eq!(stream.push("| a | bb |\n"), []);
        assert_eq!(stream.push("|---|----|\n"), []);
        let laid_out = stream.push("| 1 | 2 |\n");

        assert_eq!(
            laid_out.iter().map(Line::annotated).collect::<Vec<_>>(),
            [
                "‹bold: a›‹border:  │ ›‹bold: bb›",
                "‹border: ─›‹border: ─┼─›‹border: ──›"
            ]
        );
        assert_eq!(
            stream
                .finish()
                .iter()
                .map(Line::annotated)
                .collect::<Vec<_>>(),
            ["1‹border:  │ ›2 "]
        );
    }

    #[test]
    fn a_pipe_in_ordinary_text_is_only_delayed_by_a_line() {
        let mut stream = MarkdownStream::new();

        assert_eq!(stream.push("use a | b\n"), []);
        let next = stream.push("then c\n");

        assert_eq!(
            next.iter().map(Line::text).collect::<Vec<_>>(),
            ["use a | b", "then c"]
        );
        assert_eq!(stream.finish(), []);
    }

    #[test]
    fn html_is_shown_as_text() {
        assert_eq!(rendered("<div>hi</div>"), "<div>hi</div>");
    }

    #[test]
    fn lines_commit_as_they_complete() {
        let mut stream = MarkdownStream::new();

        assert_eq!(stream.push("Hello wor"), []);
        assert_eq!(stream.tail(), "Hello wor");
        let first = stream.push("ld\nsecond");

        assert_eq!(
            first.iter().map(Line::text).collect::<Vec<_>>(),
            ["Hello world"]
        );
        assert_eq!(stream.tail(), "second");
        assert_eq!(
            stream.finish().iter().map(Line::text).collect::<Vec<_>>(),
            ["second"]
        );
    }

    #[test]
    fn streaming_in_small_pieces_renders_what_one_push_does() {
        let text = "# Head\n\nA *para*\nover two lines.\n\n```rust\nlet x = 1;\n```\n\n- a\n- b\n";
        let mut stream = MarkdownStream::new();
        let mut lines: Vec<Line> = text
            .chars()
            .flat_map(|c| stream.push(&c.to_string()))
            .collect();
        lines.extend(stream.finish());

        assert_eq!(lines, render_all(text));
    }

    #[test]
    fn an_unclosed_fence_streams_its_lines() {
        let mut stream = MarkdownStream::new();

        let lines = stream.push("```py\nprint(1)\nprint(2)\n");

        assert_eq!(
            lines.iter().map(Line::text).collect::<Vec<_>>(),
            ["  print(1)", "  print(2)"]
        );
    }

    #[test]
    fn blocks_are_set_off_by_one_blank_line() {
        let text = "one\n\n\n\ntwo\n```\ncode\n```\nthree";

        assert_eq!(
            render_all(text).iter().map(Line::text).collect::<Vec<_>>(),
            ["one", "", "two", "", "  code", "", "three"]
        );
    }

    #[test]
    fn an_indented_line_after_a_blank_continues_the_list_item() {
        let lines = render_all("- one\n\n  still one\n\n- two");

        assert_eq!(
            lines.iter().map(Line::text).collect::<Vec<_>>(),
            ["• one", "", "  still one", "", "• two"]
        );
    }
}
