//! Operator costs from the problem's `:metric`.
//!
//! The metric must grow by a fixed amount with every application of an operator. That amount
//! is the operator's cost, so the cheapest plan is the one with the lowest metric. Search
//! needs whole costs, so fractions are scaled up; see [`whole_costs`].

use pddl::{ActionDefinition, BinaryComparison, Domain, FluentExpression, FunctionHead};
use pddl::{FunctionSymbol, MetricFluentExpression, Optimization, Problem, Term};

use crate::error::MiniplanError;
use crate::ground::cost::{NumericValues, function_name, numeric_change, primitive_effects};
use crate::ground::formula::{Atom, Vocabulary};
use crate::ground::numeric::{Numerics, read_by_expression};
use crate::ground::types::Binding;
use crate::numeric::{Change, Comparison, Expression, NumericEffect, TOLERANCE};
use crate::task::{FactId, Metric, Operator};

/// The name of the plan's duration in a metric. Actions without a duration take one step each,
/// so it is the number of steps, as in the plan validator.
pub(super) const TOTAL_TIME: &str = "total-time";

/// The most decimal places a cost can have, as a power of 10.
const MAX_UNITS: u32 = 1_000_000;

/// What the plans of a problem are measured by.
pub(super) struct PlanMetric {
    /// Grounds the effects on the functions of the metric.
    numerics: Numerics,
    /// The metric minus 0. Only its change matters.
    difference: Comparison,
    /// The metric in the initial state.
    initial: f64,
    /// The index of `(total-time)`, if the metric uses it as the number of steps.
    total_time: Option<usize>,
    /// Whether the problem has no `:metric`. Then an action costs what it adds to
    /// `total-cost`, or 1 if it does not mention it.
    implied: bool,
}

impl PlanMetric {
    /// The metric of `problem`. `values` are those from `:init`.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::Unsupported`] for a `maximize` or `is-violated` metric, and
    /// [`MiniplanError::Ground`] for an undeclared function or one without an initial value.
    pub(super) fn new(
        domain: &Domain,
        problem: &Problem,
        values: NumericValues,
        vocab: &Vocabulary<'_>,
    ) -> Result<Self, MiniplanError> {
        let metric = problem.metric_spec();
        let expression = match metric {
            None => function("total-cost", &[]),
            Some(metric) if matches!(metric.optimization(), Optimization::Minimize) => {
                fluent_expression(metric.expression())?
            }
            Some(_) => return Err(MiniplanError::Unsupported("`maximize` metric".into())),
        };

        let numerics = Numerics::for_metric(domain, values, &expression);
        let metric_value = numerics.expression(&expression, &[], vocab)?;
        let initial = metric_value.evaluate(&numerics.initial_values());
        if !initial.is_finite() {
            return Err(MiniplanError::Ground(
                "a function of the `:metric` has no value in `:init`".into(),
            ));
        }

        let total_time: Atom = (TOTAL_TIME.to_owned(), Vec::new());
        Ok(Self {
            total_time: numerics
                .index_of(&total_time)
                .filter(|_| !declares_total_time(domain)),
            numerics,
            difference: Comparison {
                fact: FactId::default(),
                operator: BinaryComparison::Equal,
                left: metric_value,
                right: Expression::Number(0.0),
            },
            initial: if metric.is_some() { initial } else { 0.0 },
            implied: metric.is_none(),
        })
    }

    /// The cost of `action` under `bindings`, or `None` if an effect on the metric is
    /// undefined, so that the action can never be applied.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::Unsupported`] if the cost depends on the state or is negative,
    /// [`MiniplanError::Ground`] if it reads a function that has no value for any arguments,
    /// which is more likely a mistake than intended, and the errors of [`Numerics::effects`].
    pub(super) fn cost(
        &self,
        action: &ActionDefinition,
        bindings: &[Binding],
        vocab: &Vocabulary<'_>,
    ) -> Result<Option<f64>, MiniplanError> {
        let Some(mut effects) = self.numerics.effects(action, bindings, vocab)? else {
            self.reject_missing_values(action)?;
            return Ok(None);
        };
        if self.implied && effects.is_empty() {
            return Ok(Some(1.0));
        }

        effects.extend(self.total_time.map(|fluent| NumericEffect {
            fluent,
            value: Expression::Add(
                Box::new(Expression::Fluent(fluent)),
                Box::new(Expression::Number(1.0)),
            ),
        }));

        let problem = match self.difference.change(&effects) {
            Change::By(cost) if cost >= 0.0 => return Ok(Some(cost)),
            Change::By(_) => "lowers the plan cost",
            Change::Unknown => "changes the plan cost by an amount that depends on the state",
        };
        Err(MiniplanError::Unsupported(format!(
            "action `{}`, which {problem}",
            **action.symbol()
        )))
    }

    /// Fails if an effect of `action` on the metric reads a function that `:init` gives no
    /// value for any arguments.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::Ground`] naming the function.
    fn reject_missing_values(&self, action: &ActionDefinition) -> Result<(), MiniplanError> {
        let effects = action.effect().iter().flatten().flat_map(primitive_effects);
        for (_, head, by) in effects.filter_map(numeric_change) {
            let mut read = rustc_hash::FxHashSet::default();
            read_by_expression(&by, &mut read);
            if let Some(name) = read.iter().find(|name| !self.numerics.has_values(name))
                && self.numerics.reads(function_name(&head))
            {
                return Err(MiniplanError::Ground(format!(
                    "cost `({name} ...)` of action '{}' has no value in :init",
                    **action.symbol()
                )));
            }
        }

        Ok(())
    }

