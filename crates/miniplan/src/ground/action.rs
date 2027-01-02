//! The grounding entry point: fact universe, initial state, goal and operators.

use pddl::{
    ActionDefinition, Domain, GoalDescription, PredicateAtomicFormula, Problem, StructureDef,
};
use pddl::{AtomicFormula, InitElement, Literal, PreconditionGoalDescription, Term};
use rustc_hash::FxHashSet;

use crate::error::MiniplanError;
use crate::ground::axiom::ground_axioms;
use crate::ground::cost::{numeric_values, reject_changing_costs};
use crate::ground::derived;
use crate::ground::derived::collect as collect_derived;
use crate::ground::effect::extract_effects;
use crate::ground::formula::{
    Atom, FactTable, LiteralSet, Vocabulary, ground_atom, walk_goal_description,
};
use crate::ground::metric::PlanMetric;
use crate::ground::numeric::Numerics;
use crate::ground::statics::Statics;
use crate::ground::types::{
    Binding, extract_objects, extract_types, objects_of_type, typed_params, visit_bindings,
};
use crate::limits::SetupLimits;
use crate::task::{Fact, OpId, Operator, State, Task, TaskMeta};

/// Ground a PDDL domain and problem into a [`Task`].
///
/// This is the main entry point for grounding. It extracts types and objects,
/// grounds all operators, and constructs the initial state and goal
/// specification. The fact universe holds exactly the facts that the initial
/// state, the goal, some operator or some axiom mentions.
///
/// # Errors
///
/// Returns [`MiniplanError::Ground`] when
///
/// - a derived predicate appears in an action effect or depends on its own
///   negation;
/// - `:init` sets a derived predicate that depends on what actions change;
/// - the goal is unsatisfiable (its disjunctive normal form is empty);
/// - an atom or numeric expression uses an undeclared predicate or function, a wrong arity, an unbound variable
///   or an unknown object;
/// - an action cost has more than 6 decimal places or is too large, or a function of the
///   `:metric` or of a cost has no value at all.
///
/// Returns [`MiniplanError::Unsupported`] when the domain has a
/// `:durative-action` or a PDDL+ `:process` or `:event`, there are
/// `:constraints` or timed initial literals, a type is an `either` of several
/// types, the goal is disjunctive, a formula has too many alternatives, an
/// action lowers the `:metric` or changes it by an amount that depends on the
/// state, a numeric fluent that a condition or the `:metric` reads changes inside
/// a `when`, a comparison in the condition of a `when` can be undefined, or the
/// `:metric` is a `maximize` or uses `is-violated`.
pub fn ground(domain: &Domain, problem: &Problem) -> Result<Task, MiniplanError> {
    ground_until(domain, problem, &SetupLimits::default())
}

/// Grounds like [`ground`], but gives up at `limits`.
///
/// # Errors
///
/// Returns the errors of [`ground`], and [`MiniplanError::SearchLimit`] once one of
/// `limits` is used up.
pub(crate) fn ground_until(
    domain: &Domain,
    problem: &Problem,
    limits: &SetupLimits,
) -> Result<Task, MiniplanError> {
    reject_unsupported(domain, problem)?;

    let types = extract_types(domain)?;
    let objects = extract_objects(domain, problem)?;
    let derived_rules = collect_derived(domain)?;
    let vocab = Vocabulary::new(
        declared_predicates(domain).chain(derived_rules.heads()),
        &objects,
        &types,
        limits,
    );

    let values = numeric_values(problem);
    let numerics = Numerics::new(domain, values.clone(), &goal_formula(problem));
    let metric = PlanMetric::new(domain, problem, values, &vocab)?;
    let vocab = vocab.with_numerics(&numerics);

    let mut table = FactTable::default();
    let (init_atoms, init_facts) = initial_facts(problem, &vocab, &derived_rules)?;
    let init = table.state(&init_atoms);
    let statics = Statics {
        fluent: derived_rules.changing.clone(),
        init: &init_facts,
    };
    let vocab = vocab.with_statics(&statics);

    let (goal_pos, goal_neg) = table.literal_states(&goal_literals(problem, &vocab)?);
    let mut operators = Vec::new();
    let mut costs = Vec::new();
    for def in domain.structure().iter() {
        if let StructureDef::Action(action) = def {
            let context = ActionContext {
                vocab: &vocab,
                statics: &statics,
                numerics: &numerics,
                metric: &metric,
            };
            costs.extend(ground_action(action, &context, &mut table, &mut operators)?);
        }
    }

    let axioms = ground_axioms(&derived_rules, &vocab, &statics, &mut table)?;

    let metric = metric.set_costs(&mut operators, &costs)?;
    let (fluents, initial_values, comparisons) = numerics.into_parts(&table);

    let mut task = Task {
        facts: table.facts,
        fact_index: table.index,
        operators,
        axioms,
        fluents,
        comparisons,
        metric,
        init,
        goal_pos,
        goal_neg,
        objects,
        types,
        metadata: metadata(domain, problem),
    };
    resize_states(&mut task, limits)?;
    complete_init(&mut task, initial_values);

    Ok(task)
}

