//! Greedy word edits for an original string and a proposed replacement.
//! This is presentation data, not permission to modify a saved resource.
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Unchanged,
    Added,
    Removed,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub kind: Kind,
    pub text: String,
}

/// ECMAScript regular-expression whitespace. In particular U+FEFF separates
/// words, while U+0085 and U+200B are ordinary text.
fn whitespace(c: char) -> bool {
    matches!(c,'\u{0009}'..='\u{000d}'|'\u{0020}'|'\u{00a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}')
}
/// Preserve the original greedy add/remove ordering, including duplicates.
/// Remaining-word counts avoid repeatedly allocating and scanning the suffix.
/// The trusted caller owns input/output budgets and application policy.
pub fn word_diff(original: &str, suggested: &str) -> Vec<Span> {
    let original = original
        .split(whitespace)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    let suggested = suggested
        .split(whitespace)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    let mut remaining = HashMap::<&str, usize>::new();
    for word in &original {
        *remaining.entry(word).or_default() += 1;
    }
    let (mut i, mut j) = (0, 0);
    let mut result = Vec::new();
    while i < original.len() || j < suggested.len() {
        let (kind, text) =
            if i < original.len() && j < suggested.len() && original[i] == suggested[j] {
                let word = original[i];
                i += 1;
                j += 1;
                (Kind::Unchanged, word)
            } else if j < suggested.len()
                && (i >= original.len() || !remaining.contains_key(suggested[j]))
            {
                let word = suggested[j];
                j += 1;
                (Kind::Added, word)
            } else {
                let word = original[i];
                i += 1;
                (Kind::Removed, word)
            };
        if kind != Kind::Added {
            let count = remaining
                .get_mut(text)
                .expect("Each consumed original word remains inventoried");
            *count -= 1;
            if *count == 0 {
                remaining.remove(text);
            }
        }
        result.push(Span {
            kind,
            text: text.into(),
        });
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn duplicates_keep_greedy_order_rather_than_a_different_minimal_edit() {
        assert_eq!(
            serde_json::to_value(word_diff("a b a", "b a b")).unwrap(),
            json!([
                {"kind":"removed","text":"a"},{"kind":"unchanged","text":"b"},
                {"kind":"unchanged","text":"a"},{"kind":"added","text":"b"}
            ])
        );
    }
    #[test]
    fn whitespace_and_unicode_keep_the_original_word_boundaries() {
        assert_eq!(
            serde_json::to_value(word_diff(
                "a\u{feff}b\u{85}c\u{200b}d 😀",
                "a b\u{85}c\u{200b}d 😀"
            ))
            .unwrap(),
            json!([
                {"kind":"unchanged","text":"a"},{"kind":"unchanged","text":"b\u{85}c\u{200b}d"},{"kind":"unchanged","text":"😀"}
            ])
        );
    }
    #[test]
    fn empty_original_or_proposal_preserves_every_word() {
        assert_eq!(word_diff(" \t\n", "").len(), 0);
        assert_eq!(
            word_diff("", "a b")
                .iter()
                .map(|s| s.kind)
                .collect::<Vec<_>>(),
            vec![Kind::Added, Kind::Added]
        );
        assert_eq!(
            word_diff("a b", "")
                .iter()
                .map(|s| s.kind)
                .collect::<Vec<_>>(),
            vec![Kind::Removed, Kind::Removed]
        );
    }
}
