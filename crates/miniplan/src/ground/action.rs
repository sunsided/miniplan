//! The grounding entry point: fact universe, initial state, goal and operators.

use pddl::{ActionDefinition, Domain, GoalDescription, Problem, StructureDef};
use pddl::{InitElement, PreconditionGoalDescription};
use rustc_hash::FxHashSet;

use crate::error::MiniplanError;
use crate::ground::cost::{ActionCost, NumericValues, check_metric, numeric_values};
use crate::ground::derived;
use crate::ground::derived::collect as collect_derived;
use crate::ground::effect::extract_effects;
use crate::ground::formula::{Atom, FactTable, LiteralSet, Vocabulary, walk_goal_description};
use crate::ground::types::{
    Binding, extract_objects, extract_types, generate_bindings, type_to_string,
};
use crate::task::{Fact, OpId, Operator, State, Task, TaskMeta};

/// Ground a PDDL domain and problem into a [`Task`].
///
/// This is the main entry point for grounding. It extracts types and objects,
/// grounds all operators, and constructs the initial state and goal
/// specification. The fact universe holds exactly the facts that the initial
/// state, the goal or some operator mentions.
///
/// # Errors
///
/// Returns [`MiniplanError::Ground`] when
///
/// - a derived predicate is unsupported: it appears in an action effect,
///   references itself, references another derived predicate, references a
///   fluent predicate, or uses a numeric comparison in its body;
/// - the goal is unsatisfiable (its disjunctive normal form is empty);
/// - the goal or an action precondition or `when` condition uses a negated
///   non-atomic formula, `imply`, or a numeric comparison;
/// - an atom uses an undeclared predicate, a wrong arity, an unbound variable
///   or an unknown object;
/// - an action cost is not a whole number, or a cost fluent has no value.
///
/// Returns [`MiniplanError::Unsupported`] when the domain has a PDDL+
/// `:process` or `:event`, the goal is disjunctive, an action cost is not a
/// number or a single fluent (see [`ActionCost`]), or the `:metric` is not
/// `(minimize (total-cost))`.
pub fn ground(domain: &Domain, problem: &Problem) -> Result<Task, MiniplanError> {
    reject_pddl_plus(domain)?;
    check_metric(problem)?;

    let types = extract_types(domain);
    let objects = extract_objects(domain, problem);
    let derived_rules = collect_derived(domain)?;
    let derived_heads = derived_rules
        .rules
        .iter()
        .map(|rule| (rule.head_name.clone(), rule.params.len()));
    let vocab = Vocabulary::new(
        declared_predicates(domain).chain(derived_heads),
        &objects,
        &types,
    );

    let mut table = FactTable::default();
    let (init_atoms, init_facts) = initial_facts(problem, &vocab, &derived_rules)?;
    let init = table.state(&init_atoms);
    let statics = Statics {
        fluent: derived::extract_fluent_names(domain),
        init: &init_facts,
    };

    let (goal_pos, goal_neg) = table.literal_states(&goal_literals(problem, &vocab)?);
    let values = numeric_values(problem);
    let mut operators = Vec::new();
    for def in domain.structure().iter() {
        if let StructureDef::Action(action) = def {
            let context = ActionContext {
                vocab: &vocab,
                statics: &statics,
                values: &values,
            };
            ground_action(action, &context, &mut table, &mut operators)?;
        }
    }

    let mut task = Task {
        facts: table.facts,
        fact_index: table.index,
        operators,
        init,
        goal_pos,
        goal_neg,
        objects,
        types,
        metadata: TaskMeta {
            domain_name: domain.name().to_string(),
            problem_name: problem.name().to_string(),
            requirements: domain
                .requirements()
                .iter()
                .map(std::string::ToString::to_string)
                .collect(),
        },
    };
    resize_states(&mut task);

    Ok(task)
}

/// Grows every bitset of `task` to the final number of facts, so states
/// compare and hash alike however early they were built.
fn resize_states(task: &mut Task) {
    let num_facts = task.num_facts();
    let grow = |state: &mut State| state.0.grow(num_facts);
    grow(&mut task.init);
    grow(&mut task.goal_pos);
    grow(&mut task.goal_neg);
    for op in &mut task.operators {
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
}

/// The domain's declared predicates with their arities.
pub(crate) fn declared_predicates(domain: &Domain) -> impl Iterator<Item = (String, usize)> + '_ {
    domain
        .predicates()
        .iter()
        .map(|pred| (pred.predicate().to_string(), pred.variables().len()))
}