/// Sets the numeric `values` of the initial state of `task`, and the facts that depend on
/// them or are derived.
fn complete_init(task: &mut Task, values: Vec<f64>) {
    let mut init = task.init.clone();
    init.1 = values;
    task.derive(&mut init);
    task.init = init;
}

/// The names and requirements of `domain` and `problem`.
fn metadata(domain: &Domain, problem: &Problem) -> TaskMeta {
    let requirements = domain.requirements();

    TaskMeta {
        domain_name: domain.name().to_string(),
        problem_name: problem.name().to_string(),
        requirements: requirements.iter().map(ToString::to_string).collect(),
    }
}

/// Grows every bitset of `task` to the final number of facts, so states
/// compare and hash alike however early they were built.
///
/// This can take most of the memory of a task with many operators and facts.
///
/// # Errors
///
/// Returns the error of [`SetupLimits::check`].
fn resize_states(task: &mut Task, limits: &SetupLimits) -> Result<(), MiniplanError> {
    let num_facts = task.num_facts();
    let grow = |state: &mut State| state.0.grow(num_facts);
    grow(&mut task.init);
    grow(&mut task.goal_pos);
    grow(&mut task.goal_neg);
    for axiom in &mut task.axioms {
        limits.check()?;
        grow(&mut axiom.pos);
        grow(&mut axiom.neg);
    }
    for op in &mut task.operators {
        limits.check()?;
        for state in [&mut op.pre_pos, &mut op.pre_neg, &mut op.add, &mut op.del] {
            grow(state);
        }
        for cond in &mut op.conditional {
            for state in [
                &mut cond.cond_pos,
                &mut cond.cond_neg,
                &mut cond.add,
                &mut cond.del,
            ] {
                grow(state);
            }
        }
    }

    Ok(())
}

/// The domain's declared predicates with their arities.
pub(crate) fn declared_predicates(domain: &Domain) -> impl Iterator<Item = (String, usize)> + '_ {
    domain
        .predicates()
        .iter()
        .map(|pred| (pred.predicate().to_string(), pred.variables().len()))
}

/// Fails on the first construct that a classical task cannot express: a
/// durative action, a PDDL+ process or event, `:constraints`, a timed
/// initial literal or an action cost that changes along the plan.
///
/// Skipping one would report a solvable problem as unsolvable, or return a plan
/// that breaks the problem's own rules.
///
/// The other unsupported constructs, such as object fluents, are rejected where the grounder or the lifter reads them.
///
/// # Errors
///
/// Returns [`MiniplanError::Unsupported`] naming the construct.
pub(crate) fn reject_unsupported(domain: &Domain, problem: &Problem) -> Result<(), MiniplanError> {
    for def in domain.structure().iter() {
        let unsupported = match def {
            StructureDef::DurativeAction(action) => {
                format!("durative action `{}`", **action.symbol())
            }
            StructureDef::Process(process) => format!("PDDL+ process `{}`", **process.symbol()),
            StructureDef::Event(event) => format!("PDDL+ event `{}`", **event.symbol()),
            _ => continue,
        };

        return Err(MiniplanError::Unsupported(unsupported));
    }

    if !domain.constraints().is_empty() || !problem.constraints().is_empty() {
        return Err(MiniplanError::Unsupported("`:constraints`".into()));
    }

    let mut init = problem.init().iter();
    if init.any(|elem| matches!(elem, InitElement::At(..))) {
        return Err(MiniplanError::Unsupported("timed initial literal".into()));
    }

    reject_changing_costs(domain)
}

