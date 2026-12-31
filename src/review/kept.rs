//! What a project remembers about the reviews that were begun: the comments that wait for the
//! verdict, and the files that were looked at.

use super::model::Side;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Of how many pull requests something is kept. The oldest go first.
const MOST: usize = 50;

/// A line of the diff that a comment belongs to.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Spot {
    pub path: String,
    /// What the file was called before, if that was something else.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub line: u32,
    pub side: Side,
    /// The number in the other version, for a line that did not change.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other: Option<u32>,
}

/// A comment that goes out with the verdict.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Pending {
    pub spot: Spot,
    pub body: String,
}

/// The unfinished review of one pull request.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Kept {
    pub pending: Vec<Pending>,
    /// What each viewed file looked like then: one that changed has to be viewed again.
    pub viewed: BTreeMap<String, String>,
    /// The text that goes with the verdict.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub body: String,
}

impl Kept {
    fn is_empty(&self) -> bool {
        self.pending.is_empty() && self.viewed.is_empty() && self.body.trim().is_empty()
    }
}

/// The unfinished reviews of a project, by the number of the pull request.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Memory(BTreeMap<u64, Kept>);

impl Memory {
    pub fn of(&self, number: u64) -> Kept {
        self.0.get(&number).cloned().unwrap_or_default()
    }

    pub fn keep(&mut self, number: u64, kept: &Kept) {
        if kept.is_empty() {
            self.0.remove(&number);
            return;
        }
        self.0.insert(number, kept.clone());
        while self.0.len() > MOST {
            // One with comments that were not sent is the last to go.
            let oldest = |only_viewed: bool| {
                let mut others = self.0.iter().filter(|(other, _)| **other != number);
                let found = others.find(|(_, kept)| !only_viewed || kept.pending.is_empty());
                found.map(|(other, _)| *other)
            };
            let Some(gone) = oldest(true).or_else(|| oldest(false)) else {
                return;
            };
            self.0.remove(&gone);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_that_wait_outlive_what_was_only_viewed() {
        let mut memory = Memory::default();
        let waits = Kept {
            pending: vec![Pending::default()],
            ..Kept::default()
        };
        memory.keep(1, &waits);
        for number in 2..=60 {
            let viewed = [("a.rs".to_owned(), number.to_string())].into();
            memory.keep(
                number,
                &Kept {
                    viewed,
                    ..Kept::default()
                },
            );
        }
        assert_eq!(memory.of(1), waits);
        assert_eq!(memory.of(2), Kept::default());
        assert_eq!(memory.0.len(), MOST);
        memory.keep(1, &Kept::default());
        assert!(!memory.0.contains_key(&1));
    }
}
