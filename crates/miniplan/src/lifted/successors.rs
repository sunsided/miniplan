//! Lifted successor generation: the applicable actions of a state, found by joining each
//! schema's precondition atoms against the true atoms, without grounding.

use crate::ground::operator_name;
use crate::lifted::state::LiftedState;
use crate::lifted::task::{Arg, AtomPattern, LiftedTask, ObjectId, PredicateId, Schema};

/// An instantiated schema: one applicable action.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LiftedAction {
    /// Index into [`LiftedTask::schemas`].
    pub schema: usize,
    /// One object per schema parameter.
    pub args: Box<[ObjectId]>,
}

/// The true atoms a join reads.
pub(crate) trait Facts {
    /// The true tuples of `predicate`.
    fn relation(&self, predicate: PredicateId) -> &[Box<[ObjectId]>];

    /// Whether `predicate(args)` is true.
    fn contains(&self, predicate: PredicateId, args: &[ObjectId]) -> bool;
}

/// A state together with the task's static facts.
struct StateFacts<'a> {
    /// The task, for its static facts and predicate kinds.
    task: &'a LiftedTask,
    /// The state, for the fluent atoms.
    state: &'a LiftedState,
}

impl Facts for StateFacts<'_> {
    fn relation(&self, predicate: PredicateId) -> &[Box<[ObjectId]>] {
        if self.task.predicates[predicate].fluent {
            self.state.relation(predicate)
        } else {
            self.task.static_facts.relation(predicate)
        }
    }

    fn contains(&self, predicate: PredicateId, args: &[ObjectId]) -> bool {
        self.task.holds(self.state, predicate, args)
    }
}

impl LiftedTask {
    /// Calls `emit` with every action applicable in `state` and its cost.
    ///
    /// Actions come schema by schema. A binding satisfying several disjuncts of one PDDL
    /// action is reported once per disjunct, as the grounder makes one operator per
    /// disjunct.
    pub fn for_each_applicable(
        &self,
        state: &LiftedState,
        mut emit: impl FnMut(LiftedAction, u32),
    ) {
        let facts = StateFacts { task: self, state };
        for (index, schema) in self.schemas.iter().enumerate() {
            for_each_binding(schema, &facts, true, &mut |args| {
                emit(
                    LiftedAction {
                        schema: index,
                        args: args.into(),
                    },
                    schema.cost,
                );
            });
        }
    }

    /// The state after applying `action` in `state`.
    ///
    /// Deletes are applied before adds, so an atom both added and deleted ends up true, as
    /// in [`State::apply`](crate::task::State::apply) and PDDL.
    #[must_use]
    pub fn apply(&self, state: &LiftedState, action: &LiftedAction) -> LiftedState {
        let schema = &self.schemas[action.schema];
        let mut next = state.clone();
        let mut args = Vec::new();

        for pattern in &schema.del {
            instantiate(pattern, &action.args, &mut args);
            next.remove(pattern.predicate, &args);
        }

        for pattern in &schema.add {
            instantiate(pattern, &action.args, &mut args);
            next.insert(pattern.predicate, &args);
        }

        next
    }

    /// The action's name in the grounder's format, such as `move(rooma,roomb)`.
    #[must_use]
    pub fn action_name(&self, action: &LiftedAction) -> String {
        let schema = &self.schemas[action.schema];
        let bindings: Vec<(String, String)> = schema
            .parameters
            .iter()
            .zip(action.args.iter())
            .map(|(param, &obj)| (param.name.clone(), self.object_name(obj).to_owned()))
            .collect();

        operator_name(&schema.name, &bindings)
    }
}

/// Writes the objects of `pattern` under the parameter binding `args` into `out`.
pub(crate) fn instantiate(pattern: &AtomPattern, args: &[ObjectId], out: &mut Vec<ObjectId>) {
    out.clear();
    out.extend(pattern.args.iter().map(|arg| match *arg {
        Arg::Param(p) => args[p],
        Arg::Object(o) => o,
    }));
}

/// Calls `emit` with every parameter binding of `schema` whose precondition holds in
/// `facts`.
///
/// With `check_negative` false the negative precondition is ignored, as in the delete
/// relaxation. Types, equalities and inequalities are always checked.
pub(crate) fn for_each_binding(
    schema: &Schema,
    facts: &impl Facts,
    check_negative: bool,
    emit: &mut dyn FnMut(&[ObjectId]),
) {
    let mut join = Join {
        schema,
        facts,
        check_negative,
        binding: vec![None; schema.parameters.len()],
        scratch: Vec::new(),
    };
    join.atoms(0, emit);
}