/// The initial facts: the problem's `:init` atoms followed by the facts the
/// static derived predicates derive from them, as a list in that order and as a set.
///
/// # Errors
///
/// Returns the errors of [`init_atoms`] and [`derived::derive`], and
/// [`MiniplanError::Ground`] if `:init` sets a derived predicate that is not static.
fn initial_facts(
    problem: &Problem,
    vocab: &Vocabulary<'_>,
    derived_rules: &derived::DerivedRuleSet,
) -> Result<(Vec<Atom>, FxHashSet<Fact>), MiniplanError> {
    let mut atoms = init_atoms(problem, vocab)?;
    let is_derived = |name: &String| {
        let mut changing = derived_rules.rules.iter().filter(|rule| !rule.is_static);
        changing.any(|rule| rule.head_name == *name)
    };
    if let Some((name, _)) = atoms.iter().find(|(name, _)| is_derived(name)) {
        return Err(MiniplanError::Ground(format!(
            "`:init` sets the derived predicate `{name}`"
        )));
    }

    let mut facts: FxHashSet<Fact> = atoms
        .iter()
        .map(|(predicate, args)| Fact {
            predicate: predicate.clone(),
            args: args.clone(),
        })
        .collect();
    for fact in derived::derive(derived_rules, &facts, vocab)? {
        atoms.push((fact.predicate.clone(), fact.args.clone()));
        facts.insert(fact);
    }

    Ok((atoms, facts))
}

/// The problem's positive `:init` atoms, checked against `vocab`.
///
/// Numeric and object fluent initialisations are skipped here; [`numeric_values`]
/// reads the numeric ones.
///
/// # Errors
///
/// Returns the error of [`Vocabulary::check`] for an atom outside `vocab`.
fn init_atoms(problem: &Problem, vocab: &Vocabulary<'_>) -> Result<Vec<Atom>, MiniplanError> {
    let mut atoms = Vec::new();
    for elem in problem.init().iter() {
        if let InitElement::Literal(pddl::Literal::AtomicFormula(pddl::AtomicFormula::Predicate(
            pred,
        ))) = elem
        {
            let atom: Atom = (
                pred.predicate().to_string(),
                pred.values().iter().map(ToString::to_string).collect(),
            );
            vocab.check(&atom)?;
            atoms.push(atom);
        }
    }

    Ok(atoms)
}

/// The goal as one formula. Preferences are ignored.
fn goal_formula(problem: &Problem) -> GoalDescription {
    let goals = problem.goals().iter();

    GoalDescription::And(goals.filter_map(precondition_to_goal).collect())
}

/// The goal as one conjunction of literals. Preferences are ignored.
///
/// # Errors
///
/// Returns [`MiniplanError::Ground`] when the goal is unsatisfiable or
/// [`walk_goal_description`] rejects it, and [`MiniplanError::Unsupported`]
/// when its disjunctive normal form has more than one disjunct.
pub(crate) fn goal_literals(
    problem: &Problem,
    vocab: &Vocabulary<'_>,
) -> Result<LiteralSet, MiniplanError> {
    let mut dnf = walk_goal_description(&goal_formula(problem), &[], vocab)?;
    match dnf.len() {
        0 => Err(MiniplanError::Ground(
            "goal is unsatisfiable (False)".into(),
        )),
        1 => Ok(dnf.remove(0)),
        n => Err(MiniplanError::Unsupported(format!(
            "disjunctive goal ({n} alternatives)"
        ))),
    }
}

