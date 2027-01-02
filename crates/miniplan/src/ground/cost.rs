//! Action costs from `(increase (total-cost) ...)` effects.

use pddl::{ActionDefinition, Domain, FluentExpression, FunctionHead, InitElement, Problem};
use pddl::{AssignOp, ConditionalEffect, EffectCondition, PrimitiveEffect};
use pddl::{BinaryComparison, EqualityAtomicFormula, FluentComparison, FunctionTerm, Term};
use pddl::{MetricFluentExpression, Optimization, StructureDef};
use rustc_hash::FxHashMap;

use crate::error::MiniplanError;
use crate::ground::formula::{Atom, term_to_string};
use crate::ground::types::Binding;

/// The numeric fluents of a problem's `:init`, as `(function, arguments) -> value`.
pub(crate) type NumericValues = FxHashMap<Atom, f64>;

/// How one action schema increases `total-cost`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ActionCost {
    /// The same cost for every binding: the increase's constant, or [`default_cost`] when
    /// the action does not increase `total-cost`.
    Constant(u32),
    /// The value of a numeric fluent such as `(dist ?a ?b)`, looked up in `:init` per
    /// binding.
    Fluent(FunctionHead),
}

impl ActionCost {
    /// Reads the cost of `action` from its single top-level `(increase (total-cost) x)`,
    /// where `x` is a number or a numeric fluent. Without one it is `default_cost`; see
    /// [`default_cost`].
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::Ground`] for a constant that is not a whole number in
    /// `0..=u32::MAX`, and [`MiniplanError::Unsupported`] for a cost increase inside a
    /// `forall` or `when`, more than one cost increase, or an arithmetic cost expression.
    pub(crate) fn of(action: &ActionDefinition, default_cost: u32) -> Result<Self, MiniplanError> {
        let name = action.symbol().to_string();
        let unsupported = |what: &str| {
            Err(MiniplanError::Unsupported(format!(
                "{what} in action `{name}`"
            )))
        };

        let mut cost = None;
        for ceffect in action.effect().iter().flatten() {
            match ceffect {
                ConditionalEffect::Effect(pe) => {
                    let Some(exp) = cost_increase(pe) else {
                        continue;
                    };
                    if cost.is_some() {
                        return unsupported("more than one `total-cost` increase");
                    }

                    cost = Some(match exp {
                        FluentExpression::Number(n) => Self::Constant(whole_cost(**n, &name)?),
                        FluentExpression::Function(head) => Self::Fluent(head.clone()),
                        _ => return unsupported("arithmetic `total-cost` increase"),
                    });
                }
                ConditionalEffect::Forall(_) | ConditionalEffect::When(_)
                    if primitive_effects(ceffect)
                        .into_iter()
                        .any(|pe| cost_increase(pe).is_some()) =>
                {
                    return unsupported("`total-cost` increase inside `forall` or `when`");
                }
                ConditionalEffect::Forall(_) | ConditionalEffect::When(_) => {}
            }
        }

        Ok(cost.unwrap_or(Self::Constant(default_cost)))
    }

    /// The cost of the action under `bindings`, or `None` if its fluent has no value there.
    /// PDDL forbids an action whose effect reads an undefined fluent, so it has no operator.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::Ground`] when `:init` gives the function no value for any
    /// arguments, which is more likely a mistake than intended, or when the value is not a
    /// whole number in `0..=u32::MAX`.
    pub(crate) fn ground(
        &self,
        bindings: &[Binding],
        values: &NumericValues,
        action_name: &str,
    ) -> Result<Option<u32>, MiniplanError> {
        let head = match self {
            Self::Constant(cost) => return Ok(Some(*cost)),
            Self::Fluent(head) => head,
        };

        let key: Atom = match head {
            FunctionHead::Simple(fs) => (fs.to_string(), Vec::new()),
            FunctionHead::WithTerms(fs, terms) => (
                fs.to_string(),
                terms.iter().map(|t| term_to_string(t, bindings)).collect(),
            ),
        };
        let Some(&value) = values.get(&key) else {
            if values.keys().any(|(function, _)| *function == key.0) {
                return Ok(None);
            }

            let shown = std::iter::once(key.0.as_str())
                .chain(key.1.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join(" ");
            return Err(MiniplanError::Ground(format!(
                "cost `({shown})` of action '{action_name}' has no value in :init"
            )));
        };

        whole_cost(value, action_name).map(Some)
    }
}

