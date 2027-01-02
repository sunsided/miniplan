//! Grounding of the derived predicates that actions can change into [`Axiom`]s.

use crate::error::MiniplanError;
use crate::ground::action::{StaticGuards, check_formula};
use crate::ground::derived::DerivedRuleSet;
use crate::ground::formula::{Atom, FactTable, Vocabulary, walk_goal_description};
use crate::ground::statics::Statics;
use crate::ground::types::{Binding, visit_bindings};
use crate::task::Axiom;

/// Grounds the rules of `rules` whose predicate is not static: one axiom per binding of the
/// head's parameters and disjunct of the body, in the order of their layers.
///
/// Bodies that need a static fact the initial state lacks produce no axiom.
///
/// # Errors
///
/// Returns the errors of [`walk_goal_description`] and [`Vocabulary::check_limits`].
pub(super) fn ground_axioms(
    rules: &DerivedRuleSet,
    vocab: &Vocabulary<'_>,
    statics: &Statics<'_>,
    table: &mut FactTable,
) -> Result<Vec<Axiom>, MiniplanError> {
    let mut axioms = Vec::new();
    for rule in &rules.rules {
        if rule.is_static {
            continue;
        }

        check_formula(&rule.body, &rule.params, vocab)?;
        let guards = StaticGuards::new(&rule.body, &rule.params, statics);
        let admits = |partial: &[Binding]| {
            vocab.check_limits()?;
            Ok::<_, MiniplanError>(guards.admit(partial))
        };
        visit_bindings(
            &rule.params,
            vocab.objects,
            vocab.types,
            admits,
            |bindings| {
                let mut dnf = walk_goal_description(&rule.body, bindings, vocab)?;
                dnf.retain(|literals| statics.admits(literals));
                for literals in &dnf {
                    let args = bindings.iter().map(|(_, value)| value.clone()).collect();
                    let head: Atom = (rule.head_name.clone(), args);
                    let (pos, neg) = table.literal_states(literals);
                    axioms.push(Axiom {
                        head: table.id(&head),
                        pos,
                        neg,
                        layer: rule.layer,
                    });
                }

                Ok(())
            },
        )?;
    }

    Ok(axioms)
}
