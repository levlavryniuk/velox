//! Streaming markdown: assistant text in, finished styled lines out.
//!
//! Text is committed a line at a time, so a half-written construct never reaches scrollback.
//! A small line-based chunker keeps the work linear: a prose block is parsed by pulldown-cmark
//! and left behind when the next one starts, and fenced code is highlighted a line at a time as
//! it arrives. Committed lines are never revised, so a construct that only a later line
//! reveals (a setext heading) shows up as plain text first. What a later line may still change
//! (a line that may be a table's header, a table that may take more rows) is held back and
//! shown as it stands until it settles.
//!
//! A code block ends with a button that copies it as it was written, which a selection cannot:
//! the rows it takes are indented and wrapped.

use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::highlight::Highlighter;
use crate::style::{Figure, Line, Role, Span, Style};
use crate::table::{Align, Cell, Table};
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
    /// The lines rendered and not emitted, because a later line may still change them.
    held: Vec<Line>,
    /// A blank line was read; whether it ends the block depends on the next line.
    blank_pending: bool,
}

struct Code {
    fence: Fence,
    highlighter: Highlighter,
    /// The lines read so far, as they were written.
    text: String,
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

    /// What is not committed yet, as it stands: the lines held back, and the text of the line
    /// still being written, which is not markdown yet.
    pub(crate) fn pending(&self) -> Vec<Line> {
        let mut lines = match &self.block {
            Block::Prose(prose) => prose.held.clone(),
            Block::Between | Block::Code(_) => Vec::new(),
        };
        if !lines.is_empty() && self.emitted && !self.block_started {
            lines.insert(0, Line::blank());
        }
        if !self.partial.is_empty() {
            lines.push(Line::plain(&self.partial));
        }
        lines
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
                    code.text.push_str(code.fence.unindented(line));
                    code.text.push('\n');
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
                text: String::new(),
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

    /// Closes the open block, emitting what it held back or ends with, and starts `block`.
    fn open(&mut self, block: Block, out: &mut Vec<Line>) {
        let rest = match &mut self.block {
            Block::Prose(prose) => prose.finish(),
            Block::Code(code) => copy_button(&code.text).into_iter().collect(),
            Block::Between => Vec::new(),
        };
        self.emit(rest, out);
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
            held: Vec::new(),
            blank_pending: false,
        }
    }

    /// Adds `line` and returns the lines it settled.
    ///
    /// A line holding a `|` holds back the last line, because it may be a table header, which
    /// only the delimiter row after it reveals. A table that ends the block is held back too,
    /// because the next line may be another of its rows, and so is the button of a code block,
    /// which the next line of code comes before.
    fn push(&mut self, line: &str) -> Vec<Line> {
        if std::mem::take(&mut self.blank_pending) {
            self.source.push('\n');
        }
        self.source.push_str(line);
        self.source.push('\n');
        let lines = render(&self.source);
        let may_grow = lines.last().is_some_and(|last| {
            matches!(last.figure, Some(Figure::Table(_))) || last.copy_button.is_some()
        });
        let unsettled = usize::from(line.contains('|') || may_grow);
        let settled = lines.len().saturating_sub(unsettled);
        self.settle(lines, settled)
    }

    /// The lines that were held back.
    fn finish(&mut self) -> Vec<Line> {
        let lines = render(&self.source);
        let settled = lines.len();
        self.settle(lines, settled)
    }

    /// The first `settled` of a fresh render's `lines` that were not emitted yet; the rest are
    /// held.
    fn settle(&mut self, mut lines: Vec<Line>, settled: usize) -> Vec<Line> {
        self.held = lines.split_off(settled);
        let new = lines.split_off(self.emitted.min(settled));
        self.emitted = settled;
        new
    }
}

/// The opening or closing line of a fenced code block.
struct Fence {
    marker: char,
    len: usize,
    /// How many spaces the opening line is set in by, which are not the code's on any line.
    indent: usize,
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