/// Unwraps a plain goal definition from a precondition or goal entry.
///
/// A `forall` precondition becomes a quantified conjunction. Returns `None`
/// for named preferences, which are soft constraints the grounder drops.
pub(crate) fn precondition_to_goal(pgd: &PreconditionGoalDescription) -> Option<GoalDescription> {
    match pgd {
        PreconditionGoalDescription::Preference(pddl::PreferenceGoalDescription::Goal(gd)) => {
            Some(gd.clone())
        }
        PreconditionGoalDescription::Preference(pddl::PreferenceGoalDescription::Preference(_)) => {
            None
        }
        PreconditionGoalDescription::Forall(vars, body) => Some(GoalDescription::ForAll(
            vars.clone(),
            Box::new(GoalDescription::And(
                body.iter().filter_map(precondition_to_goal).collect(),
            )),
        )),
    }
}

/// The static atoms an action requires, by the parameter that completes them.
///
/// They reject a partial parameter binding as soon as it breaks one of them, so the
/// grounder does not visit the bindings that start with it. Only atoms of the top-level
/// conjunction count. [`Statics::admits`] checks the rest on complete bindings.
pub(super) struct StaticGuards<'a> {
    /// Entry `i` holds the atoms whose last parameter to be bound is parameter `i`.
    by_parameter: Vec<Vec<&'a PredicateAtomicFormula<Term>>>,
    /// The static facts.
    statics: &'a Statics<'a>,
}

impl<'a> StaticGuards<'a> {
    /// Collects the guards that `precondition` puts on `params`, given as `(variable, type
    /// name)` pairs.
    pub(super) fn new(
        precondition: &'a GoalDescription,
        params: &[(String, String)],
        statics: &'a Statics<'a>,
    ) -> Self {
        let mut atoms = Vec::new();
        collect_conjuncts(precondition, &mut atoms);

        let mut by_parameter = vec![Vec::new(); params.len()];
        for atom in atoms {
            if !statics.fluent.contains(&atom.predicate().to_string())
                && let Some(last) = last_parameter(atom, params)
            {
                by_parameter[last].push(atom);
            }
        }

        Self {
            by_parameter,
            statics,
        }
    }

    /// Whether the atoms that the last parameter of `partial` completes all hold.
    ///
    /// This does not check the atoms that earlier parameters complete. The caller must
    /// have asked about each shorter prefix of `partial` first, as [`visit_bindings`] does.
    pub(super) fn admit(&self, partial: &[Binding]) -> bool {
        partial.len().checked_sub(1).is_none_or(|last| {
            self.by_parameter[last]
                .iter()
                .all(|atom| self.statics.can_hold(ground_atom(atom, partial)))
        })
    }
}

/// Appends the positive predicate atoms of the top-level conjunction of `gd` to `atoms`.
fn collect_conjuncts<'a>(
    gd: &'a GoalDescription,
    atoms: &mut Vec<&'a PredicateAtomicFormula<Term>>,
) {
    match gd {
        GoalDescription::And(gds) => {
            for gd in gds {
                collect_conjuncts(gd, atoms);
            }
        }
        GoalDescription::AtomicFormula(AtomicFormula::Predicate(atom))
        | GoalDescription::Literal(Literal::AtomicFormula(AtomicFormula::Predicate(atom))) => {
            atoms.push(atom);
        }
        _ => {}
    }
}

/// The position in `params` of the last parameter `atom` uses.
///
/// `None` if it uses none, or if it has a function term or a variable outside `params`.
/// The formula walk rejects the last two.
fn last_parameter(
    atom: &PredicateAtomicFormula<Term>,
    params: &[(String, String)],
) -> Option<usize> {
    let mut last = None;
    for term in atom.values() {
        match term {
            Term::Name(_) => {}
            Term::Variable(variable) => {
                let variable = variable.to_string();
                let position = params.iter().position(|(name, _)| *name == variable)?;
                last = last.max(Some(position));
            }
            Term::Function(_) => return None,
        }
    }

    last
}

