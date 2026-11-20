//! Where the viewport is on the conversation, and the scrollbar that shows it.

use std::ops::Range;

/// Which way the conversation scrolls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    /// Towards the start of the conversation.
    Up,
    /// Towards the latest.
    Down,
}

/// The first row of the conversation on show, or the end of it while the viewport follows.
///
/// Following is how the latest stays in view as it streams in. Scrolling up ends it, and what
/// the user reads stays where it is however much is added below; scrolling back to the end
/// resumes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Scroll {
    top: usize,
    following: bool,
}

impl Default for Scroll {
    fn default() -> Self {
        Self {
            top: 0,
            following: true,
        }
    }
}

impl Scroll {
    pub(crate) fn is_following(self) -> bool {
        self.following
    }

    /// The first row on show in a viewport of `height` rows over `total` rows.
    pub(crate) fn top(&mut self, total: usize, height: usize) -> usize {
        self.to(self.top, total, height);
        self.top
    }

    /// Scrolls to the row `top`, or as near it as the conversation goes.
    pub(crate) fn to(&mut self, top: usize, total: usize, height: usize) {
        let last = total.saturating_sub(height);
        self.top = if self.following && top == self.top {
            last
        } else {
            top.min(last)
        };
        self.following = self.top == last;
    }

    /// Scrolls half a viewport.
    pub(crate) fn half_page(&mut self, way: Way, total: usize, height: usize) {
        let step = (height / 2).max(1);
        match way {
            Way::Up => self.up(step, total, height),
            Way::Down => self.down(step, total, height),
        }
    }

    pub(crate) fn up(&mut self, rows: usize, total: usize, height: usize) {
        let top = self.top(total, height);
        self.to(top.saturating_sub(rows), total, height);
    }

    pub(crate) fn down(&mut self, rows: usize, total: usize, height: usize) {
        let top = self.top(total, height);
        self.to(top.saturating_add(rows), total, height);
    }

    /// Follows the end of the conversation again.
    pub(crate) fn follow(&mut self) {
        self.following = true;
    }
}

/// The rows of a viewport's scrollbar the thumb fills; `None` when everything is on show and
/// there is nothing to scroll.
pub(crate) fn thumb(total: usize, height: usize, top: usize) -> Option<Range<usize>> {
    if total <= height || height == 0 {
        return None;
    }
    let length = (height * height / total).clamp(1, height);
    let room = height - length;
    let start = (top * room + (total - height) / 2) / (total - height);
    Some(start..start + length)
}

/// The row to scroll to for a thumb that is to have its first row at `thumb_row` of the track:
/// what [`thumb`] maps back.
pub(crate) fn top_for(thumb_row: usize, total: usize, height: usize) -> usize {
    let Some(thumb) = thumb(total, height, 0) else {
        return 0;
    };
    let room = height - thumb.len();
    if room == 0 {
        return 0;
    }
    let scrollable = total - height;
    (thumb_row.min(room) * scrollable + room / 2) / room
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn a_viewport_follows_the_end_as_the_conversation_grows() {
        let mut scroll = Scroll::default();

        assert_eq!(scroll.top(50, 10), 40);
        assert_eq!(scroll.top(60, 10), 50);
    }

    #[test]
    fn scrolling_up_leaves_what_is_read_where_it_is_while_more_arrives_below() {
        let mut scroll = Scroll::default();
        scroll.top(50, 10);

        scroll.half_page(Way::Up, 50, 10);
        assert!(!scroll.is_following());
        assert_eq!(scroll.top(50, 10), 35);

        assert_eq!(scroll.top(80, 10), 35);
    }

    #[test]
    fn scrolling_back_to_the_end_follows_again() {
        let mut scroll = Scroll::default();
        scroll.top(50, 10);
        scroll.half_page(Way::Up, 50, 10);

        scroll.half_page(Way::Down, 50, 10);

        assert!(scroll.is_following());
        assert_eq!(scroll.top(70, 10), 60);
    }

    #[test]
    fn the_start_and_the_end_are_where_scrolling_stops() {
        let mut scroll = Scroll::default();
        scroll.top(50, 10);

        scroll.up(1000, 50, 10);
        assert_eq!(scroll.top(50, 10), 0);

        scroll.down(1000, 50, 10);
        assert_eq!(scroll.top(50, 10), 40);
    }

    #[test]
    fn a_conversation_that_fits_has_nothing_to_scroll() {
        let mut scroll = Scroll::default();

        scroll.up(5, 4, 10);

        assert_eq!(scroll.top(4, 10), 0);
        assert!(scroll.is_following());
    }

    #[test]
    fn a_conversation_that_shrinks_under_a_reader_clamps_and_follows() {
        let mut scroll = Scroll::default();
        scroll.top(100, 10);
        scroll.up(30, 100, 10);

        assert_eq!(scroll.top(20, 10), 10);
        assert!(scroll.is_following());
    }

    #[test]
    fn following_can_be_resumed_from_anywhere() {
        let mut scroll = Scroll::default();
        scroll.top(50, 10);
        scroll.up(30, 50, 10);

        scroll.follow();

        assert_eq!(scroll.top(50, 10), 40);
    }

    #[test]
    fn the_thumb_is_as_long_as_the_share_of_the_conversation_on_show() {
        assert_eq!(thumb(20, 10, 0), Some(0..5));
        assert_eq!(thumb(20, 10, 10), Some(5..10));
        assert_eq!(thumb(10, 10, 0), None);
    }

    #[test]
    fn the_thumb_is_never_shorter_than_a_row() {
        assert_eq!(thumb(10_000, 10, 0), Some(0..1));
    }

    proptest! {
        #[test]
        fn the_thumb_stays_inside_the_track(total in 1usize..5000, height in 1usize..60, top in 0usize..5000) {
            let top = top.min(total.saturating_sub(height));

            if let Some(thumb) = thumb(total, height, top) {
                prop_assert!(thumb.start < thumb.end && thumb.end <= height);
            }
        }

        #[test]
        fn dragging_the_thumb_to_where_it_is_scrolls_to_where_it_was(total in 2usize..5000, height in 1usize..60, top in 0usize..5000) {
            prop_assume!(total > height);
            let top = top.min(total - height);
            let thumb = thumb(total, height, top).unwrap();
            prop_assume!(thumb.len() < height);

            let back = top_for(thumb.start, total, height);

            let room = height - thumb.len();
            let slack = (total - height).div_ceil(room);
            prop_assert!(back.abs_diff(top) <= slack, "{back} for {top}");
        }
    }
}
