//! Goal formulas to disjunctive normal form, and literal sets to fact bitsets.
//!
//! [`walk_goal_description`] expands `forall` and `exists` over the typed
//! objects of the [`Vocabulary`] and checks every atom against it, so an atom
//! with an undeclared predicate, a wrong arity, an unbound variable or an
//! unknown object is an error instead of being dropped.

use pddl::{AtomicFormula, FunctionTerm, GoalDescription, Literal, PredicateAtomicFormula, Term};
use pddl::{BinaryComparison, EqualityAtomicFormula, FluentComparison, Typed, Variable};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::error::MiniplanError;
use crate::ground::cost::numeric_equality;
use crate::ground::numeric::{GroundComparison, Numerics};
use crate::ground::statics::Statics;
use crate::ground::types::{Binding, typed_params, visit_bindings};
use crate::limits::SetupLimits;
use crate::task::{Fact, FactId, Object, State, TypeHierarchy};

/// A grounded atom as `(predicate name, argument names)`.
pub(crate) type Atom = (String, Vec<String>);

/// The most conjunctions that multiplying two disjunctions may produce.
///
/// `(forall (?x) (or (p ?x) (q ?x)))` doubles their number with every object, so without a
/// limit a small file uses up all memory.
const MAX_ALTERNATIVES: usize = 1 << 16;

/// One conjunction of a formula in disjunctive normal form.
///
/// A goal or precondition is a `Vec<LiteralSet>`: a disjunction of these
/// conjunctions. An empty vector is unsatisfiable (`false`), a set with both
/// lists empty is trivially true.
#[derive(Debug, Clone, Default)]
pub(crate) struct LiteralSet {
    /// Atoms that must hold.
    pub pos: Vec<Atom>,
    /// Atoms that must not hold.
    pub neg: Vec<Atom>,
}

/// What a grounded atom may name: the declared predicates with their arities,
/// and the objects, whose types also drive quantifier expansion.
pub(crate) struct Vocabulary<'a> {
    /// Arity of every declared predicate, derived predicate heads included.
    arities: FxHashMap<String, usize>,
    /// Names of all objects and constants.
    object_names: FxHashSet<&'a str>,
    /// All objects and constants, in declaration order.
    pub(crate) objects: &'a [Object],
    /// The domain's type hierarchy.
    pub(crate) types: &'a TypeHierarchy,
    /// When grounding must stop.
    limits: &'a SetupLimits,
    /// Decides static atoms inside disjunctions; `None` until the initial facts are known.
    statics: Option<&'a Statics<'a>>,
    /// Grounds comparisons; `None` if they are not supported.
    pub(super) numerics: Option<&'a Numerics>,
}

impl<'a> Vocabulary<'a> {
    /// The vocabulary of `predicates` (name and arity) over `objects`, for grounding that
    /// must stop at `limits`.
    pub(crate) fn new(
        predicates: impl IntoIterator<Item = (String, usize)>,
        objects: &'a [Object],
        types: &'a TypeHierarchy,
        limits: &'a SetupLimits,
    ) -> Self {
        Self {
            arities: predicates.into_iter().collect(),
            object_names: objects.iter().map(|o| o.name.as_str()).collect(),
            objects,
            types,
            limits,
            statics: None,
            numerics: None,
        }
    }

    /// This vocabulary, with the `statics` that decide atoms inside disjunctions.
    pub(super) fn with_statics<'b>(self, statics: &'b Statics<'b>) -> Vocabulary<'b>
    where
        'a: 'b,
    {
        Vocabulary {
            statics: Some(statics),
            ..self
        }
    }

    /// This vocabulary, with the `numerics` that ground comparisons.
    pub(super) fn with_numerics(self, numerics: &'a Numerics) -> Self {
        Self {
            numerics: Some(numerics),
            ..self
        }
    }

    /// Drops the decided parts of a disjunction; see [`Statics::simplify`].
    fn simplify(&self, alternatives: Vec<LiteralSet>) -> Vec<LiteralSet> {
        match self.statics {
            Some(statics) => statics.simplify(alternatives),
            None => alternatives,
        }
    }

