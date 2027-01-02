//! Grounding of numeric conditions and effects.
//!
//! A ground comparison becomes an [`Atom`] whose predicate is its text, such as
//! `(>= (fuel t1) 3)`, so that formulas need no second kind of literal. Functions that no
//! action changes are replaced by their value from `:init`.

use std::cell::RefCell;

use indexmap::{IndexMap, IndexSet};
use pddl::{ActionDefinition, AssignOp, BinaryOp, ConditionalEffect, Domain, FluentComparison};
use pddl::{AtomicFormula, BinaryComparison, FunctionType, Literal, StructureDef};
use pddl::{FluentExpression, FunctionHead, GoalDescription, MultiOp};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::error::MiniplanError;
use crate::ground::action::combined_precondition;
use crate::ground::cost::{
    NumericValues, function_name, numeric_change, numeric_equality, primitive_effects,
};
use crate::ground::formula::{Atom, FactTable, Vocabulary, term_to_string};
use crate::ground::metric::{TOTAL_TIME, declares_total_time};
use crate::ground::types::Binding;
use crate::numeric::{Comparison, Expression, NumericEffect, compare};
use crate::task::{Fact, FactId};

/// Whether `predicate` is the text of a ground comparison instead of a declared predicate.
pub(super) fn is_comparison(predicate: &str) -> bool {
    predicate.starts_with('(')
}

/// The numeric side of a domain and problem, and what grounding has found of it so far.
pub(crate) struct Numerics {
    /// The values from `:init`.
    values: NumericValues,
    /// The number of arguments of every declared function whose values are numbers.
    arities: FxHashMap<String, usize>,
    /// Functions that some action changes.
    changing: FxHashSet<String>,
    /// Functions that a condition reads, directly or through the effects on another one.
    /// Effects on the others are left out, since nothing depends on them.
    read: FxHashSet<String>,
    /// The ground fluents and comparisons met so far.
    found: RefCell<Found>,
}

/// The ground fluents and comparisons of a task, in the order grounding met them.
#[derive(Default)]
struct Found {
    /// The fluents that can change.
    fluents: IndexSet<Atom>,
    /// The comparisons that read such a fluent, by their text.
    comparisons: IndexMap<String, (BinaryComparison, Expression, Expression)>,
}

impl Numerics {
    /// The numeric side of `domain`. `values` are those from `:init`, and `goal` is the goal
    /// of the problem. `total-cost` starts at 0 unless `values` has it.
    pub(super) fn new(domain: &Domain, mut values: NumericValues, goal: &GoalDescription) -> Self {
        let total_cost = ("total-cost".to_owned(), Vec::new());
        values.entry(total_cost).or_insert(0.0);

        let functions = domain.functions().values().iter();
        let functions = functions.filter(|function| *function.type_ref() == FunctionType::NUMBER);
        let functions = functions.map(|function| {
            let skeleton = function.value_ref();
            (skeleton.symbol().to_string(), skeleton.variables().len())
        });
        let (changing, read) = changing_and_read(domain, goal);

        Self {
            values,
            arities: functions.collect(),
            changing,
            read,
            found: RefCell::default(),
        }
    }

    /// The numeric side of `domain` for its metric `expression`: only effects on the functions
    /// of `expression` matter. Every action changes [`TOTAL_TIME`], which starts at 0, unless
    /// the domain declares a function of that name.
    pub(super) fn for_metric(
        domain: &Domain,
        mut values: NumericValues,
        expression: &FluentExpression,
    ) -> Self {
        if !declares_total_time(domain) {
            values.insert((TOTAL_TIME.to_owned(), Vec::new()), 0.0);
        }

        let mut numerics = Self::new(domain, values, &GoalDescription::And(Vec::new()));
        if !declares_total_time(domain) {
            numerics.changing.insert(TOTAL_TIME.to_owned());
        }

        for name in [TOTAL_TIME, "total-cost"] {
            numerics.arities.entry(name.to_owned()).or_insert(0);
        }

        numerics.read.clear();
        read_by_expression(expression, &mut numerics.read);

        numerics
    }

