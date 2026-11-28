//! Goal formulas to disjunctive normal form, and literal sets to fact bitsets.
//!
//! [`walk_goal_description`] ignores the variables bound by `exists` and
//! `forall` (it drops them and walks the body under the outer bindings). For
//! quantifier-aware evaluation of derived-predicate bodies, use
//! [`derived::eval_gd`](crate::ground::derived::eval_gd) instead.

use pddl::{AtomicFormula, FunctionTerm, GoalDescription, Literal, PredicateAtomicFormula, Term};

use crate::error::MiniplanError;
use crate::ground::types::Binding;
use crate::task::{Fact, State, Task};

/// A grounded atom as `(predicate name, argument names)`.
pub(super) type Atom = (String, Vec<String>);

/// One conjunction of a formula in disjunctive normal form.
///
/// A goal or precondition is a `Vec<LiteralSet>`: a disjunction of these
/// conjunctions. An empty vector is unsatisfiable (`false`), a set with both
/// lists empty is trivially true.
#[derive(Debug, Clone, Default)]
pub(super) struct LiteralSet {
    /// Atoms that must hold.
    pub pos: Vec<Atom>,
    /// Atoms that must not hold.
    pub neg: Vec<Atom>,
}

/// Converts a goal definition under `bindings` into disjunctive normal form.
///
/// `and` multiplies out its operands, `or` concatenates them. Equalities are
/// decided statically from the names both sides ground to: a positive
/// equality is true when they match, a negated one when they differ.
/// Quantifiers are not expanded (see the module docs).
///
/// # Errors
///
/// Returns [`MiniplanError::Ground`] for a negated non-atomic formula, an
/// `imply`, or a numeric comparison anywhere in `gd`.
pub(super) fn walk_goal_description(
    gd: &GoalDescription,
    bindings: &[Binding],
) -> Result<Vec<LiteralSet>, MiniplanError> {
    match gd {
        GoalDescription::AtomicFormula(af) => Ok(walk_atomic_formula(af, bindings)),
        GoalDescription::Literal(lit) => Ok(walk_literal(lit, bindings)),
        GoalDescription::And(gds) => walk_conjunction(gds, bindings),
        GoalDescription::Or(gds) => {
            let mut all = Vec::new();
            for g in gds {
                all.extend(walk_goal_description(g, bindings)?);
            }

            Ok(all)
        }
        GoalDescription::Not(inner) => match inner.as_ref() {
            GoalDescription::AtomicFormula(af) => Ok(walk_negated_atomic_formula(af, bindings)),
            GoalDescription::Literal(lit) => Ok(walk_negated_literal(lit, bindings)),
            _ => Err(MiniplanError::Ground(
                "negation of non-atom in goal not supported".into(),
            )),
        },
        GoalDescription::Imply(_, _) => {
            Err(MiniplanError::Ground("imply in goal not supported".into()))
        }
        GoalDescription::ForAll(_, body) | GoalDescription::Exists(_, body) => {
            walk_goal_description(body, bindings)
        }
        GoalDescription::FluentComparison(_) => Err(MiniplanError::Ground(
            "numeric comparison in goal not supported in v1".into(),
        )),
    }
}

/// Converts the conjunction of `gds` into disjunctive normal form by
/// multiplying out the operands left to right.
///
/// # Errors
///
/// Propagates the errors of [`walk_goal_description`] for any operand.
fn walk_conjunction(
    gds: &[GoalDescription],
    bindings: &[Binding],
) -> Result<Vec<LiteralSet>, MiniplanError> {
    let mut results = vec![LiteralSet::default()];
    for g in gds {
        let sub = walk_goal_description(g, bindings)?;
        results = cartesian_product_dnf(&results, &sub);
    }

    Ok(results)
}

/// Converts a literal into disjunctive normal form.
fn walk_literal(lit: &Literal<Term>, bindings: &[Binding]) -> Vec<LiteralSet> {
    match lit {
        Literal::AtomicFormula(af) => walk_atomic_formula(af, bindings),
        Literal::NotAtomicFormula(af) => walk_negated_atomic_formula(af, bindings),
    }
}

/// Converts a positive atomic formula into a single conjunction.
///
/// A predicate yields one conjunction with the atom. An equality is a
/// constraint rather than a fact and is decided right away: trivially true
/// when both sides ground to the same name, unsatisfiable (no conjunction)
/// otherwise.
fn walk_atomic_formula(af: &AtomicFormula<Term>, bindings: &[Binding]) -> Vec<LiteralSet> {
    match af {
        AtomicFormula::Equality(eq) => {
            if same_object(eq.first(), eq.second(), bindings) {
                vec![LiteralSet::default()]
            } else {
                vec![]
            }
        }
        AtomicFormula::Predicate(pred) => vec![LiteralSet {
            pos: vec![ground_atom(pred, bindings)],
            neg: Vec::new(),
        }],
    }
}

/// Whether `first` and `second` ground to the same name under `bindings`.
fn same_object(first: &Term, second: &Term, bindings: &[Binding]) -> bool {
    term_to_string(first, bindings) == term_to_string(second, bindings)
}

