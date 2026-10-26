//! Fuzzy matching for completion and the pickers: the characters of the query appear in the
//! text in order, and a match that is tight or starts words scores higher.

/// Points for a character that directly follows the previous match.
const CONSECUTIVE: i64 = 12;
/// Points for a character that starts a word: the first, or after a separator.
const WORD_START: i64 = 9;
/// Points for any matching character.
const MATCH: i64 = 1;
/// Points lost for each character skipped before the first match, up to [`MAX_LEAD_PENALTY`].
const LEAD_PENALTY: i64 = 1;
const MAX_LEAD_PENALTY: i64 = 8;

/// How well `query` matches `text`, higher being better, or `None` when some character of
/// `query` has no match left in `text`. Case does not matter. An empty query matches everything
/// equally.
pub(crate) fn score(query: &str, text: &str) -> Option<i64> {
    let mut wanted = query.chars().flat_map(char::to_lowercase).peekable();
    let mut total = 0;
    let mut previous_matched = false;
    let mut at_word_start = true;
    let mut skipped_before_first = 0;
    let mut started = false;
    for c in text.chars().flat_map(char::to_lowercase) {
        if wanted.peek().is_none() {
            break;
        }
        if wanted.peek() == Some(&c) {
            wanted.next();
            total += MATCH;
            if previous_matched {
                total += CONSECUTIVE;
            }
            if at_word_start {
                total += WORD_START;
            }
            previous_matched = true;
            started = true;
        } else {
            previous_matched = false;
            if !started {
                skipped_before_first += 1;
            }
        }
        at_word_start = !c.is_alphanumeric();
    }
    let lead = (skipped_before_first * LEAD_PENALTY).min(MAX_LEAD_PENALTY);
    wanted.peek().is_none().then_some(total - lead)
}

/// The indices of the `items` that match `query`, best first; equal scores keep their order.
pub(crate) fn rank<T>(items: &[T], query: &str, text: impl Fn(&T) -> &str) -> Vec<usize> {
    let mut scored: Vec<(usize, i64)> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| Some((index, score(query, text(item))?)))
        .collect();
    scored.sort_by_key(|&(index, score)| (std::cmp::Reverse(score), index));
    scored.into_iter().map(|(index, _)| index).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_character_must_appear_in_order() {
        assert!(score("mdl", "model").is_some());
        assert!(score("lmd", "model").is_none());
        assert!(score("x", "model").is_none());
    }

    #[test]
    fn case_does_not_matter() {
        assert!(score("MoD", "model").is_some());
        assert!(score("mod", "MODEL").is_some());
    }

    #[test]
    fn an_empty_query_matches_everything_equally() {
        assert_eq!(score("", "anything"), Some(0));
    }

    #[test]
    fn a_tight_match_beats_a_scattered_one() {
        let items = ["rare-event", "resume"];

        assert_eq!(rank(&items, "re", |item| item), [1, 0]);
    }

    #[test]
    fn matches_at_the_start_of_words_beat_matches_in_the_middle() {
        let items = ["transfer", "new-session"];

        assert_eq!(rank(&items, "ns", |item| item), [1, 0]);
    }

    #[test]
    fn equal_scores_keep_their_order() {
        let items = ["aa", "ab", "ac"];

        assert_eq!(rank(&items, "", |item| item), [0, 1, 2]);
    }
}
