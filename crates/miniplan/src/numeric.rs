//! Grounded arithmetic: numeric expressions, comparisons and effects.
//!
//! A [`State`](crate::task::State) holds one value per numeric fluent, NaN for a fluent
//! without a value. An expression that reads such a fluent, divides by zero or overflows is
//! undefined. No comparison holds for an undefined expression, and an operator whose effect
//! is undefined is not applicable.

use std::collections::BTreeMap;

use pddl::BinaryComparison;

use crate::task::FactId;

/// Relative difference below which two numbers count as equal. The plan validator uses the
/// same one.
pub(crate) const TOLERANCE: f64 = 1e-12;

/// An arithmetic expression over the numeric fluents of a task.
#[derive(Debug, Clone, PartialEq)]
pub enum Expression {
    /// A constant. NaN if the expression is undefined in every state.
    Number(f64),
    /// The value of a fluent, as index into [`Task::fluents`](crate::task::Task::fluents).
    Fluent(usize),
    /// The sum of two expressions.
    Add(Box<Expression>, Box<Expression>),
    /// The first expression minus the second.
    Subtract(Box<Expression>, Box<Expression>),
    /// The product of two expressions.
    Multiply(Box<Expression>, Box<Expression>),
    /// The first expression divided by the second.
    Divide(Box<Expression>, Box<Expression>),
}

impl Expression {
    /// The value under `values`, one per fluent. Not finite if it is undefined.
    ///
    /// # Panics
    ///
    /// Panics if `values` is too short for a fluent of the expression.
    #[must_use]
    pub fn evaluate(&self, values: &[f64]) -> f64 {
        match self {
            Self::Number(number) => *number,
            Self::Fluent(fluent) => values[*fluent],
            Self::Add(a, b) => a.evaluate(values) + b.evaluate(values),
            Self::Subtract(a, b) => a.evaluate(values) - b.evaluate(values),
            Self::Multiply(a, b) => a.evaluate(values) * b.evaluate(values),
            Self::Divide(a, b) => a.evaluate(values) / b.evaluate(values),
        }
    }

    /// This expression as a number if it reads no fluent, otherwise unchanged.
    pub(crate) fn folded(self) -> Self {
        match &self {
            Self::Number(_) | Self::Fluent(_) => self,
            Self::Add(a, b) | Self::Subtract(a, b) | Self::Multiply(a, b) | Self::Divide(a, b) => {
                match (&**a, &**b) {
                    (Self::Number(_), Self::Number(_)) => {
                        let value = self.evaluate(&[]);
                        Self::Number(if value.is_finite() { value } else { f64::NAN })
                    }
                    _ => self,
                }
            }
        }
    }

    /// This expression as a linear function, or `None` if it is none or is undefined.
    pub(crate) fn linear(&self) -> Option<Linear> {
        Some(match self {
            Self::Number(number) => Linear {
                constant: number.is_finite().then_some(*number)?,
                factors: BTreeMap::new(),
            },
            Self::Fluent(fluent) => Linear {
                constant: 0.0,
                factors: BTreeMap::from([(*fluent, 1.0)]),
            },
            Self::Add(a, b) => a.linear()?.combine(&b.linear()?, 1.0, 1.0),
            Self::Subtract(a, b) => a.linear()?.combine(&b.linear()?, 1.0, -1.0),
            Self::Multiply(a, b) => {
                let (a, b) = (a.linear()?, b.linear()?);
                if a.is_constant() {
                    let by = a.constant;
                    b.combine(&a, by, 0.0)
                } else if b.is_constant() {
                    let by = b.constant;
                    a.combine(&b, by, 0.0)
                } else {
                    return None;
                }
            }
            Self::Divide(a, b) => {
                let divisor = b.linear()?;
                if !divisor.is_constant() || divisor.constant == 0.0 {
                    return None;
                }

                a.linear()?.combine(&divisor, 1.0 / divisor.constant, 0.0)
            }
        })
    }
}

/// A linear function of the fluents.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Linear {
    /// The value if all fluents are 0.
    constant: f64,
    /// The factor of each fluent that occurs, by fluent index. It is 0 for one that cancels
    /// out, since the function is still undefined while that fluent has no value.
    factors: BTreeMap<usize, f64>,
}

impl Linear {
    /// Whether the value is the same wherever it is defined.
    fn is_constant(&self) -> bool {
        self.factors.values().all(|factor| *factor == 0.0)
    }

    /// `a * self + b * other`.
    fn combine(mut self, other: &Self, a: f64, b: f64) -> Self {
        self.constant = a * self.constant + b * other.constant;
        for factor in self.factors.values_mut() {
            *factor *= a;
        }

        for (&fluent, factor) in &other.factors {
            *self.factors.entry(fluent).or_default() += b * factor;
        }

        self
    }
}

/// What one operator does to the difference between the sides of a [`Comparison`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Change {
    /// Every application adds this number, which can be 0.
    By(f64),
    /// The change depends on the state.
    Unknown,
}

