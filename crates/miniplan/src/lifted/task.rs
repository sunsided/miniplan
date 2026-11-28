//! The lifted task: objects, predicates, action schemas, static facts, initial state and
//! goal, without any grounded operators.

use fixedbitset::FixedBitSet;

use crate::lifted::state::LiftedState;
use crate::task::{Object, TaskMeta};

/// Index into [`LiftedTask::objects`].
pub type ObjectId = u32;

/// Index into [`LiftedTask::predicates`].
pub type PredicateId = usize;

/// A predicate of the domain.
#[derive(Debug, Clone)]
pub struct Predicate {
    /// The predicate name as written in the domain.
    pub name: String,
    /// Number of arguments.
    pub arity: usize,
    /// Whether some action effect adds or deletes it. Static predicates keep their initial
    /// extension forever and live in [`LiftedTask::static_facts`], not in the states.
    pub fluent: bool,
}

/// An argument of an [`AtomPattern`]: a schema parameter or a fixed object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Arg {
    /// The schema parameter with this index.
    Param(usize),
    /// A constant.
    Object(ObjectId),
}

/// A predicate applied to schema parameters and constants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtomPattern {
    /// The predicate.
    pub predicate: PredicateId,
    /// One argument per predicate argument.
    pub args: Vec<Arg>,
}

/// A predicate applied to objects.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GroundAtom {
    /// The predicate.
    pub predicate: PredicateId,
    /// One object per predicate argument.
    pub args: Box<[ObjectId]>,
}

/// A typed schema parameter.
#[derive(Debug, Clone)]
pub struct Parameter {
    /// The variable name, with its leading `?`.
    pub name: String,
    /// The objects of the parameter's type or a subtype, ascending.
    pub candidates: Vec<ObjectId>,
    /// [`Parameter::candidates`] as a membership bitset over all objects.
    pub allowed: FixedBitSet,
}

/// One action schema: a conjunctive precondition and plain add and delete effects over its
/// parameters.
///
/// A PDDL action with a disjunctive precondition becomes one schema per disjunct, all with
/// the same name, as the grounder makes one operator per disjunct.
#[derive(Debug, Clone)]
pub struct Schema {
    /// The action name.
    pub name: String,
    /// The parameters in declaration order.
    pub parameters: Vec<Parameter>,
    /// Atoms that must hold, static and fluent.
    pub pre_pos: Vec<AtomPattern>,
    /// Atoms that must not hold, static and fluent.
    pub pre_neg: Vec<AtomPattern>,
    /// Pairs of arguments that must name the same object.
    pub equal: Vec<(Arg, Arg)>,
    /// Pairs of arguments that must name different objects.
    pub distinct: Vec<(Arg, Arg)>,
    /// Atoms the action makes true. Only fluent predicates.
    pub add: Vec<AtomPattern>,
    /// Atoms the action makes false. Only fluent predicates.
    pub del: Vec<AtomPattern>,
    /// The action cost, from `(increase (total-cost) n)`, else 1.
    pub cost: u32,
    /// The order in which [`Schema::pre_pos`] is joined: repeatedly the atom that binds the
    /// fewest new parameters, static atoms first among equals, then declaration order.
    /// Indices into `pre_pos`.
    pub join_order: Vec<usize>,
}

/// A lifted planning task, built by [`lift`](crate::lifted::lift).
///
/// Unlike [`Task`](crate::task::Task) it holds no grounded operators: successors are
/// generated from [`LiftedTask::schemas`] per state.
#[derive(Debug, Clone)]
pub struct LiftedTask {
    /// All objects, the domain's constants first, in the grounder's order.
    pub objects: Vec<Object>,
    /// All predicates of the domain.
    pub predicates: Vec<Predicate>,
    /// All action schemas.
    pub schemas: Vec<Schema>,
    /// The true atoms of every static predicate. Fluent predicates have empty relations
    /// here.
    pub static_facts: LiftedState,
    /// The initial state over the fluent predicates.
    pub init: LiftedState,
    /// Atoms the goal requires to hold.
    pub goal_pos: Vec<GroundAtom>,
    /// Atoms the goal requires not to hold.
    pub goal_neg: Vec<GroundAtom>,
    /// Domain and problem names and requirements.
    pub metadata: TaskMeta,
}

impl LiftedTask {
    /// Whether `atom` holds in `state`, looking up static predicates in
    /// [`LiftedTask::static_facts`].
    #[must_use]
    pub fn holds(&self, state: &LiftedState, predicate: PredicateId, args: &[ObjectId]) -> bool {
        if self.predicates[predicate].fluent {
            state.contains(predicate, args)
        } else {
            self.static_facts.contains(predicate, args)
        }
    }

    /// Whether `state` satisfies the goal.
    #[must_use]
    pub fn is_goal(&self, state: &LiftedState) -> bool {
        self.unsatisfied_goals(state) == 0
    }

    /// The number of goal literals `state` does not satisfy.
    #[must_use]
    pub fn unsatisfied_goals(&self, state: &LiftedState) -> usize {
        let pos = self
            .goal_pos
            .iter()
            .filter(|atom| !self.holds(state, atom.predicate, &atom.args))
            .count();
        let neg = self
            .goal_neg
            .iter()
            .filter(|atom| self.holds(state, atom.predicate, &atom.args))
            .count();

        pos + neg
    }

    /// The name of object `id`.
    #[must_use]
    pub fn object_name(&self, id: ObjectId) -> &str {
        &self.objects[id as usize].name
    }
}