    /// Fails once a limit of grounding is used up; see [`SetupLimits::check`].
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::SearchLimit`] in that case.
    pub(crate) fn check_limits(&self) -> Result<(), MiniplanError> {
        self.limits.check()
    }

    /// Checks that `atom` names a declared predicate with the right arity and
    /// only known objects.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::Ground`] naming the atom and what is wrong with it.
    pub(crate) fn check(&self, atom: &Atom) -> Result<(), MiniplanError> {
        self.check_against(&self.arities, "predicate", atom)
    }

    /// Checks that `atom` names something in `arities` with the right arity and only known
    /// objects. `kind` says what `arities` declares.
    ///
    /// # Errors
    ///
    /// As for [`Vocabulary::check`].
    pub(super) fn check_against(
        &self,
        arities: &FxHashMap<String, usize>,
        kind: &str,
        atom: &Atom,
    ) -> Result<(), MiniplanError> {
        let (predicate, args) = atom;
        let error = |what: String| {
            let shown = std::iter::once(predicate.as_str())
                .chain(args.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join(" ");
            Err(MiniplanError::Ground(format!("{what} in `({shown})`")))
        };

        let Some(&arity) = arities.get(predicate) else {
            return error(format!("undeclared {kind} `{predicate}`"));
        };
        if arity != args.len() {
            return error(format!(
                "`{predicate}` takes {arity} arguments, not {}",
                args.len()
            ));
        }

        for arg in args {
            if let Some(problem) = self.name_problem(arg) {
                return error(problem);
            }
        }

        Ok(())
    }

    /// What is wrong with the grounded term `name`, or `None` if it is a known object.
    fn name_problem(&self, name: &str) -> Option<String> {
        if name.starts_with('?') {
            Some(format!("unbound variable `{name}`"))
        } else if self.object_names.contains(name) {
            None
        } else {
            Some(format!("unknown object `{name}`"))
        }
    }

    /// Whether both sides of `equality` name the same object under `bindings`.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::Ground`] if a side is an unbound variable or not a known
    /// object. Such an equality would always be false, which hides the typo.
    pub(super) fn equality_holds(
        &self,
        equality: &EqualityAtomicFormula<Term>,
        bindings: &[Binding],
    ) -> Result<bool, MiniplanError> {
        let first = term_to_string(equality.first(), bindings);
        let second = term_to_string(equality.second(), bindings);

        for name in [&first, &second] {
            if let Some(problem) = self.name_problem(name) {
                return Err(MiniplanError::Ground(format!(
                    "{problem} in `(= {first} {second})`"
                )));
            }
        }

        Ok(first == second)
    }

    /// Every assignment of objects to the typed `params`, in the order of
    /// [`visit_bindings`].
    ///
    /// # Errors
    ///
    /// Returns the error of [`Vocabulary::check_limits`].
    pub(super) fn bindings(
        &self,
        params: &[(String, String)],
    ) -> Result<Vec<Vec<Binding>>, MiniplanError> {
        let mut all = Vec::new();
        visit_bindings(
            params,
            self.objects,
            self.types,
            |_| self.check_limits().map(|()| true),
            |binding| {
                all.push(binding.to_vec());
                Ok(())
            },
        )?;

        Ok(all)
    }

    /// Every binding of the quantified `vars` over their typed objects, each
    /// followed by `outer`, so the quantified variables shadow outer ones of
    /// the same name.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`typed_params`] and [`Vocabulary::bindings`].
    pub(crate) fn quantified_bindings(
        &self,
        vars: &[Typed<Variable>],
        outer: &[Binding],
    ) -> Result<Vec<Vec<Binding>>, MiniplanError> {
        let mut all = self.bindings(&typed_params(vars)?)?;
        for inner in &mut all {
            inner.extend_from_slice(outer);
        }

        Ok(all)
    }
}

