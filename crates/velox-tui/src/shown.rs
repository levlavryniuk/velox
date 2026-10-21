//! What plugins show without asking: statuses for the footer and widgets above the editor. Each
//! belongs to the plugin that set it, under a key of its own, and is shown in config order.

use velox_protocol::StyledLine;

use crate::style::{Line, sanitize};

/// A status or a widget, and whose it is.
struct Item<T> {
    plugin: String,
    key: String,
    value: T,
}

pub(crate) struct Shown {
    /// The plugins in config order, which is the order their items are shown in.
    order: Vec<String>,
    statuses: Vec<Item<String>>,
    widgets: Vec<Item<Vec<Line>>>,
}

impl Shown {
    pub(crate) fn new(order: Vec<String>) -> Self {
        Self {
            order,
            statuses: Vec::new(),
            widgets: Vec::new(),
        }
    }

    /// The plugins are these, in this order, from now on.
    pub(crate) fn set_order(&mut self, order: Vec<String>) {
        self.order = order;
    }

    /// Forgets everything: the plugins that showed it are gone.
    pub(crate) fn clear(&mut self) {
        self.statuses.clear();
        self.widgets.clear();
    }

    /// Shows `text` as the status `key` of `plugin`, or takes it away when there is none. A
    /// status is one line.
    pub(crate) fn set_status(&mut self, plugin: String, key: String, text: Option<String>) {
        let line = text
            .map(|text| sanitize(&text.lines().collect::<Vec<_>>().join(" ")))
            .filter(|line| !line.trim().is_empty());
        put(&mut self.statuses, plugin, key, line);
    }

    /// Shows `lines` as the widget `key` of `plugin`, or takes it away when there are none.
    pub(crate) fn set_widget(&mut self, plugin: String, key: String, lines: &[StyledLine]) {
        let lines: Vec<Line> = lines.iter().map(Line::from_styled).collect();
        put(
            &mut self.widgets,
            plugin,
            key,
            (!lines.is_empty()).then_some(lines),
        );
    }

    /// The statuses, in plugin order and the order each plugin set them in.
    pub(crate) fn statuses(&self) -> Vec<String> {
        self.in_order(&self.statuses)
            .map(|item| item.value.clone())
            .collect()
    }

    /// The lines of every widget, in plugin order and the order each plugin set them in.
    pub(crate) fn widgets(&self) -> Vec<Line> {
        self.in_order(&self.widgets)
            .flat_map(|item| item.value.iter().cloned())
            .collect()
    }

    fn in_order<'a, T>(&self, items: &'a [Item<T>]) -> impl Iterator<Item = &'a Item<T>> {
        let rank = |item: &Item<T>| {
            self.order
                .iter()
                .position(|plugin| *plugin == item.plugin)
                .unwrap_or(usize::MAX)
        };
        let mut ranked: Vec<&Item<T>> = items.iter().collect();
        ranked.sort_by_key(|item| rank(item));
        ranked.into_iter()
    }
}

/// Sets, replaces or removes the item of `plugin` under `key`.
fn put<T>(items: &mut Vec<Item<T>>, plugin: String, key: String, value: Option<T>) {
    let existing = items
        .iter()
        .position(|item| item.plugin == plugin && item.key == key);
    match (existing, value) {
        (Some(index), Some(value)) => {
            if let Some(item) = items.get_mut(index) {
                item.value = value;
            }
        }
        (Some(index), None) => {
            items.remove(index);
        }
        (None, Some(value)) => items.push(Item { plugin, key, value }),
        (None, None) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown() -> Shown {
        Shown::new(vec!["first".to_owned(), "second".to_owned()])
    }

    fn status(shown: &mut Shown, plugin: &str, key: &str, text: Option<&str>) {
        shown.set_status(plugin.to_owned(), key.to_owned(), text.map(str::to_owned));
    }

    #[test]
    fn statuses_follow_the_config_order_whoever_spoke_first() {
        let mut shown = shown();
        status(&mut shown, "second", "a", Some("two"));
        status(&mut shown, "first", "a", Some("one"));
        status(&mut shown, "first", "b", Some("one more"));

        assert_eq!(shown.statuses(), ["one", "one more", "two"]);
    }

    #[test]
    fn setting_a_key_again_replaces_it_in_place_and_no_text_removes_it() {
        let mut shown = shown();
        status(&mut shown, "first", "a", Some("old"));
        status(&mut shown, "first", "b", Some("keeps"));
        status(&mut shown, "first", "a", Some("new"));
        assert_eq!(shown.statuses(), ["new", "keeps"]);

        status(&mut shown, "first", "a", None);
        status(&mut shown, "first", "b", Some("  "));

        assert_eq!(shown.statuses(), Vec::<String>::new());
    }

    #[test]
    fn two_plugins_may_use_the_same_key() {
        let mut shown = shown();
        status(&mut shown, "first", "git", Some("main"));
        status(&mut shown, "second", "git", Some("dev"));

        assert_eq!(shown.statuses(), ["main", "dev"]);
    }

    #[test]
    fn a_plugin_that_is_not_in_the_order_comes_last() {
        let mut shown = shown();
        status(&mut shown, "gone", "a", Some("stale"));
        status(&mut shown, "second", "a", Some("two"));

        assert_eq!(shown.statuses(), ["two", "stale"]);
    }

    #[test]
    fn a_status_is_one_line_without_control_characters() {
        let mut shown = shown();
        status(&mut shown, "first", "a", Some("up\nto date\u{1b}[31m"));

        assert_eq!(shown.statuses(), ["up to date[31m"]);
    }

    #[test]
    fn a_widget_without_lines_is_removed() {
        let mut shown = shown();
        let plain = |text: &str| StyledLine::plain(text);
        shown.set_widget(
            "first".to_owned(),
            "todo".to_owned(),
            &[plain("a"), plain("b")],
        );
        assert_eq!(shown.widgets().len(), 2);

        shown.set_widget("first".to_owned(), "todo".to_owned(), &[]);

        assert_eq!(shown.widgets(), Vec::<Line>::new());
    }
}
