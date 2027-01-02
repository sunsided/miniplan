//! Grounded task representation.
//!
//! This module defines the core data structures for a grounded planning task:
//! facts, operators, states, and the [`Task`] itself.

use std::fmt;
use std::hash::{Hash, Hasher};

use crate::numeric::{Comparison, NumericEffect};
use fixedbitset::FixedBitSet;
use rustc_hash::FxHashMap;

/// A unique identifier for a fact (predicate instance).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FactId(pub usize);

/// A unique identifier for an operator (grounded action).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct OpId(pub usize);

/// A named object with an associated type.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Object {
    /// The object's name.
    pub name: String,
    /// The object's type name.
    pub type_name: String,
}

/// A hierarchy of types with single inheritance.
///
/// # Examples
///
/// ```
/// use miniplan::task::TypeHierarchy;
///
/// let mut th = TypeHierarchy::new();
/// th.add_type("vehicle".to_string(), None);
/// th.add_type("car".to_string(), Some("vehicle".to_string()));
/// assert!(th.is_subtype_of("car", "vehicle"));
/// assert!(th.is_subtype_of("car", "object"));
/// assert!(!th.is_subtype_of("vehicle", "car"));
/// ```
#[derive(Debug, Clone, Default)]
pub struct TypeHierarchy {
    /// Maps each subtype to its direct supertype.
    pub supertypes: FxHashMap<String, String>,
}

impl TypeHierarchy {
    /// Create an empty type hierarchy.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Check if `child` is a subtype of `parent` (reflexive).
    ///
    /// Walks the supertype chain iteratively with a cycle guard, so a
    /// malformed hierarchy (self-loop or cycle) returns `false` instead of
    /// overflowing the stack.
    #[must_use]
    pub fn is_subtype_of(&self, child: &str, parent: &str) -> bool {
        if parent == "object" {
            return true;
        }
        let mut current = child;
        let mut visited: rustc_hash::FxHashSet<&str> = rustc_hash::FxHashSet::default();
        loop {
            if current == parent {
                return true;
            }
            if !visited.insert(current) {
                // Cycle detected — treat as not a subtype to avoid infinite recursion.
                return false;
            }
            match self.supertypes.get(current) {
                Some(sup) => current = sup.as_str(),
                None => return false,
            }
        }
    }

    /// Add a type with an optional supertype.
    pub fn add_type(&mut self, name: String, supertype: Option<String>) {
        if let Some(sup) = supertype {
            self.supertypes.insert(name, sup);
        }
    }
}

/// A grounded fact (predicate instance with arguments).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Fact {
    /// The predicate name.
    pub predicate: String,
    /// The grounded arguments.
    pub args: Vec<String>,
}

/// A conditional effect: applied only when conditions hold.
#[derive(Debug, Clone)]
pub struct CondEffect {
    /// Facts that must be true for the effect to apply.
    pub cond_pos: State,
    /// Facts that must be false for the effect to apply.
    pub cond_neg: State,
    /// Facts to add when the effect applies.
    pub add: State,
    /// Facts to delete when the effect applies.
    pub del: State,
}

/// A set of facts represented as a bitset, and the values of the numeric fluents.
///
/// Used both for states (which facts are true) and for goal specifications, which have no
/// values.
#[derive(Clone)]
pub struct State(pub FixedBitSet, pub(crate) Vec<f64>);

impl State {
    /// Create a new state with the given number of facts.
    #[must_use]
    pub fn new(size: usize) -> Self {
        State(FixedBitSet::with_capacity(size), Vec::new())
    }

    /// Create an empty state (zero capacity).
    #[must_use]
    pub fn empty() -> Self {
        State(FixedBitSet::new(), Vec::new())
    }

    /// Set or clear a fact in this state.
    ///
    /// # Panics
    ///
    /// Panics if `id` is not below [`State::len`].
    pub fn set(&mut self, id: FactId, value: bool) {
        self.0.set(id.0, value);
    }

    /// Check if a fact is true in this state.
    #[must_use]
    pub fn contains(&self, id: FactId) -> bool {
        self.0.contains(id.0)
    }

    /// The values of the numeric fluents, in the order of [`Task::fluents`]. A fluent without
    /// a value is NaN.
    #[must_use]
    pub fn values(&self) -> &[f64] {
        &self.1
    }

    /// Returns the number of bits in the bitset.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` if the bitset has zero capacity.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Check if an operator's preconditions are satisfied in this state, and its numeric
    /// effects defined.
    ///
    /// # Panics
    ///
    /// May panic if `op` has numeric effects and the state has fewer values than the task has
    /// fluents. States reached from [`Task::init`] have all of them, those from [`State::new`]
    /// none.
    #[must_use]
    pub fn applicable(&self, op: &Operator) -> bool {
        for bit in op.pre_pos.0.ones() {
            if !self.0.contains(bit) {
                return false;
            }
        }
        for bit in op.pre_neg.0.ones() {
            if self.0.contains(bit) {
                return false;
            }
        }

        let mut effects = op.numeric.iter();
        effects.all(|effect| effect.value.evaluate(&self.1).is_finite())
    }