/// Converts a goal definition under `bindings` into disjunctive normal form.
///
/// `and` multiplies out its operands, `or` concatenates them. `forall` is the
/// conjunction and `exists` the disjunction of its body over every binding of
/// the quantified variables. Equalities are decided statically from the names
/// both sides ground to: a positive equality is true when they match, a
/// negated one when they differ. `not` moves inwards to the atoms, see
/// [`negated`], and `(imply a b)` is `(or (not a) b)`.
///
/// # Errors
///
/// Returns [`MiniplanError::Ground`] for an atom, equality or comparison over names that
/// [`Vocabulary`] does not know, or any comparison if it has no [`Numerics`], [`MiniplanError::Unsupported`] for a formula with too many
/// alternatives (see [`check_product`]), and the errors of
/// [`Vocabulary::quantified_bindings`].
pub(crate) fn walk_goal_description(
    gd: &GoalDescription,
    bindings: &[Binding],
    vocab: &Vocabulary<'_>,
) -> Result<Vec<LiteralSet>, MiniplanError> {
    match gd {
        GoalDescription::AtomicFormula(af) => walk_atomic_formula(af, true, bindings, vocab),
        GoalDescription::Literal(Literal::AtomicFormula(af)) => {
            walk_atomic_formula(af, true, bindings, vocab)
        }
        GoalDescription::Literal(Literal::NotAtomicFormula(af)) => {
            walk_atomic_formula(af, false, bindings, vocab)
        }
        GoalDescription::And(gds) => {
            let mut results = vec![LiteralSet::default()];
            for g in gds {
                let sub = walk_goal_description(g, bindings, vocab)?;
                results = cartesian_product_dnf(&results, &sub)?;
            }

            Ok(results)
        }
        GoalDescription::Or(gds) => {
            let mut all = Vec::new();
            for g in gds {
                all.extend(walk_goal_description(g, bindings, vocab)?);
            }

            Ok(vocab.simplify(all))
        }
        GoalDescription::Not(inner) => walk_goal_description(&negated(inner), bindings, vocab),
        GoalDescription::Imply(premise, conclusion) => {
            let either = GoalDescription::Or(vec![negated(premise), (**conclusion).clone()]);
            walk_goal_description(&either, bindings, vocab)
        }
        GoalDescription::ForAll(vars, body) => {
            let mut results = vec![LiteralSet::default()];
            for inner in vocab.quantified_bindings(vars, bindings)? {
                vocab.check_limits()?;
                let sub = walk_goal_description(body, &inner, vocab)?;
                results = cartesian_product_dnf(&results, &sub)?;
            }

            Ok(results)
        }
        GoalDescription::Exists(vars, body) => {
            let mut all = Vec::new();
            for inner in vocab.quantified_bindings(vars, bindings)? {
                vocab.check_limits()?;
                all.extend(walk_goal_description(body, &inner, vocab)?);
            }

            Ok(vocab.simplify(all))
        }
        GoalDescription::FluentComparison(comparison) => {
            walk_comparison(comparison, bindings, vocab)
        }
    }
}

/// The negation of `gd`, with the `not` moved one level inwards.
///
/// The negation of a comparison is the opposite comparison, such as `<` for `>=`, and a
/// disjunction of `<` and `>` for `=`. So neither holds if a side is undefined.
pub(crate) fn negated(gd: &GoalDescription) -> GoalDescription {
    let not = |gd: &GoalDescription| GoalDescription::Not(Box::new(gd.clone()));

    match gd {
        GoalDescription::AtomicFormula(af)
        | GoalDescription::Literal(Literal::AtomicFormula(af)) => {
            GoalDescription::Literal(Literal::NotAtomicFormula(af.clone()))
        }
        GoalDescription::Literal(Literal::NotAtomicFormula(af)) => {
            GoalDescription::AtomicFormula(af.clone())
        }
        GoalDescription::And(gds) => GoalDescription::Or(gds.iter().map(not).collect()),
        GoalDescription::Or(gds) => GoalDescription::And(gds.iter().map(not).collect()),
        GoalDescription::Not(inner) => (**inner).clone(),
        GoalDescription::Imply(premise, conclusion) => {
            GoalDescription::And(vec![(**premise).clone(), not(conclusion)])
        }
        GoalDescription::ForAll(vars, body) => {
            GoalDescription::Exists(vars.clone(), Box::new(not(body)))
        }
        GoalDescription::Exists(vars, body) => {
            GoalDescription::ForAll(vars.clone(), Box::new(not(body)))
        }
        GoalDescription::FluentComparison(comparison) => negated_comparison(comparison),
    }
}

/// The opposite of `comparison`; see [`negated`].
fn negated_comparison(comparison: &FluentComparison) -> GoalDescription {
    let with = |operator| {
        let (first, second) = (comparison.first().clone(), comparison.second().clone());
        GoalDescription::FluentComparison(FluentComparison::new(operator, first, second))
    };

    match comparison.comparison() {
        BinaryComparison::GreaterThan => with(BinaryComparison::LessThanOrEqual),
        BinaryComparison::LessThan => with(BinaryComparison::GreaterOrEqual),
        BinaryComparison::GreaterOrEqual => with(BinaryComparison::LessThan),
        BinaryComparison::LessThanOrEqual => with(BinaryComparison::GreaterThan),
        BinaryComparison::Equal => GoalDescription::Or(vec![
            with(BinaryComparison::LessThan),
            with(BinaryComparison::GreaterThan),
        ]),
    }
}