/// The state of one backtracking join over a schema's positive precondition.
struct Join<'a, F> {
    /// The schema being instantiated.
    schema: &'a Schema,
    /// The true atoms.
    facts: &'a F,
    /// Whether the negative precondition is checked.
    check_negative: bool,
    /// The object bound to each parameter so far.
    binding: Vec<Option<ObjectId>>,
    /// Reused buffer for instantiated atoms.
    scratch: Vec<ObjectId>,
}

impl<F: Facts> Join<'_, F> {
    /// Joins the positive atoms from position `depth` of the join order on.
    fn atoms(&mut self, depth: usize, emit: &mut dyn FnMut(&[ObjectId])) {
        let Some(&index) = self.schema.join_order.get(depth) else {
            self.free_parameters(0, emit);
            return;
        };

        let atom = &self.schema.pre_pos[index];
        if self.fully_bound(atom) {
            if self.bound_atom_holds(atom) {
                self.atoms(depth + 1, emit);
            }

            return;
        }

        for tuple in self.facts.relation(atom.predicate) {
            let mut newly = Vec::new();
            if self.unify(atom, tuple, &mut newly) {
                self.atoms(depth + 1, emit);
            }

            for p in newly {
                self.binding[p] = None;
            }
        }
    }

    /// Whether every parameter of `atom` is bound.
    fn fully_bound(&self, atom: &AtomPattern) -> bool {
        atom.args
            .iter()
            .all(|arg| matches!(arg, Arg::Object(_)) || self.value(*arg).is_some())
    }

    /// Whether the fully bound `atom` is true.
    fn bound_atom_holds(&mut self, atom: &AtomPattern) -> bool {
        self.scratch.clear();
        for &arg in &atom.args {
            let value = self.value(arg).expect("atom is fully bound");
            self.scratch.push(value);
        }

        self.facts.contains(atom.predicate, &self.scratch)
    }

    /// The object `arg` stands for under the current binding.
    fn value(&self, arg: Arg) -> Option<ObjectId> {
        match arg {
            Arg::Param(p) => self.binding[p],
            Arg::Object(o) => Some(o),
        }
    }

    /// Extends the binding so that `atom` matches `tuple`, recording newly bound
    /// parameters in `newly`. Returns `false` on a mismatch; the caller then unbinds
    /// `newly`.
    fn unify(&mut self, atom: &AtomPattern, tuple: &[ObjectId], newly: &mut Vec<usize>) -> bool {
        for (&arg, &obj) in atom.args.iter().zip(tuple) {
            match arg {
                Arg::Object(o) if o != obj => return false,
                Arg::Object(_) => {}
                Arg::Param(p) => match self.binding[p] {
                    Some(bound) if bound != obj => return false,
                    Some(_) => {}
                    None => {
                        if !self.schema.parameters[p].allowed.contains(obj as usize) {
                            return false;
                        }

                        self.binding[p] = Some(obj);
                        newly.push(p);
                    }
                },
            }
        }

        true
    }

    /// Binds the parameters no positive atom bound, from parameter `from` on, to every
    /// object of their type, then checks the remaining constraints.
    fn free_parameters(&mut self, from: usize, emit: &mut dyn FnMut(&[ObjectId])) {
        let Some(p) = (from..self.binding.len()).find(|&p| self.binding[p].is_none()) else {
            self.finish(emit);
            return;
        };

        for i in 0..self.schema.parameters[p].candidates.len() {
            self.binding[p] = Some(self.schema.parameters[p].candidates[i]);
            self.free_parameters(p + 1, emit);
        }

        self.binding[p] = None;
    }

    /// Emits the complete binding if its equalities, inequalities and negative atoms hold.
    fn finish(&mut self, emit: &mut dyn FnMut(&[ObjectId])) {
        let same = |join: &Self, (a, b): (Arg, Arg)| join.value(a) == join.value(b);
        if !self.schema.equal.iter().all(|&pair| same(self, pair))
            || self.schema.distinct.iter().any(|&pair| same(self, pair))
        {
            return;
        }

        let args: Vec<ObjectId> = self
            .binding
            .iter()
            .map(|b| b.expect("every parameter is bound"))
            .collect();

        if self.check_negative && self.some_negative_holds(&args) {
            return;
        }

        emit(&args);
    }

    /// Whether some atom of the negative precondition is true under `args`.
    fn some_negative_holds(&mut self, args: &[ObjectId]) -> bool {
        self.schema.pre_neg.iter().any(|pattern| {
            instantiate(pattern, args, &mut self.scratch);
            self.facts.contains(pattern.predicate, &self.scratch)
        })
    }
}
