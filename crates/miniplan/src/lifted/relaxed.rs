//! Lifted delete-relaxed exploration: h^add, h^max and relaxed plans without grounding.
//!
//! The exploration is the Datalog view of the delete relaxation (Corrêa et al., ICAPS
//! 2021): every schema is a rule whose body is its positive precondition and whose heads
//! are its add effects. Starting from the atoms of a state plus the static facts, rules
//! fire on the atoms reached so far until no atom gets cheaper. Deletes and negative
//! preconditions are ignored, as in the grounded [`HAdd`](crate::heuristic::HAdd).

use rustc_hash::{FxHashMap, FxHashSet};

use crate::lifted::state::LiftedState;
use crate::lifted::successors::{Facts, LiftedAction, for_each_binding, instantiate};
use crate::lifted::task::{LiftedTask, ObjectId, PredicateId};

/// How the exploration combines the costs of a precondition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Aggregate {
    /// Sum of the precondition costs (h^add, h^FF).
    Sum,
    /// Largest precondition cost (h^max).
    Max,
}

/// A fluent atom as `(predicate, args)`.
type AtomKey = (PredicateId, Box<[ObjectId]>);

/// The cost of reaching a fluent atom and the action that reaches it that cheaply.
#[derive(Debug, Clone)]
struct Reached {
    /// Relaxed cost from the start state; 0 for atoms of the start state.
    cost: u64,
    /// The cheapest achiever; `None` for atoms of the start state.
    achiever: Option<LiftedAction>,
}

/// The fixpoint of the relaxed exploration from one state.
pub(crate) struct Exploration<'t> {
    /// The task explored.
    task: &'t LiftedTask,
    /// The fluent atoms reached so far.
    atoms: LiftedState,
    /// Cost and achiever of every reached fluent atom.
    reached: FxHashMap<AtomKey, Reached>,
}

impl Facts for Exploration<'_> {
    fn relation(&self, predicate: PredicateId) -> &[Box<[ObjectId]>] {
        if self.task.predicates[predicate].fluent {
            self.atoms.relation(predicate)
        } else {
            self.task.static_facts.relation(predicate)
        }
    }

    fn contains(&self, predicate: PredicateId, args: &[ObjectId]) -> bool {
        self.task.holds(&self.atoms, predicate, args)
    }
}

impl<'t> Exploration<'t> {
    /// Explores the delete relaxation of `task` from `state` until no atom gets cheaper.
    ///
    /// shortcut: every sweep re-joins all schemas over all reached atoms; upgrade to
    /// semi-naive evaluation (joining only against the atoms new since the last sweep) if
    /// the relaxed heuristics dominate the search time.
    pub(crate) fn run(task: &'t LiftedTask, state: &LiftedState, aggregate: Aggregate) -> Self {
        let mut exploration = Self {
            task,
            atoms: state.clone(),
            reached: state
                .atoms()
                .map(|(p, args)| {
                    let reached = Reached {
                        cost: 0,
                        achiever: None,
                    };
                    ((p, args.into()), reached)
                })
                .collect(),
        };

        while exploration.sweep(aggregate) {}

        exploration
    }

    /// Fires every schema once on the atoms reached so far. Returns whether some atom got
    /// cheaper, including being reached for the first time.
    fn sweep(&mut self, aggregate: Aggregate) -> bool {
        let mut updates = Vec::new();
        for (index, schema) in self.task.schemas.iter().enumerate() {
            for_each_binding(schema, &*self, false, &mut |args| {
                let pre = self.precondition_cost(index, args, aggregate);
                let cost = pre.saturating_add(u64::from(schema.cost));
                for pattern in &schema.add {
                    let mut atom = Vec::new();
                    instantiate(pattern, args, &mut atom);
                    if self
                        .cost(pattern.predicate, &atom)
                        .is_none_or(|old| cost < old)
                    {
                        let action = LiftedAction {
                            schema: index,
                            args: args.into(),
                        };
                        updates.push(((pattern.predicate, atom.into_boxed_slice()), cost, action));
                    }
                }
            });
        }

        let mut lowered = false;
        for (key, cost, action) in updates {
            if self.cost(key.0, &key.1).is_some_and(|old| old <= cost) {
                continue;
            }

            self.atoms.insert(key.0, &key.1);
            self.reached.insert(
                key,
                Reached {
                    cost,
                    achiever: Some(action),
                },
            );
            lowered = true;
        }

        lowered
    }