/// Converts an atomic formula, or its negation when `!positive`, into
/// disjunctive normal form.
///
/// A predicate yields one conjunction with the checked atom. An equality of two functions is
/// a comparison, see [`numeric_equality`]. An equality of objects is a
/// constraint rather than a fact and is decided right away: trivially true or
/// unsatisfiable (no conjunction), depending on whether both sides ground to
/// the same name.
///
/// # Errors
///
/// Returns the error of [`Vocabulary::check`] for the atom, of
/// [`Vocabulary::equality_holds`] or of [`walk_comparison`].
fn walk_atomic_formula(
    af: &AtomicFormula<Term>,
    positive: bool,
    bindings: &[Binding],
    vocab: &Vocabulary<'_>,
) -> Result<Vec<LiteralSet>, MiniplanError> {
    match af {
        AtomicFormula::Equality(eq) => {
            if vocab.numerics.is_some()
                && let Some(comparison) = numeric_equality(eq)
            {
                let comparison = if positive {
                    GoalDescription::FluentComparison(comparison)
                } else {
                    negated_comparison(&comparison)
                };

                return walk_goal_description(&comparison, bindings, vocab);
            }

            Ok(if vocab.equality_holds(eq, bindings)? == positive {
                vec![LiteralSet::default()]
            } else {
                vec![]
            })
        }
        AtomicFormula::Predicate(pred) => {
            let atom = ground_atom(pred, bindings);
            vocab.check(&atom)?;
            let mut set = LiteralSet::default();
            if positive {
                set.pos.push(atom);
            } else {
                set.neg.push(atom);
            }

            Ok(vec![set])
        }
    }
}