    /// Whether effects on `function` are grounded.
    pub(super) fn reads(&self, function: &str) -> bool {
        self.read.contains(function)
    }

    /// Whether `function` has an initial value for some arguments.
    pub(super) fn has_values(&self, function: &str) -> bool {
        self.values.keys().any(|(name, _)| name == function)
    }

    /// The index of the ground `fluent`, if grounding met it.
    pub(super) fn index_of(&self, fluent: &Atom) -> Option<usize> {
        self.found.borrow().fluents.get_index_of(fluent)
    }

    /// The initial values of the fluents met so far, NaN for those without one.
    pub(super) fn initial_values(&self) -> Vec<f64> {
        let found = self.found.borrow();
        let values = found.fluents.iter().map(|fluent| {
            // Adding 0 turns -0 into 0, so that equal states have equal bits.
            self.values.get(fluent).copied().unwrap_or(f64::NAN) + 0.0
        });

        values.collect()
    }

    /// Grounds `comparison` under `bindings`: its truth value if no action can change it,
    /// otherwise the atom that stands for it.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Numerics::expression`].
    pub(super) fn comparison(
        &self,
        comparison: &FluentComparison,
        bindings: &[Binding],
        vocab: &Vocabulary<'_>,
    ) -> Result<GroundComparison, MiniplanError> {
        let operator = *comparison.comparison();
        let left = self.expression(comparison.first(), bindings, vocab)?;
        let right = self.expression(comparison.second(), bindings, vocab)?;
        if let (Expression::Number(left), Expression::Number(right)) = (&left, &right) {
            return Ok(GroundComparison::Decided(compare(operator, *left, *right)));
        }

        let mut found = self.found.borrow_mut();
        let text = format!("({operator} {} {})", found.text(&left), found.text(&right));
        let parts = (operator, left, right);
        found.comparisons.entry(text.clone()).or_insert(parts);

        Ok(GroundComparison::Atom((text, Vec::new())))
    }

    /// Grounds `expression` under `bindings`. It is NaN if it is undefined in every state.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::Ground`] for a function that is not declared as numeric, a wrong number of
    /// arguments, an unbound variable or an unknown object.
    pub(super) fn expression(
        &self,
        expression: &FluentExpression,
        bindings: &[Binding],
        vocab: &Vocabulary<'_>,
    ) -> Result<Expression, MiniplanError> {
        let ground = |expression| self.expression(expression, bindings, vocab);
        let binary = |op: BinaryOp, a, b| {
            let (a, b) = (Box::new(a), Box::new(b));
            let result = match op {
                BinaryOp::Addition => Expression::Add(a, b),
                BinaryOp::Subtraction => Expression::Subtract(a, b),
                BinaryOp::Multiplication => Expression::Multiply(a, b),
                BinaryOp::Division => Expression::Divide(a, b),
            };

            result.folded()
        };

        Ok(match expression {
            FluentExpression::Number(number) => Expression::Number(**number),
            FluentExpression::Function(head) => {
                let fluent = self.fluent(head, bindings, vocab)?;
                if self.changing.contains(&fluent.0) {
                    let (index, _) = self.found.borrow_mut().fluents.insert_full(fluent);
                    Expression::Fluent(index)
                } else {
                    Expression::Number(self.values.get(&fluent).copied().unwrap_or(f64::NAN))
                }
            }
            FluentExpression::Negative(inner) => binary(
                BinaryOp::Subtraction,
                Expression::Number(0.0),
                ground(inner)?,
            ),
            FluentExpression::BinaryOp(op, a, b) => binary(*op, ground(a)?, ground(b)?),
            FluentExpression::MultiOp(op, first, rest) => {
                let op = match op {
                    MultiOp::Addition => BinaryOp::Addition,
                    MultiOp::Multiplication => BinaryOp::Multiplication,
                };
                let mut result = ground(first)?;
                for operand in rest {
                    result = binary(op, result, ground(operand)?);
                }

                result
            }
        })
    }