    /// The combined relaxed cost of schema `index`'s positive precondition under `args`.
    ///
    /// `args` must come from [`for_each_binding`] over this exploration, which only yields
    /// bindings whose positive atoms are all reached, so every atom has a cost.
    ///
    /// # Panics
    ///
    /// Panics if a positive precondition atom is unreached, which that join rules out.
    fn precondition_cost(&self, index: usize, args: &[ObjectId], aggregate: Aggregate) -> u64 {
        let mut atom = Vec::new();
        let costs = self.task.schemas[index].pre_pos.iter().map(|pattern| {
            instantiate(pattern, args, &mut atom);
            self.cost(pattern.predicate, &atom)
                .expect("the join only yields bindings with reached preconditions")
        });

        match aggregate {
            Aggregate::Sum => costs.fold(0, u64::saturating_add),
            Aggregate::Max => costs.max().unwrap_or(0),
        }
    }

    /// The relaxed cost of `predicate(args)`: 0 for static facts, `None` if unreached.
    fn cost(&self, predicate: PredicateId, args: &[ObjectId]) -> Option<u64> {
        if !self.task.predicates[predicate].fluent {
            return self
                .task
                .static_facts
                .contains(predicate, args)
                .then_some(0);
        }

        self.reached.get(&(predicate, args.into())).map(|r| r.cost)
    }

    /// The relaxed costs of the positive goal atoms combined by `aggregate`, or `None` if
    /// one is unreachable even in the relaxation.
    pub(crate) fn goal_cost(&self, aggregate: Aggregate) -> Option<u64> {
        let mut costs = Vec::with_capacity(self.task.goal_pos.len());
        for atom in &self.task.goal_pos {
            costs.push(self.cost(atom.predicate, &atom.args)?);
        }

        Some(match aggregate {
            Aggregate::Sum => costs.into_iter().fold(0, u64::saturating_add),
            Aggregate::Max => costs.into_iter().max().unwrap_or(0),
        })
    }

    /// A relaxed plan for the positive goal, extracted backwards from the cheapest
    /// achievers, each action counted once. `None` if a goal atom is unreachable.
    pub(crate) fn relaxed_plan(&self) -> Option<Vec<LiftedAction>> {
        let mut open: Vec<AtomKey> = Vec::new();
        for atom in &self.task.goal_pos {
            self.cost(atom.predicate, &atom.args)?;
            if self.task.predicates[atom.predicate].fluent {
                open.push((atom.predicate, atom.args.clone()));
            }
        }

        let mut visited = FxHashSet::default();
        let mut plan = Vec::new();
        let mut in_plan = FxHashSet::default();
        while let Some(key) = open.pop() {
            if !visited.insert(key.clone()) {
                continue;
            }

            let Some(action) = self.reached.get(&key).and_then(|r| r.achiever.clone()) else {
                continue;
            };

            if in_plan.insert(action.clone()) {
                self.push_preconditions(&action, &mut open);
                plan.push(action);
            }
        }

        Some(plan)
    }

    /// Pushes the fluent positive precondition atoms of `action` onto `open`.
    fn push_preconditions(&self, action: &LiftedAction, open: &mut Vec<AtomKey>) {
        let mut atom = Vec::new();
        for pattern in &self.task.schemas[action.schema].pre_pos {
            if self.task.predicates[pattern.predicate].fluent {
                instantiate(pattern, &action.args, &mut atom);
                open.push((pattern.predicate, atom.clone().into_boxed_slice()));
            }
        }
    }
}