    /// Apply an operator to produce the resulting state.
    ///
    /// As in PDDL, Fast Downward and VAL, all deletes are applied before all adds, so a
    /// fact the operator both adds and deletes ends up true. Conditional effects fire when
    /// their condition holds in `self`, the state before the operator, and take part in the
    /// same two phases.
    ///
    /// # Panics
    ///
    /// Panics if `op` changes a numeric fluent for which the state has no entry, as for
    /// [`State::applicable`], or a fact that is not below [`State::len`].
    #[must_use]
    pub fn apply(&self, op: &Operator) -> Self {
        let fired: Vec<&CondEffect> = op
            .conditional
            .iter()
            .filter(|cond| {
                cond.cond_pos.0.ones().all(|b| self.0.contains(b))
                    && cond.cond_neg.0.ones().all(|b| !self.0.contains(b))
            })
            .collect();

        let mut next = self.clone();
        let deletes = op
            .del
            .0
            .ones()
            .chain(fired.iter().flat_map(|c| c.del.0.ones()));
        for bit in deletes {
            next.0.set(bit, false);
        }

        let adds = op
            .add
            .0
            .ones()
            .chain(fired.iter().flat_map(|c| c.add.0.ones()));
        for bit in adds {
            next.0.set(bit, true);
        }

        for effect in &op.numeric {
            // Adding 0 turns -0 into 0, so that equal states have equal bits.
            next.1[effect.fluent] = effect.value.evaluate(&self.1) + 0.0;
        }

        next
    }

    /// Check if this state satisfies the given goal specification.
    #[must_use]
    pub fn satisfies(&self, goal_pos: &State, goal_neg: &State) -> bool {
        for bit in goal_pos.0.ones() {
            if !self.0.contains(bit) {
                return false;
            }
        }
        for bit in goal_neg.0.ones() {
            if self.0.contains(bit) {
                return false;
            }
        }
        true
    }
}

impl PartialEq for State {
    fn eq(&self, other: &Self) -> bool {
        if self.0.len() != other.0.len() {
            return false;
        }
        self.0.ones().eq(other.0.ones())
            && self.1.len() == other.1.len()
            && self
                .1
                .iter()
                .zip(&other.1)
                .all(|(a, b)| a.to_bits() == b.to_bits())
    }
}

impl Eq for State {}

impl Hash for State {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.as_slice().hash(state);
        for value in &self.1 {
            value.to_bits().hash(state);
        }
    }
}

impl fmt::Debug for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let facts: Vec<usize> = self.0.ones().collect();
        if self.1.is_empty() {
            write!(f, "State({facts:?})")
        } else {
            write!(f, "State({facts:?}, {:?})", self.1)
        }
    }
}

/// A grounded planning operator.
#[derive(Debug, Clone)]
pub struct Operator {
    /// Unique identifier for this operator.
    pub id: OpId,
    /// Human-readable name.
    pub name: String,
    /// Positive preconditions (facts that must be true).
    pub pre_pos: State,
    /// Negative preconditions (facts that must be false).
    pub pre_neg: State,
    /// Add effects (facts to make true).
    pub add: State,
    /// Delete effects (facts to make false).
    pub del: State,
    /// Conditional effects.
    pub conditional: Vec<CondEffect>,
    /// Changes of numeric fluents, at most one per fluent.
    pub numeric: Vec<NumericEffect>,
    /// The cost of executing this operator, in the units of [`Task::metric`].
    pub cost: u32,
}

/// A rule for a derived fact: `head` holds if the facts of `pos` do and those of `neg` do not.
///
/// A derived fact holds only if one of its axioms makes it hold. No operator may add or delete
/// it: [`Task::successor`] overwrites the value, but heuristics would count on the effect.
#[derive(Debug, Clone)]
pub struct Axiom {
    /// The derived fact.
    pub head: FactId,
    /// Facts that must be true, derived ones of this layer or a lower one included.
    pub pos: State,
    /// Facts that must be false. Derived ones are of a lower layer.
    pub neg: State,
    /// The layer of `head`. Layers are evaluated in ascending order, so a fact is settled
    /// before an axiom asks whether it is false.
    pub layer: usize,
}

/// How the whole [`Operator::cost`]s of a plan add up to the value of the problem's `:metric`.
///
/// # Examples
///
/// ```
/// use miniplan::task::Metric;
///
/// // Operators that cost 0.5 and 1.25 have the whole costs 50 and 125.
/// let metric = Metric { initial: 3.0, units: 100 };
/// assert_eq!(metric.plan_cost(50 + 125), 4.75);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metric {
    /// The metric of the empty plan.
    pub initial: f64,
    /// How many units of operator cost make up 1 in the metric. A power of 10, above 1 if an
    /// operator has a fractional cost. Never 0.
    pub units: u32,
}