    /// The ground fluent that `head` names under `bindings`.
    ///
    /// # Errors
    ///
    /// As for [`Numerics::expression`].
    fn fluent(
        &self,
        head: &FunctionHead,
        bindings: &[Binding],
        vocab: &Vocabulary<'_>,
    ) -> Result<Atom, MiniplanError> {
        let terms = match head {
            FunctionHead::Simple(_) => &[],
            FunctionHead::WithTerms(_, terms) => terms.as_slice(),
        };
        let args = terms.iter().map(|term| term_to_string(term, bindings));
        let fluent = (function_name(head).to_owned(), args.collect());
        vocab.check_against(&self.arities, "numeric function", &fluent)?;

        Ok(fluent)
    }

    /// Grounds the numeric effects of `action` under `bindings`, without those nothing reads.
    ///
    /// Returns `None` if the action can never be applied: an effect is undefined in every
    /// state, or two effects on one fluent contradict each other. Only several `increase` and
    /// `decrease` effects go together.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::Unsupported`] for an effect that something reads inside a
    /// `when`, and the errors of [`Numerics::expression`] and
    /// [`Vocabulary::quantified_bindings`].
    pub(super) fn effects(
        &self,
        action: &ActionDefinition,
        bindings: &[Binding],
        vocab: &Vocabulary<'_>,
    ) -> Result<Option<Vec<NumericEffect>>, MiniplanError> {
        let mut effects = Some(IndexMap::new());
        for effect in action.effect().iter().flatten() {
            self.collect_effect(effect, bindings, vocab, &mut effects)?;
        }

        Ok(effects.map(|effects| {
            let effects = effects.into_iter();
            effects
                .map(|(fluent, (_, value))| NumericEffect { fluent, value })
                .collect()
        }))
    }

    /// Adds the effects of `effect` to `effects`, as `(whether it only adds, new value)` by
    /// fluent. Sets `effects` to `None` if the action can never be applied.
    ///
    /// # Errors
    ///
    /// As for [`Numerics::effects`].
    fn collect_effect(
        &self,
        effect: &ConditionalEffect,
        bindings: &[Binding],
        vocab: &Vocabulary<'_>,
        effects: &mut Option<IndexMap<usize, (bool, Expression)>>,
    ) -> Result<(), MiniplanError> {
        match effect {
            ConditionalEffect::Effect(effect) => {
                let Some((op, head, by)) = numeric_change(effect)
                    .filter(|(_, head, _)| self.read.contains(function_name(head)))
                else {
                    return Ok(());
                };

                let by = self.expression(&by, bindings, vocab)?;
                let fluent = self.fluent(&head, bindings, vocab)?;
                let fluent = self.found.borrow_mut().fluents.insert_full(fluent).0;
                *effects = effects.take().and_then(|mut effects| {
                    let old = effects.shift_remove(&fluent);
                    effects.insert(fluent, changed(&op, fluent, old, by)?);
                    Some(effects)
                });

                Ok(())
            }

            ConditionalEffect::Forall(forall) => {
                for inner in vocab.quantified_bindings(&forall.variables, bindings)? {
                    for nested in &forall.effects {
                        self.collect_effect(nested, &inner, vocab, effects)?;
                    }
                }

                Ok(())
            }
            ConditionalEffect::When(_) => {
                let mut changes = primitive_effects(effect)
                    .into_iter()
                    .filter_map(numeric_change);
                match changes.find(|(_, head, _)| self.read.contains(function_name(head))) {
                    Some((_, head, _)) => Err(MiniplanError::Unsupported(format!(
                        "change of the numeric fluent `{}` inside `when`",
                        function_name(&head)
                    ))),
                    None => Ok(()),
                }
            }
        }
    }