/// The cost of an action that does not increase `total-cost`.
///
/// With a `:metric` such an action is free, as PDDL defines it. Without one every action
/// counts `1`, so the plan cost is the number of steps.
pub(crate) fn default_cost(problem: &Problem) -> u32 {
    u32::from(problem.metric_spec().is_none())
}

/// Checks that the problem's `:metric`, if any, is `(minimize (total-cost))`, the only
/// cost the planners accumulate.
///
/// # Errors
///
/// Returns [`MiniplanError::Unsupported`] for any other metric: plans that minimize
/// `total-cost` would not be optimal for it.
pub(crate) fn check_metric(problem: &Problem) -> Result<(), MiniplanError> {
    let Some(metric) = problem.metric_spec() else {
        return Ok(());
    };

    let minimizes_total_cost = matches!(metric.optimization(), Optimization::Minimize)
        && matches!(
            metric.expression(),
            MetricFluentExpression::Function(f, args)
                if args.is_empty() && f.eq_ignore_ascii_case("total-cost")
        );
    if minimizes_total_cost {
        Ok(())
    } else {
        Err(MiniplanError::Unsupported(
            "metric other than (minimize (total-cost))".into(),
        ))
    }
}

/// The numeric fluent values set in the problem's `:init`.
pub(crate) fn numeric_values(problem: &Problem) -> NumericValues {
    problem
        .init()
        .iter()
        .filter_map(|elem| match elem {
            InitElement::IsValue(term, value) => Some((
                (
                    term.symbol().to_string(),
                    term.names().iter().map(ToString::to_string).collect(),
                ),
                **value,
            )),
            _ => None,
        })
        .collect()
}

/// The expression added to `total-cost` by `pe`, if it is such an increase.
fn cost_increase(pe: &PrimitiveEffect) -> Option<&FluentExpression> {
    match pe {
        PrimitiveEffect::AssignNumericFluent(AssignOp::Increase, head, exp)
            if is_total_cost(head) =>
        {
            Some(exp)
        }
        _ => None,
    }
}

/// A numeric effect as `(operation, changed function, operand)`.
pub(super) type NumericChange = (AssignOp, FunctionHead, FluentExpression);

/// `effect` as a numeric effect, if it is one.
///
/// `(assign (f) (g))` can also assign an object, and that is how the parser reads it.
pub(super) fn numeric_change(effect: &PrimitiveEffect) -> Option<NumericChange> {
    match effect {
        PrimitiveEffect::AssignNumericFluent(op, head, by) => {
            Some((op.clone(), head.clone(), by.clone()))
        }
        PrimitiveEffect::AssignObjectFluent(target, Some(Term::Function(source))) => Some((
            AssignOp::Assign,
            function_head(target),
            FluentExpression::Function(function_head(source)),
        )),
        _ => None,
    }
}

/// `equality` as a numeric comparison, if both sides are functions. The parser reads
/// `(= (f) (g))` as an equality of objects.
pub(super) fn numeric_equality(equality: &EqualityAtomicFormula<Term>) -> Option<FluentComparison> {
    let (Term::Function(first), Term::Function(second)) = (equality.first(), equality.second())
    else {
        return None;
    };
    let side = |term| FluentExpression::Function(function_head(term));

    Some(FluentComparison::new(
        BinaryComparison::Equal,
        side(first),
        side(second),
    ))
}

/// The numeric reading of the function term `term`.
fn function_head(term: &FunctionTerm) -> FunctionHead {
    FunctionHead::WithTerms(term.symbol().clone(), term.terms().to_vec())
}

/// Every primitive effect of `ceffect`, those inside `forall` and `when` included.
pub(super) fn primitive_effects(ceffect: &ConditionalEffect) -> Vec<&PrimitiveEffect> {
    match ceffect {
        ConditionalEffect::Effect(pe) => vec![pe],
        ConditionalEffect::Forall(forall) => {
            forall.effects.iter().flat_map(primitive_effects).collect()
        }
        ConditionalEffect::When(when) => match &when.effect {
            EffectCondition::Single(pe) => vec![pe],
            EffectCondition::All(pes) => pes.iter().collect(),
        },
    }
}

