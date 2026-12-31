//! Likes of the signed-in profile. No threads or network here: the caller sends what is returned.

use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct Likes {
    /// As shown to the user, which may be ahead of YouTube.
    shown: HashMap<String, bool>,
    /// As YouTube last reported or accepted it.
    confirmed: HashMap<String, bool>,
    /// Songs with a request under way.
    busy: HashSet<String>,
    /// Changes with the profile, so late answers for another one are ignored.
    profile: u64,
}

/// A like or unlike to send.
#[derive(Debug, PartialEq, Eq)]
pub struct Change {
    pub profile: u64,
    pub id: String,
    pub liked: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Sent {
    /// For another profile.
    Ignored,
    Refused,
    /// With the next change, if the user pressed again in the meantime.
    Accepted(Option<Change>),
}

impl Likes {
    pub fn get(&self, id: &str) -> Option<bool> {
        self.shown.get(id).copied()
    }

    /// Another profile is in use, or none.
    pub fn forget(&mut self) {
        *self = Likes { profile: self.profile + 1, ..Likes::default() };
    }

    /// The profile to ask for, if the state of this song has to be fetched.
    pub fn ask(&mut self, id: &str) -> Option<u64> {
        (!self.shown.contains_key(id) && self.busy.insert(id.to_owned())).then_some(self.profile)
    }

    pub fn fetched(&mut self, profile: u64, id: String, liked: Option<bool>) -> Option<Change> {
        if profile != self.profile {
            return None;
        }
        if let Some(liked) = liked {
            self.confirmed.insert(id.clone(), liked);
        }
        // Changed by the user in the meantime: send that now.
        if let Some(&want) = self.shown.get(&id) {
            return Some(Change { profile, id, liked: want });
        }
        self.busy.remove(&id);
        if let Some(liked) = liked {
            self.shown.insert(id, liked);
        }
        None
    }

    /// Shown at once; returns what to send unless a request for the song is under way.
    pub fn toggle(&mut self, id: &str) -> Option<Change> {
        let liked = !self.get(id).unwrap_or(false);
        self.shown.insert(id.to_owned(), liked);
        self.busy
            .insert(id.to_owned())
            .then(|| Change { profile: self.profile, id: id.to_owned(), liked })
    }

    pub fn sent(&mut self, change: Change, ok: bool) -> Sent {
        let Change { profile, id, liked } = change;
        if profile != self.profile {
            return Sent::Ignored;
        }
        if !ok {
            self.busy.remove(&id);
            match self.confirmed.get(&id) {
                Some(&was) => self.shown.insert(id, was),
                None => self.shown.remove(&id),
            };
            return Sent::Refused;
        }
        self.confirmed.insert(id.clone(), liked);
        match self.get(&id) {
            Some(want) if want != liked => Sent::Accepted(Some(Change { profile, id, liked: want })),
            _ => {
                self.busy.remove(&id);
                Sent::Accepted(None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(liked: bool) -> Likes {
        let mut likes = Likes::default();
        let profile = likes.ask("a").unwrap();
        assert_eq!(likes.fetched(profile, "a".into(), Some(liked)), None);
        likes
    }

    #[test]
    fn a_second_press_is_sent_after_the_first() {
        let mut likes = known(false);
        assert_eq!(likes.ask("a"), None);
        let first = likes.toggle("a").unwrap();
        assert!(first.liked);
        assert_eq!(likes.toggle("a"), None);
        assert_eq!(likes.get("a"), Some(false));
        let Sent::Accepted(Some(second)) = likes.sent(first, true) else {
            panic!("the second press was lost");
        };
        assert!(!second.liked);
        assert_eq!(likes.sent(second, true), Sent::Accepted(None));
        assert_eq!(likes.get("a"), Some(false));
        assert!(likes.toggle("a").is_some());
    }

    #[test]
    fn a_refused_change_is_taken_back() {
        let mut likes = known(true);
        let change = likes.toggle("a").unwrap();
        assert_eq!(likes.get("a"), Some(false));
        assert_eq!(likes.sent(change, false), Sent::Refused);
        assert_eq!(likes.get("a"), Some(true));

        // Never learned: unknown again, not "not liked".
        let change = likes.toggle("b").unwrap();
        assert_eq!(likes.sent(change, false), Sent::Refused);
        assert_eq!(likes.get("b"), None);
    }

    #[test]
    fn a_press_before_the_state_arrives_wins() {
        let mut likes = Likes::default();
        let profile = likes.ask("a").unwrap();
        assert_eq!(likes.toggle("a"), None);
        let change = likes.fetched(profile, "a".into(), Some(false)).unwrap();
        assert!(change.liked);
        assert_eq!(likes.get("a"), Some(true));
    }

    #[test]
    fn late_answers_for_another_profile_are_ignored() {
        let mut likes = Likes::default();
        let old = likes.ask("a").unwrap();
        let change = likes.toggle("b").unwrap();
        likes.forget();
        assert_eq!(likes.fetched(old, "a".into(), Some(true)), None);
        assert_eq!(likes.sent(change, true), Sent::Ignored);
        assert_eq!(likes.get("a"), None);
        assert_eq!(likes.get("b"), None);
        assert!(likes.ask("a").is_some());
    }
}