    /// Fails if one of `atoms`, the condition of a `when`, is a comparison that can be
    /// undefined. An action with such a condition is not applicable, which an effect that
    /// does not fire would hide.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::Unsupported`] naming the comparison.
    pub(super) fn reject_undefined(&self, atoms: &[Atom]) -> Result<(), MiniplanError> {
        let found = self.found.borrow();
        for (text, _) in atoms {
            if let Some((_, left, right)) = found.comparisons.get(text)
                && !(self.always_defined(&found, left) && self.always_defined(&found, right))
            {
                return Err(MiniplanError::Unsupported(format!(
                    "condition `{text}` of a `when`, which can be undefined"
                )));
            }
        }

        Ok(())
    }

    /// Whether `expression` has a value in every reachable state: each fluent starts with
    /// one, and keeps one because no effect can be undefined, and no divisor can be 0.
    fn always_defined(&self, found: &Found, expression: &Expression) -> bool {
        match expression {
            Expression::Number(number) => number.is_finite(),
            Expression::Fluent(fluent) => self.values.contains_key(&found.fluents[*fluent]),
            Expression::Add(a, b) | Expression::Subtract(a, b) | Expression::Multiply(a, b) => {
                self.always_defined(found, a) && self.always_defined(found, b)
            }
            Expression::Divide(a, b) => {
                matches!(**b, Expression::Number(b) if b != 0.0) && self.always_defined(found, a)
            }
        }
    }

    /// The fluents with their initial values, and the comparisons that `table` has a fact
    /// for.
    pub(super) fn into_parts(self, table: &FactTable) -> (Vec<Fact>, Vec<f64>, Vec<Comparison>) {
        let values = self.initial_values();
        let found = self.found.into_inner();

        let comparisons = found.comparisons.into_iter();
        let comparisons = comparisons.filter_map(|(text, (operator, left, right))| {
            Some(Comparison {
                fact: comparison_fact(table, text)?,
                operator,
                left,
                right,
            })
        });
        let comparisons = comparisons.collect();

        let fluents = found.fluents.into_iter();
        let fluents = fluents.map(|(predicate, args)| Fact { predicate, args });
        (fluents.collect(), values, comparisons)
    }
}

/// A grounded comparison.
pub(super) enum GroundComparison {
    /// It has this truth value in every state.
    Decided(bool),
    /// It depends on the state, and this atom stands for it.
    Atom(Atom),
}

impl Found {
    /// `expression` in PDDL syntax.
    fn text(&self, expression: &Expression) -> String {
        let binary = |op, a, b| format!("({op} {} {})", self.text(a), self.text(b));

        match expression {
            Expression::Number(number) => number.to_string(),
            Expression::Fluent(fluent) => {
                let (function, args) = &self.fluents[*fluent];
                let words = std::iter::once(function).chain(args).map(String::as_str);
                format!("({})", words.collect::<Vec<_>>().join(" "))
            }
            Expression::Add(a, b) => binary('+', a, b),
            Expression::Subtract(a, b) => binary('-', a, b),
            Expression::Multiply(a, b) => binary('*', a, b),
            Expression::Divide(a, b) => binary('/', a, b),
        }
    }
}

/// The fact of `table` that stands for the comparison `text`.
fn comparison_fact(table: &FactTable, text: String) -> Option<FactId> {
    let fact = Fact {
        predicate: text,
        args: Vec::new(),
    };

    table.index.get(&fact).copied()
}

/// The value of `fluent` after `op` with the operand `by`, as `(whether it only adds, value)`.
///
/// `old` is the result of the effects of the same action on the same fluent so far. Returns
/// `None` if the new one contradicts them or is undefined in every state.
fn changed(
    op: &AssignOp,
    fluent: usize,
    old: Option<(bool, Expression)>,
    by: Expression,
) -> Option<(bool, Expression)> {
    let adds = matches!(op, AssignOp::Increase | AssignOp::Decrease);
    let before = match old {
        None => Expression::Fluent(fluent),
        Some((true, value)) if adds => value,
        Some(_) => return None,
    };
    if matches!(by, Expression::Number(number) if !number.is_finite()) {
        return None;
    }

    let (before, by) = (Box::new(before), Box::new(by));
    let value = match op {
        AssignOp::Assign => *by,
        AssignOp::ScaleUp => Expression::Multiply(before, by),
        AssignOp::ScaleDown => Expression::Divide(before, by),
        AssignOp::Increase => Expression::Add(before, by),
        AssignOp::Decrease => Expression::Subtract(before, by),
    };

    Some((adds, value))
}

