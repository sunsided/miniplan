//! Lifted states: the true atoms of every fluent predicate.

use crate::lifted::task::{ObjectId, PredicateId};

/// A state as one sorted, duplicate-free relation per predicate.
///
/// Indexed by [`PredicateId`]. Static predicates keep an empty relation; their atoms live in
/// [`LiftedTask::static_facts`](crate::lifted::LiftedTask::static_facts). Sorting makes equal
/// states compare and hash equal.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LiftedState {
    /// The true tuples of each predicate, sorted ascending.
    relations: Vec<Vec<Box<[ObjectId]>>>,
}

impl LiftedState {
    /// A state with no true atoms over `num_predicates` predicates.
    #[must_use]
    pub fn empty(num_predicates: usize) -> Self {
        Self {
            relations: vec![Vec::new(); num_predicates],
        }
    }

    /// Whether `predicate(args)` is true.
    #[must_use]
    pub fn contains(&self, predicate: PredicateId, args: &[ObjectId]) -> bool {
        self.relations[predicate]
            .binary_search_by(|tuple| tuple.as_ref().cmp(args))
            .is_ok()
    }

    /// The true tuples of `predicate`, sorted ascending.
    #[must_use]
    pub fn relation(&self, predicate: PredicateId) -> &[Box<[ObjectId]>] {
        &self.relations[predicate]
    }

    /// Makes `predicate(args)` true.
    pub fn insert(&mut self, predicate: PredicateId, args: &[ObjectId]) {
        let relation = &mut self.relations[predicate];
        if let Err(at) = relation.binary_search_by(|tuple| tuple.as_ref().cmp(args)) {
            relation.insert(at, args.into());
        }
    }

    /// Makes `predicate(args)` false.
    pub fn remove(&mut self, predicate: PredicateId, args: &[ObjectId]) {
        let relation = &mut self.relations[predicate];
        if let Ok(at) = relation.binary_search_by(|tuple| tuple.as_ref().cmp(args)) {
            relation.remove(at);
        }
    }

    /// Every true atom as `(predicate, args)`, by predicate, then ascending.
    pub fn atoms(&self) -> impl Iterator<Item = (PredicateId, &[ObjectId])> {
        self.relations
            .iter()
            .enumerate()
            .flat_map(|(predicate, tuples)| tuples.iter().map(move |t| (predicate, t.as_ref())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Inserting keeps relations sorted and duplicate-free, so insertion order does not
    /// matter for equality.
    #[test]
    fn insertion_order_does_not_matter() {
        let mut a = LiftedState::empty(1);
        a.insert(0, &[2, 1]);
        a.insert(0, &[1, 2]);
        a.insert(0, &[1, 2]);

        let mut b = LiftedState::empty(1);
        b.insert(0, &[1, 2]);
        b.insert(0, &[2, 1]);

        assert_eq!(a, b);
        assert_eq!(a.relation(0).len(), 2);
        assert!(a.contains(0, &[2, 1]));
    }

    /// Removing a missing atom is a no-op; removing a present one deletes it.
    #[test]
    fn remove_deletes_only_present_atoms() {
        let mut state = LiftedState::empty(1);
        state.insert(0, &[3]);
        state.remove(0, &[4]);
        assert!(state.contains(0, &[3]));

        state.remove(0, &[3]);
        assert!(!state.contains(0, &[3]));
    }
}