    /// Gives `operators` their `costs`, as whole numbers, and says how to read their sum.
    ///
    /// # Errors
    ///
    /// Returns the error of [`whole_costs`].
    pub(super) fn set_costs(
        &self,
        operators: &mut [Operator],
        costs: &[f64],
    ) -> Result<Metric, MiniplanError> {
        let (units, costs) = whole_costs(costs)?;
        for (operator, cost) in operators.iter_mut().zip(costs) {
            operator.cost = cost;
        }

        Ok(Metric {
            initial: self.initial,
            units,
        })
    }
}

/// Multiplies `costs` with the smallest power of 10 that makes them whole, and returns it with
/// the products.
///
/// # Errors
///
/// Returns [`MiniplanError::Ground`] if a cost has too many decimal places or is too large.
/// Rounding it would let the search return plans that are not optimal.
fn whole_costs(costs: &[f64]) -> Result<(u32, Vec<u32>), MiniplanError> {
    let mut units = 1;
    loop {
        let whole: Result<Vec<u32>, f64> = costs.iter().map(|&cost| whole(cost, units)).collect();
        match whole {
            Ok(costs) => return Ok((units, costs)),
            Err(_) if units < MAX_UNITS => units *= 10,
            Err(cost) => {
                return Err(MiniplanError::Ground(format!(
                    "an action costs {cost}; costs can have up to 6 decimal places and, without \
                     the decimal point, be at most {}",
                    u32::MAX
                )));
            }
        }
    }
}

/// `cost` times `units`, if that is a whole number in `u32`.
///
/// # Errors
///
/// Returns `cost` if it is not.
fn whole(cost: f64, units: u32) -> Result<u32, f64> {
    let scaled = cost * f64::from(units);
    let rounded = scaled.round();
    let is_whole = (scaled - rounded).abs() <= TOLERANCE * scaled.max(1.0);
    if !is_whole || !(0.0..=f64::from(u32::MAX)).contains(&rounded) {
        return Err(cost);
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "`rounded` was checked to be a whole number within `u32`"
    )]
    Ok(rounded as u32)
}

/// Whether `domain` declares a function called [`TOTAL_TIME`]. The metric then reads that
/// function instead of the number of steps.
pub(super) fn declares_total_time(domain: &Domain) -> bool {
    let mut functions = domain.functions().values().iter();
    functions.any(|function| {
        let name = function.value_ref().symbol().to_string();
        name.eq_ignore_ascii_case(TOTAL_TIME)
    })
}

/// The function `name` applied to `args`.
fn function(name: &str, args: &[pddl::Name]) -> FluentExpression {
    let symbol = FunctionSymbol::new(pddl::Name::new(name.to_owned()));
    let terms = args.iter().cloned().map(Term::Name).collect();

    FluentExpression::Function(FunctionHead::WithTerms(symbol, terms))
}

/// `metric` as an ordinary numeric expression, with [`TOTAL_TIME`] as a function.
///
/// # Errors
///
/// Returns [`MiniplanError::Unsupported`] for the number of violations of a preference.
fn fluent_expression(metric: &MetricFluentExpression) -> Result<FluentExpression, MiniplanError> {
    let boxed = |metric| Ok::<_, MiniplanError>(Box::new(fluent_expression(metric)?));

    Ok(match metric {
        MetricFluentExpression::BinaryOp(op, a, b) => {
            FluentExpression::BinaryOp(*op, boxed(a)?, boxed(b)?)
        }
        MetricFluentExpression::MultiOp(op, first, rest) => {
            let rest = rest
                .iter()
                .map(fluent_expression)
                .collect::<Result<_, _>>()?;
            FluentExpression::MultiOp(*op, boxed(first)?, rest)
        }
        MetricFluentExpression::Negative(inner) => FluentExpression::Negative(boxed(inner)?),
        MetricFluentExpression::Number(number) => FluentExpression::Number(*number),
        MetricFluentExpression::Function(name, args) => function(name, args),
        MetricFluentExpression::TotalTime => function(TOTAL_TIME, &[]),
        MetricFluentExpression::IsViolated(_) => {
            return Err(MiniplanError::Unsupported(
                "`is-violated` in the metric".into(),
            ));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Costs are scaled by the smallest power of 10 that makes all of them whole.
    #[test]
    fn fractions_are_scaled() {
        assert_eq!(whole_costs(&[3.0, 0.0]).expect("whole"), (1, vec![3, 0]));
        let scaled = whole_costs(&[1033.7, 0.25, 2.0]).expect("few decimals");
        assert_eq!(scaled, (100, vec![103_370, 25, 200]));
        assert!(whole_costs(&[1.0 / 3.0]).is_err());
        assert!(whole_costs(&[1e10]).is_err());
        assert!(whole_costs(&[1e6, 1e-6]).is_err());
    }
}
