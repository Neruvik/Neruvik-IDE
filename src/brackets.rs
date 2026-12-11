//! Finds the bracket that pairs with the one next to the caret.

use std::ops::Range;

const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

/// Brackets farther apart than this many characters are not searched: it bounds the work
/// done on every frame for a file with an unbalanced bracket.
const REACH: usize = 200_000;

/// A bracket and the one it pairs with, as character offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pair {
    /// The bracket next to the caret.
    pub(crate) at: usize,
    pub(crate) mate: usize,
}

/// The pair of the bracket just before `caret`, or else the one just after it.
///
/// `inert` holds the character ranges of strings and comments, in order. A bracket in one
/// only pairs with brackets of the same string or comment, and one in code only with
/// brackets in code, so a `(` in a string does not unbalance the code around it.
pub(crate) fn pair(text: &str, caret: usize, inert: &[Range<usize>]) -> Option<Pair> {
    let from = caret.saturating_sub(1);
    let window: Vec<char> = text.chars().skip(from).take(2).collect();
    let before = (caret > 0).then(|| window.first().copied()).flatten();
    let after = window.get(usize::from(caret > 0)).copied();
    [(before, from), (after, caret)]
        .into_iter()
        .find_map(|(character, at)| {
            let character = character?;
            let mate = find_mate(text, at, character, inert)?;
            Some(Pair { at, mate })
        })
}

/// Which string or comment holds `offset`, by the index of its range; none for code.
fn zone(inert: &[Range<usize>], offset: usize) -> Option<usize> {
    let index = inert.partition_point(|range| range.end <= offset);
    inert
        .get(index)
        .filter(|range| range.start <= offset)
        .map(|_| index)
}

fn find_mate(text: &str, at: usize, character: char, inert: &[Range<usize>]) -> Option<usize> {
    let opening = PAIRS.iter().find(|(open, _)| *open == character);
    let closing = PAIRS.iter().find(|(_, close)| *close == character);
    let start_zone = zone(inert, at);
    let same_zone = |offset: usize| zone(inert, offset) == start_zone;
    if let Some(&(open, close)) = opening {
        let mut depth = 0_usize;
        for (offset, found) in text.chars().enumerate().skip(at).take(REACH) {
            if !same_zone(offset) {
                continue;
            }
            if found == open {
                depth += 1;
            } else if found == close {
                depth -= 1;
                if depth == 0 {
                    return Some(offset);
                }
            }
        }
        return None;
    }
    let &(open, close) = closing?;
    let start = at.saturating_sub(REACH);
    let before: Vec<char> = text.chars().skip(start).take(at + 1 - start).collect();
    let mut depth = 0_usize;
    for (index, found) in before.into_iter().enumerate().rev() {
        let offset = start + index;
        if !same_zone(offset) {
            continue;
        }
        if found == close {
            depth += 1;
        } else if found == open {
            depth -= 1;
            if depth == 0 {
                return Some(offset);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bracket_after_the_caret_pairs_forward() {
        assert_eq!(pair("f(a, (b))", 1, &[]), Some(Pair { at: 1, mate: 8 }));
    }

    #[test]
    fn a_bracket_before_the_caret_pairs_backward() {
        assert_eq!(pair("f(a, (b))", 9, &[]), Some(Pair { at: 8, mate: 1 }));
    }

    #[test]
    fn the_bracket_before_the_caret_wins_between_two() {
        assert_eq!(pair(")(", 1, &[]), None);
        assert_eq!(pair("()", 1, &[]), Some(Pair { at: 0, mate: 1 }));
        assert_eq!(pair("[](", 2, &[]), Some(Pair { at: 1, mate: 0 }));
    }

    #[test]
    fn nesting_is_counted_for_every_kind() {
        assert_eq!(pair("{ [ ( ) ] }", 0, &[]), Some(Pair { at: 0, mate: 10 }));
        assert_eq!(pair("{ [ ( ) ] }", 4, &[]), Some(Pair { at: 4, mate: 6 }));
    }

    #[test]
    fn an_unmatched_bracket_has_no_pair() {
        assert_eq!(pair("(()", 0, &[]), None);
        assert_eq!(pair("(()", 3, &[]), Some(Pair { at: 2, mate: 1 }));
        assert_eq!(pair("())", 3, &[]), None);
        assert_eq!(pair("a)", 2, &[]), None);
    }

    #[test]
    fn no_bracket_next_to_the_caret_gives_nothing() {
        assert_eq!(pair("ab", 1, &[]), None);
        assert_eq!(pair("", 0, &[]), None);
    }

    #[test]
    fn brackets_in_a_string_do_not_unbalance_the_code() {
        // f(")") g
        let text = "f(\")\") g";
        let string = 3..4;
        let inert = std::slice::from_ref(&string);
        assert_eq!(pair(text, 1, inert), Some(Pair { at: 1, mate: 5 }));
        assert_eq!(pair(text, 6, inert), Some(Pair { at: 5, mate: 1 }));
    }

    #[test]
    fn a_bracket_in_a_string_pairs_within_the_string() {
        // "(a)" + (
        let text = "\"(a)\" + (";
        let string = 0..5;
        let inert = std::slice::from_ref(&string);
        assert_eq!(pair(text, 1, inert), Some(Pair { at: 1, mate: 3 }));
        assert_eq!(pair(text, 9, inert), None);
    }

    #[test]
    fn a_bracket_in_a_comment_does_not_pair_with_one_in_another_string() {
        // // (a
        // x = ")"
        let text = "// (a\nx = \")\"";
        let (comment, string) = (0..6, 11..12);
        let inert = [comment, string];
        assert_eq!(pair(text, 3, &inert), None);
        assert_eq!(pair(text, 12, &inert), None);
    }

    #[test]
    fn offsets_count_characters_not_bytes() {
        assert_eq!(pair("żółw(ą)", 4, &[]), Some(Pair { at: 4, mate: 6 }));
    }
}