    /// A line of the block as it was written: without the spaces the fence is set in by.
    fn unindented<'a>(&self, line: &'a str) -> &'a str {
        let spaces = line.len() - line.trim_start_matches(' ').len();
        line.get(spaces.min(self.indent)..).unwrap_or(line)
    }

    /// A line of up to three spaces, a run of three or more backticks or tildes, and the rest.
    fn parse(line: &str) -> Option<(Self, &str)> {
        let trimmed = line.trim_start_matches(' ');
        let indent = line.len() - trimmed.len();
        if indent > 3 {
            return None;
        }
        let marker = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'))?;
        let rest = trimmed.trim_start_matches(marker);
        let len = trimmed.len() - rest.len();
        let fence = Self {
            marker,
            len,
            indent,
        };
        (len >= 3).then_some((fence, rest.trim()))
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

/// What the button under a code block says.
const COPY: &str = "[copy]";

/// The button under a code block, which copies `code` as it was written, without the line break
/// that ends it; `None` for a block with nothing in it.
fn copy_button(code: &str) -> Option<Line> {
    let code = code.strip_suffix('\n').unwrap_or(code);
    if code.is_empty() {
        return None;
    }
    let mut button = code_indent();
    button.push(Span::new(COPY, Style::of(Role::Muted)));
    let mut button = Line::new(button);
    button.copy_button = Some(code.to_owned());
    Some(button)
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

const BULLET: &str = "• ";
const QUOTE_BAR: &str = "│ ";
const RULE: &str = "───";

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
    /// The table being read, kept until it is complete, since its layout waits for the width.
    table: Option<OpenTable>,
}

/// A table being read: its complete rows, and the row and the cell still being read.
struct OpenTable {
    table: Table,
    row: Vec<Cell>,
    cell: Cell,
}

struct List {
    /// The number of the next item; `None` for a bullet list.
    next: Option<u64>,
    /// The marker of an item whose first line is not out yet.
    marker: Option<String>,
    /// How far the current item's text is indented: the width of its marker.
    indent: usize,
}

impl OpenTable {
    fn new(alignments: &[Alignment]) -> Self {
        let columns = alignments
            .iter()
            .map(|alignment| match alignment {
                Alignment::None | Alignment::Left => Align::Left,
                Alignment::Center => Align::Center,
                Alignment::Right => Align::Right,
            })
            .collect();
        Self {
            table: Table {
                columns,
                header: Vec::new(),
                body: Vec::new(),
            },
            row: Vec::new(),
            cell: Vec::new(),
        }
    }

    fn end_cell(&mut self) {
        self.row.push(std::mem::take(&mut self.cell));
    }

    fn end_header(&mut self) {
        self.table.header = std::mem::take(&mut self.row);
    }

    fn end_row(&mut self) {
        self.table.body.push(std::mem::take(&mut self.row));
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
                self.inline().push(Span::new(&code, style));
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
                self.inline().push(Span::new(mark, Style::of(Role::Muted)));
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
            Tag::Paragraph => self.begin_block(),
            Tag::Table(alignments) => {
                self.begin_block();
                self.table = Some(OpenTable::new(&alignments));
            }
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
            Tag::Strong | Tag::TableHead => self.push_style(Style::bold),
            Tag::Strikethrough => self.push_style(Style::strikethrough),
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                self.push_style(Style::underline);
                let text_from = self.inline().len();
                self.links.push(Link {
                    url: dest_url.into_string(),
                    text_from,
                });
            }
            Tag::TableRow
            | Tag::TableCell
            | Tag::HtmlBlock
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
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                self.styles.pop();
            }
            TagEnd::Link | TagEnd::Image => self.end_link(),
            TagEnd::TableCell => {
                if let Some(table) = &mut self.table {
                    table.end_cell();
                }
            }
            TagEnd::TableHead => {
                self.styles.pop();
                if let Some(table) = &mut self.table {
                    table.end_header();
                }
            }
            TagEnd::TableRow => {
                if let Some(table) = &mut self.table {
                    table.end_row();
                }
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
        if let Some(code) = &mut self.code {
            code.text.push_str(text);
            return;
        }
        let span = Span::new(text, self.style());
        self.inline().push(span);
    }

    /// Where inline content goes: the cell being read while a table is open, else the line
    /// being built.
    fn inline(&mut self) -> &mut Vec<Span> {
        match &mut self.table {
            Some(table) => &mut table.cell,
            None => &mut self.spans,
        }
    }

    fn end_table(&mut self) {
        let Some(open) = self.table.take() else {
            return;
        };
        self.emit(Line::figure(Figure::Table(open.table)));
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
        if let Some(button) = copy_button(&code.text) {
            self.emit(button);
        }
        self.gap = true;
    }

    /// Closes a link, showing where it goes unless its text already says.
    fn end_link(&mut self) {
        self.styles.pop();
        let Some(link) = self.links.pop() else { return };
        let spans = self.inline();
        let text: String = spans
            .iter()
            .skip(link.text_from)
            .map(|span| span.text.as_str())
            .collect();
        if !link.url.is_empty() && text != link.url {
            let target = format!(" ({})", link.url);
            spans.push(Span::new(&target, Style::of(Role::Muted)));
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
        self.lines.push(body.prefixed(prefix, hang));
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
    use crate::wrap::wrap;

    fn rendered(text: &str) -> String {
        render_all(text)
            .iter()
            .map(Line::annotated)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// `lines` as the rows they wrap to at `width`, styles marked.
    fn drawn(lines: &[Line], width: usize) -> String {
        lines
            .iter()
            .flat_map(|line| wrap(line, width))
            .map(|row| row.annotated())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// `lines` as the text of the rows they wrap to at `width`.
    fn texts(lines: &[Line], width: usize) -> Vec<String> {
        lines
            .iter()
            .flat_map(|line| wrap(line, width))
            .map(|row| row.text())
            .collect()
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
    fn a_table_keeps_its_cells_inline_content_and_fits_the_width_it_is_wrapped_to() {
        let lines = render_all(
            "| Flag | What it does | Default |\n\
             |:-----|:-------------|--------:|\n\
             | `-v` | prints **every** step the agent takes | `false` |\n\
             | `-q` | see [docs](https://q.example) | `1` |",
        );

        insta::assert_snapshot!(drawn(&lines, 44));
    }

    #[test]
    fn a_table_in_a_quote_has_the_bar_before_every_row() {
        let lines = render_all("> | a |\n> |---|\n> | 1 |");

        assert_eq!(
            texts(&lines, 80),
            ["│ ┌───┐", "│ │ a │", "│ ├───┤", "│ │ 1 │", "│ └───┘"]
        );
    }

    #[test]
    fn a_streamed_table_is_pending_as_it_stands_until_its_block_ends() {
        let mut stream = MarkdownStream::new();

        assert_eq!(stream.push("| a | b |\n|---|---|\n| 1 | 2 |\n"), []);
        assert_eq!(
            texts(&stream.pending(), 80),
            [
                "┌───┬───┐",
                "│ a │ b │",
                "├───┼───┤",
                "│ 1 │ 2 │",
                "└───┴───┘"
            ]
        );
        assert_eq!(stream.push("| 333 | 4 |\n\n"), []);
        let committed = stream.push("after\n");

        assert_eq!(
            texts(&committed, 80),
            [
                "┌─────┬───┐",
                "│ a   │ b │",
                "├─────┼───┤",
                "│ 1   │ 2 │",
                "│ 333 │ 4 │",
                "└─────┴───┘",
                "",
                "after",
            ]
        );
        assert_eq!(stream.pending(), []);
    }

    #[test]
    fn a_pipe_in_ordinary_text_is_only_delayed_by_a_line() {
        let mut stream = MarkdownStream::new();

        assert_eq!(stream.push("use a | b\n"), []);
        assert_eq!(texts(&stream.pending(), 80), ["use a | b"]);
        let next = stream.push("then c\n");

        assert_eq!(texts(&next, 80), ["use a | b", "then c"]);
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
        assert_eq!(texts(&stream.pending(), 80), ["Hello wor"]);
        let first = stream.push("ld\nsecond");

        assert_eq!(texts(&first, 80), ["Hello world"]);
        assert_eq!(texts(&stream.pending(), 80), ["second"]);
        assert_eq!(texts(&stream.finish(), 80), ["second"]);
    }

    #[test]
    fn streaming_in_small_pieces_renders_what_one_push_does() {
        let text = "# Head\n\nA *para*\nover two lines.\n\n```rust\nlet x = 1;\n```\n\n- a\n- b\n\n\
                    | x | y |\n|---|---|\n| 1 | 2 |\n\nend\n";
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
            ["one", "", "two", "", "  code", "  [copy]", "", "three"]
        );
    }

    #[test]
    fn a_code_block_ends_with_a_button_that_copies_it_as_it_was_written() {
        let copies = |text: &str| -> Vec<String> {
            render_all(text)
                .into_iter()
                .filter_map(|line| line.copy_button)
                .collect()
        };

        assert_eq!(
            copies("Here:\n```\nDear Ann,\n\n\tsee  you soon.\n```\nafter"),
            ["Dear Ann,\n\n\tsee  you soon."]
        );
        assert_eq!(copies("```sh\nstill open"), ["still open"]);
        assert_eq!(copies("- item\n\n  ```\n  in a list\n  ```"), ["in a list"]);
        assert_eq!(copies("```\n```\nno code, no button"), [] as [&str; 0]);
    }

    #[test]
    fn the_button_of_code_in_a_quote_waits_for_the_last_line_of_it() {
        let lines = render_all("> ```\n> a\n> b\n> ```\n> after");

        assert_eq!(
            texts(&lines, 80),
            ["│   a", "│   b", "│   [copy]", "│ ", "│ after"]
        );
        let copies: Vec<_> = lines
            .iter()
            .filter_map(|l| l.copy_button.as_deref())
            .collect();
        assert_eq!(copies, ["a\nb"]);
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