/// A comparison of two expressions, whose truth value is a fact of the task.
///
/// No operator adds or deletes that fact. [`Task::derive`](crate::task::Task::derive)
/// computes it. A condition never needs it to be false: the grounder turns
/// `(not (< a b))` into `(>= a b)`, because neither holds if a side is undefined.
#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    /// The fact that holds if and only if the comparison does.
    pub fact: FactId,
    /// How the sides are compared.
    pub operator: BinaryComparison,
    /// The left side.
    pub left: Expression,
    /// The right side.
    pub right: Expression,
}

impl Comparison {
    /// Whether the comparison holds under `values`, one per fluent.
    ///
    /// # Panics
    ///
    /// Panics if `values` is too short for a fluent of the comparison.
    #[must_use]
    pub fn holds(&self, values: &[f64]) -> bool {
        let (left, right) = (self.left.evaluate(values), self.right.evaluate(values));

        compare(self.operator, left, right)
    }

    /// The left side minus the right side under `values`.
    pub(crate) fn difference(&self, values: &[f64]) -> f64 {
        self.left.evaluate(values) - self.right.evaluate(values)
    }

    /// How an operator with `effects` changes [`Comparison::difference`].
    pub(crate) fn change(&self, effects: &[NumericEffect]) -> Change {
        self.linear_change(effects)
            .map_or(Change::Unknown, Change::By)
    }

    /// The constant number that `effects` add to the difference, or `None` if there is none.
    fn linear_change(&self, effects: &[NumericEffect]) -> Option<f64> {
        let difference = self
            .left
            .linear()?
            .combine(&self.right.linear()?, 1.0, -1.0);
        let mut change = 0.0;
        for effect in effects {
            let Some(factor) = difference.factors.get(&effect.fluent) else {
                continue;
            };

            let unchanged = Expression::Fluent(effect.fluent).linear()?;
            let added = effect.value.linear()?.combine(&unchanged, 1.0, -1.0);
            if !added.is_constant() {
                return None;
            }

            change += factor * added.constant;
        }

        Some(change)
    }
}

/// Whether `left` and `right` compare as `operator` says. Never holds if one is not finite.
pub(crate) fn compare(operator: BinaryComparison, left: f64, right: f64) -> bool {
    if !left.is_finite() || !right.is_finite() {
        return false;
    }

    let equal = (left - right).abs() <= TOLERANCE * left.abs().max(right.abs()).max(1.0);
    match operator {
        BinaryComparison::Equal => equal,
        BinaryComparison::GreaterThan => !equal && left > right,
        BinaryComparison::LessThan => !equal && left < right,
        BinaryComparison::GreaterOrEqual => equal || left > right,
        BinaryComparison::LessThanOrEqual => equal || left < right,
    }
}

/// A change of one fluent by an operator.
#[derive(Debug, Clone, PartialEq)]
pub struct NumericEffect {
    /// The fluent, as index into [`Task::fluents`](crate::task::Task::fluents).
    pub fluent: usize,
    /// Its new value, computed in the state before the operator. `(increase (f) 2)` is the
    /// sum of `(f)` and 2.
    pub value: Expression,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sum of fluent `fluent` and `number`.
    fn plus(fluent: usize, number: f64) -> Expression {
        let (a, b) = (Expression::Fluent(fluent), Expression::Number(number));

        Expression::Add(Box::new(a), Box::new(b))
    }

    /// Exactly one of `<`, `=` and `>` holds for two numbers, and none if one is undefined.
    #[test]
    fn comparisons_are_exclusive() {
        use BinaryComparison::{Equal, GreaterOrEqual, GreaterThan, LessThan, LessThanOrEqual};

        let holding = |a, b| {
            let all = [
                LessThan,
                LessThanOrEqual,
                Equal,
                GreaterOrEqual,
                GreaterThan,
            ];
            all.map(|operator| compare(operator, a, b))
        };
        assert_eq!(holding(1.0, 2.0), [true, true, false, false, false]);
        assert_eq!(holding(0.1 + 0.2, 0.3), [false, true, true, true, false]);
        assert_eq!(holding(2.0, 1.0), [false, false, false, true, true]);
        assert_eq!(holding(f64::NAN, 1.0), [false; 5]);
        assert_eq!(holding(f64::INFINITY, 1.0), [false; 5]);
    }

    /// Constant changes are added up over both sides; others are unknown.
    #[test]
    fn changes_of_a_difference() {
        let comparison = Comparison {
            fact: FactId(0),
            operator: BinaryComparison::GreaterOrEqual,
            left: plus(0, 1.0),
            right: Expression::Multiply(
                Box::new(Expression::Number(2.0)),
                Box::new(Expression::Fluent(1)),
            ),
        };
        let effect = |fluent, value| NumericEffect { fluent, value };

        let both = [effect(0, plus(0, 3.0)), effect(1, plus(1, 1.0))];
        assert_eq!(comparison.change(&both), Change::By(1.0));
        assert_eq!(
            comparison.change(&[effect(2, plus(0, 3.0))]),
            Change::By(0.0)
        );
        let assigned = [effect(0, Expression::Number(3.0))];
        assert_eq!(comparison.change(&assigned), Change::Unknown);
    }
}
