//! Facts whose truth no action can change.

use rustc_hash::FxHashSet;

use crate::ground::formula::{Atom, LiteralSet};
use crate::ground::numeric::is_comparison;
use crate::task::Fact;

/// The static facts of a task: those of predicates that neither an action nor a rule over
/// changing predicates changes.
pub(super) struct Statics<'a> {
    /// Predicates some action adds or deletes, and those derived from them.
    pub(super) fluent: FxHashSet<String>,
    /// The initial facts, derived facts included.
    pub(super) init: &'a FxHashSet<Fact>,
}

impl Statics<'_> {
    /// Whether the truth of atoms of `predicate` can change. Comparisons of fixed numbers are
    /// decided before, so the remaining ones can.
    fn changes(&self, predicate: &str) -> bool {
        is_comparison(predicate) || self.fluent.contains(predicate)
    }

    /// Whether `literals` can ever hold: no static positive atom is false in the
    /// initial state.
    ///
    /// Negative atoms are not checked, so the relaxed heuristics, which ignore
    /// negative conditions, see the same operators as the lifted planners do.
    pub(super) fn admits(&self, literals: &LiteralSet) -> bool {
        literals.pos.iter().all(|atom| self.can_hold(atom.clone()))
    }

    /// Whether `atom` can ever hold: its predicate is fluent, or it is an initial fact.
    pub(super) fn can_hold(&self, (predicate, args): Atom) -> bool {
        self.changes(&predicate) || self.init.contains(&Fact { predicate, args })
    }

    /// Simplifies a disjunction of conjunctions: true if one of them always holds, otherwise
    /// without those that never hold.
    ///
    /// A `forall` over a disjunction multiplies its alternatives once per object. Deciding
    /// the static ones first keeps `(forall (?x) (imply (static ?x) (fluent ?x)))` small.
    pub(super) fn simplify(&self, mut alternatives: Vec<LiteralSet>) -> Vec<LiteralSet> {
        if alternatives.iter().any(|literals| self.always(literals)) {
            return vec![LiteralSet::default()];
        }

        alternatives.retain(|literals| !self.never(literals));
        alternatives
    }

    /// Whether every literal is static and holds initially.
    fn always(&self, literals: &LiteralSet) -> bool {
        let holds = |atom: &Atom| self.value(atom) == Some(true);
        let fails = |atom: &Atom| self.value(atom) == Some(false);

        literals.pos.iter().all(holds) && literals.neg.iter().all(fails)
    }

    /// Whether some literal is static and does not hold initially.
    fn never(&self, literals: &LiteralSet) -> bool {
        let holds = |atom: &Atom| self.value(atom) == Some(true);
        let fails = |atom: &Atom| self.value(atom) == Some(false);

        literals.pos.iter().any(fails) || literals.neg.iter().any(holds)
    }

    /// The truth value of a static `atom`, or `None` for a fluent one.
    fn value(&self, (predicate, args): &Atom) -> Option<bool> {
        if self.changes(predicate) {
            return None;
        }

        Some(self.init.contains(&Fact {
            predicate: predicate.clone(),
            args: args.clone(),
        }))
    }
}