/// Fails on the first PDDL+ process or event of the domain.
///
/// Both change the state on their own, so grounding only the actions would
/// plan as if they did not exist.
///
/// # Errors
///
/// Returns [`MiniplanError::Unsupported`] naming the process or event.
pub(crate) fn reject_pddl_plus(domain: &Domain) -> Result<(), MiniplanError> {
    for def in domain.structure().iter() {
        let unsupported = match def {
            StructureDef::Process(process) => format!("PDDL+ process `{}`", **process.symbol()),
            StructureDef::Event(event) => format!("PDDL+ event `{}`", **event.symbol()),
            _ => continue,
        };

        return Err(MiniplanError::Unsupported(unsupported));
    }

    Ok(())
}

/// The initial facts: the problem's `:init` atoms followed by the facts the
/// derived predicates derive from them, as a list in that order and as a set.
///
/// # Errors
///
/// Returns the errors of [`init_atoms`] and [`derived::derive`].
fn initial_facts(
    problem: &Problem,
    vocab: &Vocabulary<'_>,
    derived_rules: &derived::DerivedRuleSet,
) -> Result<(Vec<Atom>, FxHashSet<Fact>), MiniplanError> {
    let mut atoms = init_atoms(problem, vocab)?;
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
/// Numeric and object fluent initialisations are skipped here; action costs
/// read numeric ones through [`numeric_values`].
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
    let goal_gds: Vec<GoalDescription> = problem
        .goals()
        .iter()
        .filter_map(precondition_to_goal)
        .collect();

    let mut dnf = walk_goal_description(&GoalDescription::And(goal_gds), &[], vocab)?;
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

/// The static facts of a task: those of predicates no action changes.
struct Statics<'a> {
    /// Predicates some action adds or deletes.
    fluent: FxHashSet<String>,
    /// The initial facts, derived facts included.
    init: &'a FxHashSet<Fact>,
}

impl Statics<'_> {
    /// Whether `literals` can ever hold: no static positive atom is false in the
    /// initial state.
    ///
    /// Negative atoms are not checked, so the relaxed heuristics, which ignore
    /// negative conditions, see the same operators as the lifted planners do.
    fn admits(&self, literals: &LiteralSet) -> bool {
        literals.pos.iter().all(|(predicate, args)| {
            self.fluent.contains(predicate)
                || self.init.contains(&Fact {
                    predicate: predicate.clone(),
                    args: args.clone(),
                })
        })
    }
}

/// What grounding an action reads besides the action itself.
struct ActionContext<'a> {
    /// The predicates and objects atoms may name.
    vocab: &'a Vocabulary<'a>,
    /// The static facts, for pruning operators that can never apply.
    statics: &'a Statics<'a>,
    /// The numeric fluents of `:init`, for action costs.
    values: &'a NumericValues,
}

/// Grounds one action schema into operators, one per parameter binding and
/// precondition disjunct, and appends them to `operators`.
///
/// Disjuncts that need a static fact the initial state lacks produce no
/// operator, so their costs are never looked up.
///
/// # Errors
///
/// Returns the errors of [`walk_goal_description`], [`extract_effects`] and
/// [`ActionCost`].
fn ground_action(
    action: &ActionDefinition,
    context: &ActionContext<'_>,
    table: &mut FactTable,
    operators: &mut Vec<Operator>,
) -> Result<(), MiniplanError> {
    let ActionContext {
        vocab,
        statics,
        values,
    } = context;
    let action_name = action.symbol().to_string();
    let params: Vec<(String, String)> = action
        .parameters()
        .iter()
        .map(|typed_var| {
            (
                typed_var.value().to_string(),
                type_to_string(typed_var.type_()),
            )
        })
        .collect();
    let precondition = combined_precondition(action);
    let cost = ActionCost::of(action)?;

    for bindings in &generate_bindings(&params, vocab.objects, vocab.types) {
        let mut dnf = walk_goal_description(&precondition, bindings, vocab)?;
        dnf.retain(|literals| statics.admits(literals));
        if dnf.is_empty() {
            continue;
        }

        let cost = cost.ground(bindings, values, &action_name)?;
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
                cost,
            });
        }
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
