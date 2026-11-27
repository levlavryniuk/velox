//! The page `/keymap` opens in the pager: every Focus in the order routing walks them, and in
//! each the actions with the keys they have now.
//!
//! It is written from the live keymap each time it is asked for, so it is right after a
//! `/reload`, and it is only ever shown in the pager: it is not part of the conversation.

use std::path::Path;

use velox_engine::{CommandInfo, ModelChoice};

use crate::keymap::{Binding, Focus, Key, Keymap, Listed, Parameterized, Standing, Target};
use crate::style::{Line, Role, Span, Style};

/// What `/keymap` shows besides the keymap itself.
pub(crate) struct Page<'a> {
    pub(crate) keymap: &'a Keymap,
    /// The file the keymap is read from, when there is one.
    pub(crate) path: Option<&'a Path>,
    /// Why the last reload of the keymap failed, when it did and the keymap is the one from
    /// before.
    pub(crate) failure: Option<&'a str>,
    /// The models on offer right now.
    pub(crate) models: &'a [ModelChoice],
    /// The commands that can be run right now.
    pub(crate) commands: &'a [CommandInfo],
}

impl Page<'_> {
    pub(crate) fn lines(&self) -> Vec<Line> {
        let focuses = Focus::ALL.map(|focus| (focus, self.keymap.listing(focus)));
        let id_width = focuses
            .iter()
            .flat_map(|(_, listing)| listing.iter().map(|listed| listed.id))
            .chain(Parameterized::ALL.map(Parameterized::id))
            .map(str::len)
            .max()
            .unwrap_or(0);
        let mut lines = vec![heading("Keymap"), Line::blank()];
        lines.extend(ROUTING.iter().map(|text| muted(text)));
        lines.push(Line::blank());
        lines.extend(self.file());
        for (focus, listing) in &focuses {
            lines.push(Line::blank());
            lines.push(focus_heading(*focus));
            lines.extend(listing.iter().flat_map(|listed| action(listed, id_width)));
            lines.extend(
                focus
                    .fixed_keys()
                    .into_iter()
                    .flat_map(|(keys, description)| fixed(keys, description, id_width)),
            );
            if *focus == Focus::App {
                let bound = self.keymap.bound();
                lines.extend(bound.iter().flat_map(|bound| self.target(bound, id_width)));
            }
        }
        lines
    }

    /// Which file the keymap comes from, and why a reload of it did not take.
    fn file(&self) -> Vec<Line> {
        let location = self.path.map_or_else(
            || "none, so these are the defaults".to_owned(),
            |path| path.display().to_string(),
        );
        let mut lines = vec![Line::new(vec![
            label("keybinds.toml  "),
            Span::new(&location, Style::PLAIN),
        ])];
        if let Some(failure) = self.failure {
            lines.push(Line::styled(
                "The last reload failed, so this is the last good keymap:",
                Style::of(Role::Error),
            ));
            lines.extend(
                failure
                    .lines()
                    .map(|problem| Line::styled(&format!("  {problem}"), Style::of(Role::Error))),
            );
        }
        lines
    }

    /// The keys the user bound to a target: the action, the keys, and what they aim at.
    fn target(&self, bound: &Binding, id_width: usize) -> [Line; 2] {
        let mut aim = vec![Span::new(
            &format!("    {}", bound.target),
            Style::of(Role::Muted),
        )];
        if let Some(reason) = self.unavailable(&bound.target) {
            aim.push(Span::new(
                &format!("  (unavailable: {reason})"),
                Style::of(Role::Warning),
            ));
        }
        [
            entry(
                bound.kind.id(),
                id_width,
                Span::new(&keys_text(&bound.keys), Style::PLAIN),
                false,
            ),
            Line::new(aim),
        ]
    }

    /// Why `target` cannot be reached right now, when it cannot.
    fn unavailable(&self, target: &Target) -> Option<&'static str> {
        match target {
            Target::Command { name, .. } => {
                let known = self.commands.iter().any(|command| command.name == *name);
                (!known).then_some("no plugin or skill has that command right now")
            }
            Target::Model { model, .. } => {
                let offered = self.models.iter().any(|choice| choice.reference == *model);
                (!offered).then_some("no provider offers that model right now")
            }
            Target::Thinking(_) => None,
        }
    }
}

/// How a key is looked up, in words: the Focuses of each surface, innermost first.
const ROUTING: [&str; 9] = [
    "A key is looked up from the innermost Focus outwards:",
    "  main draft            completion (while it shows), draft, input, app, conversation",
    "  model picker          model_picker, picker, dialog, conversation",
    "  other pickers         picker, dialog, conversation",
    "  a yes or no question  confirm, dialog, conversation",
    "  a text form           input, dialog, conversation",
    "  a questionnaire       questionnaire, dialog, conversation",
    "  writing an answer     typing first, then input, questionnaire, dialog, conversation",
    "An action with nothing to do lets the key fall on to the next Focus out.",
];

fn heading(text: &str) -> Line {
    Line::styled(text, Style::of(Role::Accent).bold())
}

fn muted(text: &str) -> Line {
    Line::styled(text, Style::of(Role::Muted))
}

fn label(text: &str) -> Span {
    Span::new(text, Style::of(Role::Muted))
}

fn focus_heading(focus: Focus) -> Line {
    Line::new(vec![
        Span::new(&format!("[{focus}]"), Style::of(Role::Accent).bold()),
        label(&format!("  {}", focus.description())),
    ])
}

/// An action: its id and keys, then what it does.
fn action(listed: &Listed, id_width: usize) -> [Line; 2] {
    let keys = match listed.standing {
        Standing::Disabled => Span::new("disabled", Style::of(Role::Error)),
        Standing::Default | Standing::Custom if listed.keys.is_empty() => {
            Span::new("unbound", Style::of(Role::Dim))
        }
        Standing::Default | Standing::Custom => Span::new(&keys_text(&listed.keys), Style::PLAIN),
    };
    let custom = listed.standing == Standing::Custom;
    [
        entry(listed.id, id_width, keys, custom),
        Line::styled(
            &format!("    {}", listed.description),
            Style::of(Role::Muted),
        ),
    ]
}

/// Keys that no action has and that cannot be rebound: the keys, and what they do.
fn fixed(keys: &str, description: &str, id_width: usize) -> [Line; 2] {
    [
        entry(
            keys,
            id_width,
            Span::new("fixed", Style::of(Role::Dim)),
            false,
        ),
        Line::styled(&format!("    {description}"), Style::of(Role::Muted)),
    ]
}

/// The line that names an action and the keys it has, marked when they are not the defaults.
fn entry(id: &str, id_width: usize, keys: Span, custom: bool) -> Line {
    let name = Span::new(&format!("  {id:<id_width$}  "), Style::of(Role::Accent));
    let mut spans = vec![name, keys];
    if custom {
        spans.push(Span::new("  (custom)", Style::of(Role::Warning)));
    }
    Line::new(spans)
}

/// `keys` as they are written in `keybinds.toml`, with the first being the one hints show.
fn keys_text(keys: &[Key]) -> String {
    keys.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}