/// The functions that some action of `domain` changes, and those that a condition or `goal`
/// reads, directly or through the effects on another one that is read.
fn changing_and_read(
    domain: &Domain,
    goal: &GoalDescription,
) -> (FxHashSet<String>, FxHashSet<String>) {
    let mut read = FxHashSet::default();
    read_by_condition(goal, &mut read);
    let mut effects = Vec::new();
    for definition in domain.structure().iter() {
        match definition {
            StructureDef::Action(action) => {
                read_by_condition(&combined_precondition(action), &mut read);
                for effect in action.effect().iter().flatten() {
                    read_by_effect(effect, &mut read);
                    let changes = primitive_effects(effect).into_iter();
                    effects.extend(changes.filter_map(numeric_change));
                }
            }
            StructureDef::Derived(rule) => read_by_condition(rule.expression(), &mut read),
            _ => {}
        }
    }

    let changing = effects.iter();
    let changing = changing
        .map(|(_, head, _)| function_name(head).to_owned())
        .collect();

    let mut before = None;
    while before != Some(read.len()) {
        before = Some(read.len());
        for (_, head, by) in &effects {
            if read.contains(function_name(head)) {
                read_by_expression(by, &mut read);
            }
        }
    }

    (changing, read)
}

/// Adds the functions that the `when` conditions of `effect` read to `read`.
fn read_by_effect(effect: &ConditionalEffect, read: &mut FxHashSet<String>) {
    match effect {
        ConditionalEffect::Effect(_) => {}
        ConditionalEffect::Forall(forall) => {
            for effect in &forall.effects {
                read_by_effect(effect, read);
            }
        }
        ConditionalEffect::When(when) => read_by_condition(&when.condition, read),
    }
}

/// Adds the functions that the comparisons of `condition` read to `read`.
fn read_by_condition(condition: &GoalDescription, read: &mut FxHashSet<String>) {
    match condition {
        GoalDescription::AtomicFormula(atom)
        | GoalDescription::Literal(
            Literal::AtomicFormula(atom) | Literal::NotAtomicFormula(atom),
        ) => {
            if let AtomicFormula::Equality(equality) = atom
                && let Some(comparison) = numeric_equality(equality)
            {
                read_by_condition(&GoalDescription::FluentComparison(comparison), read);
            }
        }
        GoalDescription::And(all) | GoalDescription::Or(all) => {
            for condition in all {
                read_by_condition(condition, read);
            }
        }
        GoalDescription::Not(inner)
        | GoalDescription::Exists(_, inner)
        | GoalDescription::ForAll(_, inner) => read_by_condition(inner, read),
        GoalDescription::Imply(premise, conclusion) => {
            read_by_condition(premise, read);
            read_by_condition(conclusion, read);
        }
        GoalDescription::FluentComparison(comparison) => {
            read_by_expression(comparison.first(), read);
            read_by_expression(comparison.second(), read);
        }
    }
}

/// Adds the functions in `expression` to `read`.
pub(super) fn read_by_expression(expression: &FluentExpression, read: &mut FxHashSet<String>) {
    match expression {
        FluentExpression::Number(_) => {}
        FluentExpression::Function(head) => {
            read.insert(function_name(head).to_owned());
        }
        FluentExpression::Negative(inner) => read_by_expression(inner, read),
        FluentExpression::BinaryOp(_, a, b) => {
            read_by_expression(a, read);
            read_by_expression(b, read);
        }
        FluentExpression::MultiOp(_, first, rest) => {
            read_by_expression(first, read);
            for operand in rest {
                read_by_expression(operand, read);
            }
        }
    }
}