/// Converts a comparison into disjunctive normal form: one conjunction with the atom that
/// stands for it, or its truth value if no action can change it.
///
/// # Errors
///
/// Returns [`MiniplanError::Ground`] if `vocab` has no [`Numerics`], and the errors of
/// [`Numerics::comparison`].
fn walk_comparison(
    comparison: &FluentComparison,
    bindings: &[Binding],
    vocab: &Vocabulary<'_>,
) -> Result<Vec<LiteralSet>, MiniplanError> {
    let Some(numerics) = vocab.numerics else {
        return Err(MiniplanError::Ground(
            "numeric comparisons are not supported here".into(),
        ));
    };

    Ok(match numerics.comparison(comparison, bindings, vocab)? {
        GroundComparison::Decided(true) => vec![LiteralSet::default()],
        GroundComparison::Decided(false) => vec![],
        GroundComparison::Atom(atom) => vec![LiteralSet {
            pos: vec![atom],
            neg: vec![],
        }],
    })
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
/// Variables are replaced by their first binding; unbound variables keep their
/// own name (including the `?`). Function terms render as `f(a,b)`.
pub(crate) fn term_to_string(term: &Term, bindings: &[Binding]) -> String {
    match term {
        Term::Name(n) => n.to_string(),
        Term::Variable(v) => {
            let var_name = v.to_string();
            bindings
                .iter()
                .find(|(name, _)| name == &var_name)
                .map_or(var_name, |(_, val)| val.clone())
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
///
/// # Errors
///
/// Returns the error of [`check_product`].
fn cartesian_product_dnf(
    left: &[LiteralSet],
    right: &[LiteralSet],
) -> Result<Vec<LiteralSet>, MiniplanError> {
    check_product(left.len(), right.len())?;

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

    Ok(result)
}

/// Checks that a conjunction of two disjunctions with `left` and `right` alternatives
/// stays within [`MAX_ALTERNATIVES`].
///
/// A single long disjunction is fine: its size grows with the input, not exponentially.
///
/// # Errors
///
/// Returns [`MiniplanError::Unsupported`] if both sides have several alternatives and their
/// product is above the limit.
pub(crate) fn check_product(left: usize, right: usize) -> Result<(), MiniplanError> {
    if left > 1 && right > 1 && left.saturating_mul(right) > MAX_ALTERNATIVES {
        return Err(MiniplanError::Unsupported(format!(
            "formula with more than {MAX_ALTERNATIVES} alternatives once `or` is multiplied out"
        )));
    }

    Ok(())
}

/// The facts grounding has met so far, with dense ids in order of first use.
///
/// Facts are interned on demand, so the universe holds only facts that the
/// initial state, the goal, some operator or some axiom mentions. Bitsets built while it
/// grows are shorter than the final universe; grounding resizes them all at
/// the end.
#[derive(Debug, Default)]
pub(super) struct FactTable {
    /// Facts by id.
    pub facts: Vec<Fact>,
    /// The inverse of [`FactTable::facts`].
    pub index: FxHashMap<Fact, FactId>,
}

impl FactTable {
    /// Returns the id of `fact`, adding it first if it is new.
    pub fn intern(&mut self, fact: Fact) -> FactId {
        let facts = &mut self.facts;
        *self.index.entry(fact).or_insert_with_key(|fact| {
            facts.push(fact.clone());
            FactId(facts.len() - 1)
        })
    }

    /// Returns the id of the fact `(predicate, args)`, adding it first if it is new.
    pub fn id(&mut self, (predicate, args): &Atom) -> FactId {
        self.intern(Fact {
            predicate: predicate.clone(),
            args: args.clone(),
        })
    }

    /// Interns every atom of `atoms` and returns them as a bitset.
    pub fn state(&mut self, atoms: &[Atom]) -> State {
        let ids: Vec<FactId> = atoms.iter().map(|atom| self.id(atom)).collect();
        let mut state = State::new(self.facts.len());
        for id in ids {
            state.set(id, true);
        }

        state
    }

    /// The `(positive, negative)` bitsets of a conjunction.
    pub fn literal_states(&mut self, literals: &LiteralSet) -> (State, State) {
        (self.state(&literals.pos), self.state(&literals.neg))
    }
}

#[cfg(test)]
mod tests {
    use pddl::Parser;

    use super::*;

    /// The bindings `?a -> a`, `?b -> b`, `?c -> a`.
    fn bindings() -> Vec<Binding> {
        vec![
            ("?a".into(), "a".into()),
            ("?b".into(), "b".into()),
            ("?c".into(), "a".into()),
        ]
    }

    /// Walks the goal `src` under [`bindings`] with the unary predicate `p` over objects
    /// `a` and `b`.
    fn walk(src: &str) -> Result<Vec<LiteralSet>, MiniplanError> {
        let objects = ["a", "b"].map(|name| Object {
            name: name.into(),
            type_name: "object".into(),
        });
        let types = TypeHierarchy::new();
        let limits = SetupLimits::default();
        let vocab = Vocabulary::new([("p".to_owned(), 1)], &objects, &types, &limits);
        let gd = GoalDescription::from_str(src).expect("goal parses");

        walk_goal_description(&gd, &bindings(), &vocab)
    }

    /// The atom `p(arg)`.
    fn p(arg: &str) -> Atom {
        ("p".to_owned(), vec![arg.to_owned()])
    }

    /// A positive equality holds exactly when both sides name the same object.
    #[test]
    fn positive_equality_is_decided() {
        assert_eq!(walk("(= ?a ?c)").unwrap().len(), 1);
        assert!(walk("(= ?a ?b)").unwrap().is_empty());
    }

    /// A false operand makes the whole conjunction false instead of being dropped.
    #[test]
    fn false_conjunct_falsifies_the_conjunction() {
        let dnf = walk("(and (p ?a) (not (= ?a ?c)))").unwrap();

        assert!(dnf.is_empty(), "{dnf:?}");
    }

    /// A true inequality leaves the other conjuncts in place.
    #[test]
    fn true_inequality_keeps_the_conjunction() {
        let dnf = walk("(and (p ?a) (not (= ?a ?b)))").unwrap();

        assert_eq!(dnf.len(), 1);
        assert_eq!(dnf[0].pos, vec![p("a")]);
    }

    /// `forall` is the conjunction and `exists` the disjunction over all objects.
    #[test]
    fn quantifiers_expand_over_the_objects() {
        let all = walk("(forall (?x) (p ?x))").unwrap();
        let any = walk("(exists (?x) (not (p ?x)))").unwrap();

        assert_eq!(all.len(), 1);
        assert_eq!(all[0].pos, vec![p("a"), p("b")]);
        assert_eq!(any.len(), 2);
        assert_eq!(any[1].neg, vec![p("b")]);
    }

    /// A quantified variable shadows an outer binding of the same name.
    #[test]
    fn quantified_variable_shadows_the_outer_binding() {
        let dnf = walk("(forall (?a) (p ?a))").unwrap();

        assert_eq!(dnf[0].pos, vec![p("a"), p("b")]);
    }

    /// Atoms outside the vocabulary are errors, not silently dropped preconditions.
    #[test]
    fn unknown_atoms_are_rejected() {
        for (src, expected) in [
            ("(q ?a)", "undeclared predicate `q`"),
            ("(p ?a ?b)", "`p` takes 1 arguments, not 2"),
            ("(p ?z)", "unbound variable `?z`"),
            ("(not (p c))", "unknown object `c`"),
            ("(= ?a c)", "unknown object `c`"),
            ("(not (= ?z ?a))", "unbound variable `?z`"),
        ] {
            let Err(MiniplanError::Ground(msg)) = walk(src) else {
                panic!("{src} should be rejected");
            };
            assert!(msg.contains(expected), "{src}: {msg}");
        }
    }
}