impl Default for Metric {
    fn default() -> Self {
        Self {
            initial: 0.0,
            units: 1,
        }
    }
}

impl Metric {
    /// The cost of a plan whose operators cost `total` together.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "a plan cost above 2^53 units cannot be shown exactly"
    )]
    pub fn plan_cost(&self, total: u64) -> f64 {
        self.initial + total as f64 / f64::from(self.units)
    }
}

/// Metadata about a planning task.
#[derive(Debug, Clone)]
pub struct TaskMeta {
    /// The domain name.
    pub domain_name: String,
    /// The problem name.
    pub problem_name: String,
    /// PDDL requirements used.
    pub requirements: Vec<String>,
}

/// A fully grounded planning task.
///
/// Contains all facts, operators, the initial state, and the goal specification.
#[derive(Debug, Clone)]
pub struct Task {
    /// Every fact the initial state, the goal or some operator mentions. Any other
    /// fact can never become true, and [`Task::fact_id`] returns `None` for it.
    pub facts: Vec<Fact>,
    /// Maps facts to their IDs.
    pub fact_index: FxHashMap<Fact, FactId>,
    /// All grounded operators.
    pub operators: Vec<Operator>,
    /// The numeric fluents that operators change and conditions depend on.
    pub fluents: Vec<Fact>,
    /// The comparisons that conditions, the goal or axioms need.
    pub comparisons: Vec<Comparison>,
    /// How the costs of the operators add up to the cost of a plan.
    pub metric: Metric,
    /// The rules of the derived facts, sorted by [`Axiom::layer`].
    pub axioms: Vec<Axiom>,
    /// The initial state, derived facts included.
    pub init: State,
    /// Positive goal facts (must be true).
    pub goal_pos: State,
    /// Negative goal facts (must be false).
    pub goal_neg: State,
    /// Objects in the problem.
    pub objects: Vec<Object>,
    /// Type hierarchy.
    pub types: TypeHierarchy,
    /// Task metadata.
    pub metadata: TaskMeta,
}

impl Task {
    /// Look up the ID of a fact.
    #[must_use]
    pub fn fact_id(&self, fact: &Fact) -> Option<FactId> {
        self.fact_index.get(fact).copied()
    }

    /// Returns the total number of facts in this task.
    #[must_use]
    pub fn num_facts(&self) -> usize {
        self.facts.len()
    }

    /// The state after `op` in `state`: [`State::apply`], then [`Task::derive`].
    #[must_use]
    pub fn successor(&self, state: &State, op: &Operator) -> State {
        let mut next = state.apply(op);
        self.derive(&mut next);

        next
    }

    /// Recomputes the facts of comparisons and every derived fact of `state` from its values
    /// and other facts.
    pub fn derive(&self, state: &mut State) {
        for comparison in &self.comparisons {
            let holds = comparison.holds(&state.1);
            state.set(comparison.fact, holds);
        }

        // shortcut: rescans a layer until no axiom fires, index the axioms by their conditions
        // if tasks with many thousands of them matter.
        for axiom in &self.axioms {
            state.set(axiom.head, false);
        }

        for layer in self.axioms.chunk_by(|a, b| a.layer == b.layer) {
            let mut changed = true;
            while changed {
                changed = false;
                for axiom in layer {
                    if !state.contains(axiom.head) && state.satisfies(&axiom.pos, &axiom.neg) {
                        state.set(axiom.head, true);
                        changed = true;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A state over three facts with exactly `bits` set.
    fn state(bits: &[usize]) -> State {
        let mut s = State::new(3);
        for &b in bits {
            s.set(FactId(b), true);
        }

        s
    }

    /// An operator with the given add and delete effects and conditional effects.
    fn op(add: &[usize], del: &[usize], conditional: Vec<CondEffect>) -> Operator {
        Operator {
            id: OpId(0),
            name: "op".into(),
            pre_pos: state(&[]),
            pre_neg: state(&[]),
            add: state(add),
            del: state(del),
            conditional,
            numeric: vec![],
            cost: 1,
        }
    }

    /// Deletes apply before adds, as in PDDL: a fact both added and deleted ends up true.
    #[test]
    fn add_wins_over_delete() {
        let next = state(&[0]).apply(&op(&[0, 1], &[0, 2], vec![]));

        assert_eq!(next, state(&[0, 1]));
    }

    /// Conditional effects join the same two phases and test their condition on the state
    /// before the operator: a fired conditional delete cannot undo a plain add.
    #[test]
    fn conditional_effects_share_the_phases() {
        let fires = CondEffect {
            cond_pos: state(&[0]),
            cond_neg: state(&[]),
            add: state(&[2]),
            del: state(&[1]),
        };
        let blocked = CondEffect {
            cond_pos: state(&[]),
            cond_neg: state(&[0]),
            add: state(&[]),
            del: state(&[2]),
        };

        let next = state(&[0]).apply(&op(&[1], &[0], vec![fires, blocked]));

        assert_eq!(next, state(&[1, 2]));
    }
}
