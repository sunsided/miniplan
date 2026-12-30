//! Variable names and constraint syntax, shared by the formula and the derivation.

use std::fmt::Write;

/// The two points in time that the formula talks about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Time {
    /// Before the step.
    Before,
    /// After the step.
    After,
}

impl Time {
    /// Both points in time.
    pub(super) const BOTH: [Self; 2] = [Self::Before, Self::After];

    /// The ending of all variable names for this point in time.
    fn suffix(self) -> &'static str {
        match self {
            Self::Before => "",
            Self::After => "^",
        }
    }

    /// The variable for a fact.
    pub(super) fn fact(self, fact: usize) -> String {
        format!("x{fact}{}", self.suffix())
    }

    /// The variable for the binary digit `digit` of the cost.
    pub(super) fn cost_digit(self, digit: u32) -> String {
        format!("c{digit}{}", self.suffix())
    }

    /// The variable for "the cost is at least `cost`".
    pub(super) fn cost_at_least(self, cost: u64) -> String {
        format!("g{cost}{}", self.suffix())
    }

    /// The variable for "at most `count` facts hold".
    pub(super) fn at_most(self, count: usize) -> String {
        format!("n{count}{}", self.suffix())
    }

    /// The variable for "`fact` holds only at the cost `level` or above".
    pub(super) fn affordable(self, fact: usize, level: u64) -> String {
        format!("r{fact}_{level}{}", self.suffix())
    }

    /// The variable for membership in closed region `number`.
    pub(super) fn closed(self, number: usize) -> String {
        format!("p{number}{}", self.suffix())
    }

    /// The variable for membership in barrier `number`.
    pub(super) fn barrier(self, number: usize) -> String {
        format!("b{number}{}", self.suffix())
    }

    /// The variable for the invariant.
    pub(super) fn invariant(self) -> String {
        format!("inv{}", self.suffix())
    }
}

/// The variable for "the step adds `cost` to the cost".
pub(super) fn step_cost(cost: u32) -> String {
    format!("w{cost}")
}

/// The variable for "the initial state violates the invariant".
pub(super) const INIT_FAILS: &str = "init";

/// The variable for "a goal state has the invariant".
pub(super) const GOAL_FAILS: &str = "goal";

/// The variable for "a step leaves the invariant".
pub(super) const STEP_FAILS: &str = "step";

/// The literal that is true if and only if `literal` is false.
pub(super) fn not(literal: &str) -> String {
    match literal.strip_prefix('~') {
        Some(variable) => variable.to_owned(),
        None => format!("~{literal}"),
    }
}

/// `literal` as it is if `positive`, and its negation otherwise.
pub(super) fn signed(literal: &str, positive: bool) -> String {
    if positive {
        literal.to_owned()
    } else {
        not(literal)
    }
}

/// The digits of a cost below the bound.
#[derive(Debug, Clone, Copy)]
pub(super) struct CostDigits {
    /// The number of binary digits.
    count: u32,
}

impl CostDigits {
    /// As many digits as the largest cost below `bound` needs.
    pub(super) fn below(bound: u64) -> Self {
        let largest = bound.saturating_sub(1);

        Self {
            count: u64::BITS - largest.leading_zeros(),
        }
    }

    /// The largest number with this many digits.
    pub(super) fn max(self) -> u128 {
        (1 << self.count) - 1
    }

    /// The weighted digits at `time`. If `complement`, they sum up to [`CostDigits::max`]
    /// minus the cost instead of the cost.
    pub(super) fn terms(self, time: Time, complement: bool) -> impl Iterator<Item = Term> {
        (0..self.count).map(move |digit| (1 << digit, signed(&time.cost_digit(digit), !complement)))
    }
}

/// A literal with its coefficient.
pub(super) type Term = (u128, String);

/// The `literals`, each with the coefficient 1.
pub(super) fn units(literals: impl IntoIterator<Item = String>) -> impl Iterator<Item = Term> {
    literals.into_iter().map(|literal| (1, literal))
}

/// Appends "the sum of `terms` is at least `degree`" to `out`.
pub(super) fn at_least(out: &mut String, terms: impl IntoIterator<Item = Term>, degree: u128) {
    for (coefficient, literal) in terms {
        write!(out, "{coefficient} {literal} ").expect("a string takes all text");
    }

    writeln!(out, ">= {degree} ;").expect("a string takes all text");
}

/// Appends "if `variable` is true, then the sum of `terms` is at least `degree`" to `out`.
///
/// `VeriPB` has shorthands for this and for [`define`], but its release 3.0.2 does not accept
/// them in formulas.
pub(super) fn implies(
    out: &mut String,
    variable: &str,
    terms: impl IntoIterator<Item = Term>,
    degree: u128,
) {
    let escape = (degree, not(variable));
    at_least(out, [escape].into_iter().chain(terms), degree);
}

/// [`implies`] for "all of `literals` are true".
pub(super) fn implies_all(
    out: &mut String,
    variable: &str,
    literals: impl IntoIterator<Item = String>,
) {
    let terms: Vec<Term> = units(literals).collect();
    let degree = terms.len() as u128;
    implies(out, variable, terms, degree);
}

/// Appends "`variable` is true if and only if the sum of `terms` is at least `degree`" to
/// `out`, one line per direction, with the labels [`only_if`] and [`if_`].
///
/// # Panics
///
/// Panics if `degree` is more than one above the sum of the coefficients. No assignment
/// reaches such a degree, so it is a mistake in the caller.
pub(super) fn define(
    out: &mut String,
    variable: &str,
    terms: impl IntoIterator<Item = Term>,
    degree: u128,
) {
    let terms: Vec<Term> = terms.into_iter().collect();
    let total: u128 = terms.iter().map(|(coefficient, _)| coefficient).sum();
    // The sum is below `degree` if the negated literals weigh at least this much.
    let failing = (total + 1)
        .checked_sub(degree)
        .expect("the terms can reach the degree, or miss it by one");
    let negated: Vec<Term> = terms
        .iter()
        .map(|(c, literal)| (*c, not(literal)))
        .collect();

    write!(out, "{} ", only_if(variable)).expect("a string takes all text");
    implies(out, variable, terms, degree);
    write!(out, "{} ", if_(variable)).expect("a string takes all text");
    implies(out, &not(variable), negated, failing);
}

/// [`define`] for "all of `literals` are true".
pub(super) fn define_all(
    out: &mut String,
    variable: &str,
    literals: impl IntoIterator<Item = String>,
) {
    let terms: Vec<Term> = units(literals).collect();
    let degree = terms.len() as u128;
    define(out, variable, terms, degree);
}

/// The label for "`variable` is true only if its definition holds".
pub(super) fn only_if(variable: &str) -> String {
    format!("@{variable}f")
}

/// The label for "`variable` is true if its definition holds".
pub(super) fn if_(variable: &str) -> String {
    format!("@{variable}b")
}

/// The label of the constraint "`fact` only becomes true if an effect adds it", or of "only
/// becomes false if an effect deletes it" without `becomes_true`.
pub(super) fn frame(fact: usize, becomes_true: bool) -> String {
    let kind = if becomes_true { "add" } else { "del" };
    format!("@{kind}{fact}")
}

/// The label of constraint `number` of operator `op`. Number 0 holds the precondition and
/// the cost.
pub(super) fn operator_label(op: usize, number: usize) -> String {
    format!("@o{op}_{number}")
}

/// The label of "the step is one operator at most".
pub(super) const ONE_OPERATOR: &str = "@one";

/// The label of "a step that leaves the invariant is one operator at least".
pub(super) const SOME_OPERATOR: &str = "@some";