/// What grounding an action reads besides the action itself.
struct ActionContext<'a> {
    /// The predicates and objects atoms may name.
    vocab: &'a Vocabulary<'a>,
    /// The static facts, for pruning operators that can never apply.
    statics: &'a Statics<'a>,
    /// Grounds numeric effects.
    numerics: &'a Numerics,
    /// Decides what an action costs.
    metric: &'a PlanMetric,
}

/// Grounds one action schema into operators, one per parameter binding and
/// precondition disjunct, and appends them to `operators`. Returns their costs, which the
/// operators do not have yet.
///
/// Disjuncts that need a static fact the initial state lacks produce no
/// operator, so their costs are never looked up. [`StaticGuards`] skips most of
/// their bindings.
///
/// # Errors
///
/// Returns the errors of [`walk_goal_description`], [`extract_effects`],
/// [`PlanMetric::cost`], [`typed_params`] and [`Vocabulary::check_limits`].
fn ground_action(
    action: &ActionDefinition,
    context: &ActionContext<'_>,
    table: &mut FactTable,
    operators: &mut Vec<Operator>,
) -> Result<Vec<f64>, MiniplanError> {
    let ActionContext {
        vocab,
        statics,
        numerics,
        metric,
    } = context;
    let action_name = action.symbol().to_string();
    let params = typed_params(action.parameters())?;
    let precondition = combined_precondition(action);
    let mut costs = Vec::new();

    check_formula(&precondition, &params, vocab)?;
    let guards = StaticGuards::new(&precondition, &params, statics);
    let admits = |partial: &[Binding]| {
        vocab.check_limits()?;
        Ok::<_, MiniplanError>(guards.admit(partial))
    };
    visit_bindings(&params, vocab.objects, vocab.types, admits, |bindings| {
        let mut dnf = walk_goal_description(&precondition, bindings, vocab)?;
        dnf.retain(|literals| statics.admits(literals));
        if dnf.is_empty() {
            return Ok(());
        }

        let Some(cost) = metric.cost(action, bindings, vocab)? else {
            return Ok(());
        };
        let Some(numeric) = numerics.effects(action, bindings, vocab)? else {
            return Ok(());
        };
        let (add, del, conditional) =
            extract_effects(action.effect().as_ref(), bindings, vocab, table)?;
        for literals in &dnf {
            let (pre_pos, pre_neg) = table.literal_states(literals);
            operators.push(Operator {
                id: OpId(operators.len()),
                name: operator_name(&action_name, bindings),
                pre_pos,
                pre_neg,
                add: add.clone(),
                del: del.clone(),
                conditional: conditional.clone(),
                numeric: numeric.clone(),
                cost: 0,
            });
            costs.push(cost);
        }

        Ok(())
    })?;

    Ok(costs)
}

/// Walks `precondition` under the first binding of `params`, only to find its errors.
///
/// Whether a formula is malformed does not depend on the binding. This reports it even if
/// [`StaticGuards`] skips every binding. Parameters without objects have no binding, so
/// nothing is checked.
///
/// # Errors
///
/// Returns the errors of [`walk_goal_description`].
pub(super) fn check_formula(
    precondition: &GoalDescription,
    params: &[(String, String)],
    vocab: &Vocabulary<'_>,
) -> Result<(), MiniplanError> {
    let first: Option<Vec<Binding>> = params
        .iter()
        .map(|(name, sort)| {
            let object = *objects_of_type(vocab.objects, sort, vocab.types).first()?;
            Some((name.clone(), object.to_owned()))
        })
        .collect();

    if let Some(bindings) = first {
        walk_goal_description(precondition, &bindings, vocab)?;
    }

    Ok(())
}

/// Merges an action's precondition entries into one goal definition: their
/// conjunction, which is empty (true) for an action without precondition.
pub(crate) fn combined_precondition(action: &ActionDefinition) -> GoalDescription {
    let mut pre_gds: Vec<GoalDescription> = action
        .precondition()
        .iter()
        .filter_map(precondition_to_goal)
        .collect();

    if pre_gds.len() == 1 {
        pre_gds.remove(0)
    } else {
        GoalDescription::And(pre_gds)
    }
}