/// Fails if an action changes the plan cost in a way [`ActionCost`] cannot express.
///
/// Costs are read once, from `:init`. So `total-cost` may only be increased, and no action
/// may change a numeric fluent that another cost reads.
///
/// # Errors
///
/// Returns [`MiniplanError::Unsupported`] naming the action.
pub(crate) fn reject_changing_costs(domain: &Domain) -> Result<(), MiniplanError> {
    let effects: Vec<(&ActionDefinition, &PrimitiveEffect)> = domain
        .structure()
        .iter()
        .filter_map(|def| match def {
            StructureDef::Action(action) => Some(action),
            _ => None,
        })
        .flat_map(|action| {
            let ceffects = action.effect().iter().flatten();
            ceffects
                .flat_map(primitive_effects)
                .map(move |pe| (action, pe))
        })
        .collect();
    let read: Vec<&str> = effects
        .iter()
        .filter_map(|(_, pe)| match cost_increase(pe) {
            Some(FluentExpression::Function(head)) => Some(function_name(head)),
            _ => None,
        })
        .collect();

    for (action, pe) in effects {
        let Some((op, head, _)) = numeric_change(pe) else {
            continue;
        };

        let action = action.symbol().to_string();
        let changed = function_name(&head);
        if is_total_cost(&head) && !matches!(op, AssignOp::Increase) {
            return Err(MiniplanError::Unsupported(format!(
                "change of `total-cost` other than `increase` in action `{action}`"
            )));
        }

        if read.iter().any(|name| name.eq_ignore_ascii_case(changed)) {
            return Err(MiniplanError::Unsupported(format!(
                "action cost from `{changed}`, which action `{action}` changes"
            )));
        }
    }

    Ok(())
}

/// The function `head` applies, without its arguments.
pub(super) fn function_name(head: &FunctionHead) -> &str {
    match head {
        FunctionHead::Simple(fs) | FunctionHead::WithTerms(fs, _) => fs,
    }
}

/// Whether `head` is the `total-cost` function (with or without arguments), spelled in any
/// case as PDDL allows.
fn is_total_cost(head: &FunctionHead) -> bool {
    function_name(head).eq_ignore_ascii_case("total-cost")
}

/// `val` as a whole cost.
///
/// # Errors
///
/// Returns [`MiniplanError::Ground`] when `val` is fractional, negative, NaN or above
/// `u32::MAX`: such costs cannot be represented exactly, and rounding them would let the
/// search return non-optimal plans.
fn whole_cost(val: f64, action_name: &str) -> Result<u32, MiniplanError> {
    if val.fract() != 0.0 || !(0.0..=f64::from(u32::MAX)).contains(&val) {
        return Err(MiniplanError::Ground(format!(
            "action '{action_name}' has cost {val}; only whole costs from 0 to {} are supported",
            u32::MAX
        )));
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "`val` was checked to be a whole number within `u32`"
    )]
    Ok(val as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pddl::Parser;

    /// The cost of the only action of `domain`.
    fn single_action_cost(domain: &str) -> Result<ActionCost, MiniplanError> {
        let domain = Domain::from_str(domain).expect("domain should parse");
        let action = domain
            .structure()
            .iter()
            .find_map(|def| match def {
                StructureDef::Action(action) => Some(action),
                _ => None,
            })
            .expect("domain should have an action");

        ActionCost::of(action, 1)
    }

    /// An upper-case `TOTAL-COST`, which parses since pddl 0.3, is the action cost.
    #[test]
    fn total_cost_matches_in_any_case() {
        let domain = "(DEFINE (DOMAIN d) (:REQUIREMENTS :STRIPS :ACTION-COSTS)
            (:PREDICATES (DONE)) (:FUNCTIONS (TOTAL-COST))
            (:ACTION GO :PARAMETERS () :EFFECT (AND (DONE) (INCREASE (TOTAL-COST) 5))))";

        assert_eq!(
            single_action_cost(domain).expect("whole cost"),
            ActionCost::Constant(5)
        );
    }

    /// Fractional and out-of-range costs are rejected instead of rounded. (The parser
    /// already refuses negative literals.)
    #[test]
    fn non_whole_costs_are_rejected() {
        for cost in ["0.5", "1.4", "4294967296"] {
            let domain = format!(
                "(define (domain d) (:requirements :strips :action-costs)
                (:predicates (done)) (:functions (total-cost))
                (:action go :parameters () :effect (and (done) (increase (total-cost) {cost}))))"
            );

            let err = single_action_cost(&domain).expect_err(cost);
            assert!(
                matches!(&err, MiniplanError::Ground(msg) if msg.contains("action 'go'")),
                "{cost}: {err}"
            );
        }
    }
}