/// Converts a negated atomic formula into disjunctive normal form.
///
/// A negated equality is decided right away: unsatisfiable (no conjunction)
/// when both sides ground to the same name, trivially true otherwise.
fn walk_negated_atomic_formula(af: &AtomicFormula<Term>, bindings: &[Binding]) -> Vec<LiteralSet> {
    match af {
        AtomicFormula::Equality(eq) => {
            if same_object(eq.first(), eq.second(), bindings) {
                vec![]
            } else {
                vec![LiteralSet::default()]
            }
        }
        AtomicFormula::Predicate(pred) => vec![LiteralSet {
            pos: Vec::new(),
            neg: vec![ground_atom(pred, bindings)],
        }],
    }
}

/// Converts `(not lit)` into disjunctive normal form.
///
/// The literal's own polarity is ignored: `(not (not p))` is read as
/// `(not p)`.
fn walk_negated_literal(lit: &Literal<Term>, bindings: &[Binding]) -> Vec<LiteralSet> {
    match lit {
        Literal::NotAtomicFormula(af) | Literal::AtomicFormula(af) => {
            walk_negated_atomic_formula(af, bindings)
        }
    }
}

/// Grounds a predicate application under `bindings` into an [`Atom`].
pub(super) fn ground_atom(pred: &PredicateAtomicFormula<Term>, bindings: &[Binding]) -> Atom {
    let args = pred
        .values()
        .iter()
        .map(|t| term_to_string(t, bindings))
        .collect();

    (pred.predicate().to_string(), args)
}

/// Grounds a term to an object name.
///
/// Variables are replaced by their binding; unbound variables keep their own
/// name (including the `?`). Function terms render as `f(a,b)`.
pub(crate) fn term_to_string(term: &Term, bindings: &[Binding]) -> String {
    match term {
        Term::Name(n) => n.to_string(),
        Term::Variable(v) => {
            let var_name = v.to_string();
            bindings
                .iter()
                .find(|(name, _)| name == &var_name)
                .map_or_else(|| var_name, |(_, val)| val.clone())
        }
        Term::Function(ft) => function_term_to_string(ft, bindings),
    }
}

/// Renders a function term as `f(a,b)`, or just `f` without arguments.
fn function_term_to_string(ft: &FunctionTerm, bindings: &[Binding]) -> String {
    let symbol = ft.symbol().to_string();
    let args: Vec<String> = ft
        .terms()
        .iter()
        .map(|t| term_to_string(t, bindings))
        .collect();
    if args.is_empty() {
        symbol
    } else {
        format!("{}({})", symbol, args.join(","))
    }
}

/// Multiplies two formulas in disjunctive normal form (conjunction of two
/// disjunctions).
///
/// Every pair of conjunctions is merged. If either side is empty (false), the
/// product is empty (false) too.
fn cartesian_product_dnf(left: &[LiteralSet], right: &[LiteralSet]) -> Vec<LiteralSet> {
    let mut result = Vec::new();
    for l in left {
        for r in right {
            let mut pos = l.pos.clone();
            pos.extend_from_slice(&r.pos);
            let mut neg = l.neg.clone();
            neg.extend_from_slice(&r.neg);
            result.push(LiteralSet { pos, neg });
        }
    }

    result
}

/// Converts a conjunction into `(positive, negative)` fact bitsets sized for
/// `task`.
///
/// Atoms outside the task's fact universe are silently dropped.
pub(super) fn build_state_from_literals(literals: &LiteralSet, task: &Task) -> (State, State) {
    (
        atoms_to_state(&literals.pos, task),
        atoms_to_state(&literals.neg, task),
    )
}

/// Sets the bit of every atom in `atoms` that is part of the task's fact
/// universe.
fn atoms_to_state(atoms: &[Atom], task: &Task) -> State {
    let mut state = State::new(task.num_facts());
    for (pred, args) in atoms {
        let fact = Fact {
            predicate: pred.clone(),
            args: args.clone(),
        };
        if let Some(id) = task.fact_id(&fact) {
            state.set(id, true);
        }
    }

    state
}

#[cfg(test)]
mod tests {
    use pddl::Parser;

    use super::*;

    /// Parses `src` as a goal description.
    fn goal(src: &str) -> GoalDescription {
        GoalDescription::from_str(src).expect("goal parses")
    }

    /// The bindings `?a -> a`, `?b -> b`, `?c -> a`.
    fn bindings() -> Vec<Binding> {
        vec![
            ("?a".into(), "a".into()),
            ("?b".into(), "b".into()),
            ("?c".into(), "a".into()),
        ]
    }

    /// A positive equality holds exactly when both sides name the same object.
    #[test]
    fn positive_equality_is_decided() {
        let holds = walk_goal_description(&goal("(= ?a ?c)"), &bindings()).unwrap();
        let fails = walk_goal_description(&goal("(= ?a ?b)"), &bindings()).unwrap();

        assert_eq!(holds.len(), 1);
        assert!(fails.is_empty());
    }

    /// A false operand makes the whole conjunction false instead of being dropped.
    #[test]
    fn false_conjunct_falsifies_the_conjunction() {
        let dnf =
            walk_goal_description(&goal("(and (p ?a) (not (= ?a ?c)))"), &bindings()).unwrap();

        assert!(dnf.is_empty(), "{dnf:?}");
    }

    /// A true inequality leaves the other conjuncts in place.
    #[test]
    fn true_inequality_keeps_the_conjunction() {
        let dnf =
            walk_goal_description(&goal("(and (p ?a) (not (= ?a ?b)))"), &bindings()).unwrap();

        assert_eq!(dnf.len(), 1);
        assert_eq!(dnf[0].pos, vec![("p".to_owned(), vec!["a".to_owned()])]);
    }
}
