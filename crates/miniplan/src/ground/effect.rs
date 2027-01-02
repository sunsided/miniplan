//! Grounding of action effects into add, delete and conditional effect sets.

use pddl::{AtomicFormula, ConditionalEffect, EffectCondition, Effects, PrimitiveEffect};

use crate::error::MiniplanError;
use crate::ground::formula::{
    Atom, FactTable, LiteralSet, Vocabulary, ground_atom, walk_goal_description,
};
use crate::ground::types::Binding;
use crate::task::{CondEffect, State};

/// Grounded effects of one operator: `(add, delete, conditional effects)`.
type GroundEffects = (State, State, Vec<CondEffect>);

/// The atoms of one operator's effects, before they are interned.
#[derive(Default)]
struct EffectAtoms {
    /// Atoms the operator adds.
    add: Vec<Atom>,
    /// Atoms the operator deletes.
    del: Vec<Atom>,
    /// Conditional effects as `(condition, add, delete)`, one per condition disjunct.
    conditional: Vec<(LiteralSet, Vec<Atom>, Vec<Atom>)>,
}

/// Grounds an action's effects under `bindings`.
///
/// Plain effects go to the add and delete sets. A `forall` grounds its body
/// once per binding of its variables. Each disjunct of a `when` condition
/// becomes one [`CondEffect`]; a condition that cannot hold yields none.
/// Numeric and object fluent effects are ignored here; see
/// [`Numerics::effects`](crate::ground::numeric::Numerics::effects) and
/// [`ActionCost`](crate::ground::cost::ActionCost).
///
/// # Errors
///
/// Returns [`MiniplanError::Ground`] when a `when` condition is rejected by
/// [`walk_goal_description`] or an effect atom by [`Vocabulary::check`], and
/// [`MiniplanError::Unsupported`] when such a condition can be undefined.
pub(super) fn extract_effects(
    effects: Option<&Effects>,
    bindings: &[Binding],
    vocab: &Vocabulary<'_>,
    table: &mut FactTable,
) -> Result<GroundEffects, MiniplanError> {
    let mut atoms = EffectAtoms::default();
    for ceffect in effects.into_iter().flatten() {
        collect_effect(ceffect, bindings, vocab, &mut atoms)?;
    }

    let conditional = atoms
        .conditional
        .iter()
        .map(|(condition, add, del)| {
            let (cond_pos, cond_neg) = table.literal_states(condition);
            CondEffect {
                cond_pos,
                cond_neg,
                add: table.state(add),
                del: table.state(del),
            }
        })
        .collect();

    Ok((
        table.state(&atoms.add),
        table.state(&atoms.del),
        conditional,
    ))
}

/// Adds the atoms of one effect under `bindings` to `atoms`, expanding `forall`.
///
/// # Errors
///
/// As for [`extract_effects`].
fn collect_effect(
    ceffect: &ConditionalEffect,
    bindings: &[Binding],
    vocab: &Vocabulary<'_>,
    atoms: &mut EffectAtoms,
) -> Result<(), MiniplanError> {
    match ceffect {
        ConditionalEffect::Effect(pe) => {
            plain_effect(pe, bindings, vocab, &mut atoms.add, &mut atoms.del)
        }
        ConditionalEffect::Forall(forall) => {
            for inner in vocab.quantified_bindings(&forall.variables, bindings)? {
                for nested in &forall.effects {
                    collect_effect(nested, &inner, vocab, atoms)?;
                }
            }

            Ok(())
        }
        ConditionalEffect::When(when) => {
            let condition = walk_goal_description(&when.condition, bindings, vocab)?;
            let (mut add, mut del) = (Vec::new(), Vec::new());
            let body = match &when.effect {
                EffectCondition::Single(pe) => std::slice::from_ref(pe),
                EffectCondition::All(pes) => pes.as_slice(),
            };
            for pe in body {
                plain_effect(pe, bindings, vocab, &mut add, &mut del)?;
            }

            // Disjuncts may overlap; firing the same adds and deletes twice changes nothing.
            for conjunction in condition {
                if let Some(numerics) = vocab.numerics {
                    numerics.reject_undefined(&conjunction.pos)?;
                }

                atoms
                    .conditional
                    .push((conjunction, add.clone(), del.clone()));
            }

            Ok(())
        }
    }
}

/// Pushes the atom of a grounded primitive effect to `add` (positive atom) or
/// `del` (negated atom).
///
/// Equality atoms are dropped. Numeric fluent effects are grounded separately, and object fluents are not supported, so both are no-ops here.
///
/// # Errors
///
/// Returns the error of [`Vocabulary::check`] for the atom.
fn plain_effect(
    pe: &PrimitiveEffect,
    bindings: &[Binding],
    vocab: &Vocabulary<'_>,
    add: &mut Vec<Atom>,
    del: &mut Vec<Atom>,
) -> Result<(), MiniplanError> {
    let (af, target) = match pe {
        PrimitiveEffect::AtomicFormula(af) => (af, add),
        PrimitiveEffect::NotAtomicFormula(af) => (af, del),
        PrimitiveEffect::AssignNumericFluent(_, _, _)
        | PrimitiveEffect::AssignObjectFluent(_, _) => return Ok(()),
    };

    if let AtomicFormula::Predicate(pred) = af {
        let atom = ground_atom(pred, bindings);
        vocab.check(&atom)?;
        target.push(atom);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::ground::ground;
    use crate::pddl_io::load_combined_str;

    /// Regression: a `when` whose condition is false under the binding (here
    /// `(not (= ?x ?y))` with `?x = ?y`) used to fire unconditionally, because an
    /// unsatisfiable condition became the always-true one.
    #[test]
    fn unsatisfiable_when_condition_yields_no_effect() {
        let (domain, problem) = load_combined_str(
            "(define (domain w) (:requirements :strips :equality :conditional-effects)
               (:predicates (p) (q ?x))
               (:action a :parameters (?x ?y) :precondition (p)
                  :effect (when (and (p) (not (= ?x ?y))) (q ?x))))
             (define (problem w1) (:domain w) (:objects o1 o2) (:init (p)) (:goal (q o1)))",
        )
        .expect("source parses");
        let task = ground(&domain, &problem).expect("grounds");

        for op in &task.operators {
            let same = op.name == "a(o1,o1)" || op.name == "a(o2,o2)";
            assert_eq!(op.conditional.is_empty(), same, "{}", op.name);
        }
    }

    /// Each disjunct of a `when` condition fires the effect on its own, and a `forall`
    /// effect applies to every object.
    #[test]
    fn disjunctive_when_and_forall_effects() {
        let (domain, problem) = load_combined_str(
            "(define (domain w) (:requirements :adl)
               (:predicates (p) (q) (on ?x))
               (:action a :parameters ()
                  :effect (and (when (or (p) (q)) (not (p))) (forall (?x) (not (on ?x)))))
               (:action b :parameters () :effect (q)))
             (define (problem w1) (:domain w) (:objects o1 o2) (:init (p) (on o1) (on o2))
               (:goal (not (p))))",
        )
        .expect("source parses");
        let task = ground(&domain, &problem).expect("grounds");
        let op = &task.operators[0];

        assert_eq!(op.conditional.len(), 2);
        assert_eq!(op.del.0.count_ones(..), 2);
        let next = task.init.apply(op);
        assert_eq!(next.0.count_ones(..), 0, "{next:?}");
    }
}