/// Formats a grounded operator name: `action(arg1,arg2)`, or just `action`
/// when there are no parameters.
pub(crate) fn operator_name(action_name: &str, bindings: &[Binding]) -> String {
    if bindings.is_empty() {
        return action_name.to_owned();
    }

    let args: Vec<&str> = bindings.iter().map(|(_, v)| v.as_str()).collect();
    format!("{}({})", action_name, args.join(","))
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::pddl_io::load_combined_str;

    /// A problem over the objects `a` to `d` with the static predicate `edge`, the fluent
    /// `at`, and one action `go` with `precondition`.
    fn load(precondition: &str) -> (Domain, Problem) {
        let source = format!(
            "(define (domain d) (:requirements :strips :negative-preconditions
                 :disjunctive-preconditions)
               (:predicates (edge ?x ?y) (at ?x))
               (:action go :parameters (?x ?y ?z)
                 :precondition {precondition}
                 :effect (and (at ?z) (not (at ?x)))))
             (define (problem p) (:domain d) (:objects a b c d)
               (:init (at a) (edge a b) (edge b c) (edge c d) (edge d b))
               (:goal (at d)))"
        );

        load_combined_str(&source).expect("source parses")
    }

    /// The names of the operators that the full product of bindings yields once
    /// [`Statics::admits`] has filtered it: the oracle for the guards.
    fn filtered_product(domain: &Domain, problem: &Problem) -> Vec<String> {
        let types = extract_types(domain).expect("types are supported");
        let objects = extract_objects(domain, problem).expect("types are supported");
        let limits = SetupLimits::default();
        let vocab = Vocabulary::new(declared_predicates(domain), &objects, &types, &limits);

        let rules = collect_derived(domain).expect("no derived predicates");
        let (_, init) = initial_facts(problem, &vocab, &rules).expect("initial facts are valid");
        let statics = Statics {
            fluent: rules.changing,
            init: &init,
        };
        let vocab = vocab.with_statics(&statics);
        let Some(StructureDef::Action(action)) = domain.structure().iter().next() else {
            panic!("the domain has one action");
        };
        let precondition = combined_precondition(action);
        let params = ["?x", "?y", "?z"].map(|name| (name.to_owned(), "object".to_owned()));

        let mut names = Vec::new();
        for bindings in vocab.bindings(&params).expect("no limits") {
            let dnf = walk_goal_description(&precondition, &bindings, &vocab).expect("walks");
            for _ in dnf.iter().filter(|literals| statics.admits(literals)) {
                names.push(operator_name("go", &bindings));
            }
        }

        names
    }

    /// The guards change neither which operators exist nor their order, whether the static
    /// atoms are conjuncts, repeat a variable or sit in a disjunction.
    #[test]
    fn guards_keep_the_operators_and_their_order() {
        for precondition in [
            "(and (at ?x) (edge ?x ?y) (edge ?y ?z))",
            "(and (at ?x) (and (edge ?z ?x)) (not (edge ?x ?y)))",
            "(and (at ?x) (edge ?y ?y))",
            "(and (edge ?x ?z) (or (edge ?x ?y) (edge ?y ?x) (at ?y)))",
            "(at ?x)",
        ] {
            let (domain, problem) = load(precondition);
            let task = ground(&domain, &problem).expect("task grounds");
            let names: Vec<String> = task.operators.iter().map(|op| op.name.clone()).collect();

            assert_eq!(names, filtered_product(&domain, &problem), "{precondition}");
        }
    }

    /// A malformed atom is an error even if the static atoms rule out every binding.
    #[test]
    fn malformed_atoms_fail_when_no_binding_is_admitted() {
        for (atom, expected) in [
            ("(missing ?x)", "undeclared predicate `missing`"),
            ("(at ?x ?y)", "`at` takes 1 arguments, not 2"),
            ("(edge ?x ?w)", "unbound variable `?w`"),
        ] {
            let (domain, problem) = load(&format!("(and (edge ?x ?x) {atom})"));
            let Err(MiniplanError::Ground(message)) = ground(&domain, &problem) else {
                panic!("{atom} should be rejected");
            };

            assert!(message.contains(expected), "{atom}: {message}");
        }
    }
}
