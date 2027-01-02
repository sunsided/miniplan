//! Derived predicates (`:derived`): their dependencies, and the values of static ones.
//!
//! A derived predicate is static if no action can change its value, directly or through
//! other derived predicates. Such rules are evaluated once and their facts are added to the
//! initial state. The other rules become axioms (see [`crate::ground::axiom`]).
//!
//! Rules may depend on each other and on themselves, but not through a negation in a cycle:
//! that has no unique meaning. Predicates are sorted into layers, so that a rule only negates
//! predicates of lower layers.

use pddl::{AtomicFormula, ConditionalEffect, EffectCondition, Effects, PrimitiveEffect};
use pddl::{DerivedPredicate, Domain, GoalDescription, Literal, StructureDef, Term};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::error::MiniplanError;
use crate::ground::cost::numeric_equality;
use crate::ground::formula::{Vocabulary, ground_atom};
use crate::ground::types::{Binding, typed_params};
use crate::task::Fact;

/// Stands for every comparison among the predicates that a rule depends on. It counts as
/// changing, so a rule with a comparison is never static.
const COMPARISON: &str = "(comparison)";

/// One `(:derived (head ?params) body)` rule.
#[derive(Debug, Clone)]
pub(crate) struct DerivedRule {
    /// Name of the derived predicate, e.g. `can-place`.
    pub head_name: String,
    /// Head parameters as `(variable, type name)` pairs, in declaration order.
    pub params: Vec<(String, String)>,
    /// Rule body.
    pub body: GoalDescription,
    /// The layer of the predicate. Predicates that the body negates have a lower one.
    pub layer: usize,
    /// Whether no action can change the predicate.
    pub is_static: bool,
}

/// All derived rules of a domain, validated by [`collect`].
#[derive(Debug)]
pub(crate) struct DerivedRuleSet {
    /// Rules by layer, in declaration order within one.
    pub rules: Vec<DerivedRule>,
    /// Predicates that actions change, directly or through derived predicates.
    pub changing: FxHashSet<String>,
}

impl DerivedRuleSet {
    /// The derived predicate of each rule with its arity.
    pub(super) fn heads(&self) -> impl Iterator<Item = (String, usize)> + '_ {
        let rules = self.rules.iter();
        rules.map(|rule| (rule.head_name.clone(), rule.params.len()))
    }
}

/// Collects and validates the domain's derived predicate rules.
///
/// # Errors
///
/// Returns [`MiniplanError::Ground`] when a derived predicate appears in an
/// action effect or depends on its own negation, and the error of
/// [`typed_params`] for the parameters of a rule.
pub(crate) fn collect(domain: &Domain) -> Result<DerivedRuleSet, MiniplanError> {
    let mut changing = extract_fluent_names(domain);
    changing.insert(COMPARISON.to_owned());
    let mut rules = Vec::new();
    for dp in derived_predicates(domain) {
        let head = dp.predicate();
        let head_name = head.predicate().to_string();
        if changing.contains(&head_name) {
            return Err(MiniplanError::Ground(format!(
                "derived predicate `{head_name}` appears in action effects"
            )));
        }

        rules.push(DerivedRule {
            params: typed_params(head.variables())?,
            head_name,
            body: dp.expression().clone(),
            layer: 0,
            is_static: true,
        });
    }

    let references: Vec<Vec<Reference>> = rules.iter().map(|rule| references(&rule.body)).collect();
    assign_layers(&mut rules, &references)?;
    mark_changing(&mut rules, &references, &mut changing);
    rules.sort_by_key(|rule| rule.layer);

    Ok(DerivedRuleSet { rules, changing })
}

/// Iterates over the `:derived` definitions of the domain in declaration order.
fn derived_predicates(domain: &Domain) -> impl Iterator<Item = &DerivedPredicate> {
    domain.structure().iter().filter_map(|def| {
        if let StructureDef::Derived(dp) = def {
            Some(dp)
        } else {
            None
        }
    })
}

/// Gives every predicate the lowest layer that is at least as high as those of the predicates
/// it depends on, and higher than those it negates.
///
/// `references` holds the predicates in the body of each rule.
///
/// # Errors
///
/// Returns [`MiniplanError::Ground`] if there is no such layer, because a predicate depends on
/// its own negation.
fn assign_layers(
    rules: &mut [DerivedRule],
    references: &[Vec<Reference>],
) -> Result<(), MiniplanError> {
    let mut layers: FxHashMap<String, usize> = rules
        .iter()
        .map(|rule| (rule.head_name.clone(), 0))
        .collect();
    let mut changed = true;
    while changed {
        changed = false;
        for (rule, references) in rules.iter().zip(references) {
            let needed = references.iter().filter_map(|reference| {
                let layer = layers.get(&reference.predicate)?;
                Some(layer + usize::from(reference.negated))
            });
            let needed = needed.max().unwrap_or(0);
            // Without such a cycle, no chain of negations is longer than the predicates.
            if needed >= layers.len() {
                return Err(MiniplanError::Ground(format!(
                    "derived predicate `{}` depends on its own negation",
                    rule.head_name
                )));
            }

            if needed > layers[&rule.head_name] {
                layers.insert(rule.head_name.clone(), needed);
                changed = true;
            }
        }
    }

    for rule in rules {
        rule.layer = layers[&rule.head_name];
    }

    Ok(())
}

/// Adds the derived predicates that depend on a `changing` one to `changing`, and marks their
/// rules as not static.
///
/// `references` holds the predicates in the body of each rule.
fn mark_changing(
    rules: &mut [DerivedRule],
    references: &[Vec<Reference>],
    changing: &mut FxHashSet<String>,
) {
    let mut changed = true;
    while changed {
        changed = false;
        for (rule, references) in rules.iter().zip(references) {
            if references.iter().any(|r| changing.contains(&r.predicate)) {
                changed |= changing.insert(rule.head_name.clone());
            }
        }
    }

    for rule in rules {
        rule.is_static = !changing.contains(&rule.head_name);
    }
}

/// Returns the names of all predicates that some action adds or deletes.
pub(crate) fn extract_fluent_names(domain: &Domain) -> FxHashSet<String> {
    let mut names = FxHashSet::default();
    for def in domain.structure().iter() {
        if let StructureDef::Action(action) = def {
            collect_pred_names_in_effects(action.effect().as_ref(), &mut names);
        }
    }

    names
}

/// Adds the predicate names touched by `effects` to `names`.
fn collect_pred_names_in_effects(effects: Option<&Effects>, names: &mut FxHashSet<String>) {
    let Some(effects) = effects else {
        return;
    };

    for ce in effects {
        collect_pred_names_in_conditional_effect(ce, names);
    }
}

/// Adds the predicate names touched by one effect, including nested `forall`
/// and `when` bodies, to `names`.
fn collect_pred_names_in_conditional_effect(ce: &ConditionalEffect, names: &mut FxHashSet<String>) {
    match ce {
        ConditionalEffect::Effect(pe) => {
            collect_pred_names_in_primitive_effect(pe, names);
        }
        ConditionalEffect::Forall(forall) => {
            for nested in &forall.effects {
                collect_pred_names_in_conditional_effect(nested, names);
            }
        }
        ConditionalEffect::When(when) => match &when.effect {
            EffectCondition::Single(pe) => {
                collect_pred_names_in_primitive_effect(pe, names);
            }
            EffectCondition::All(pes) => {
                for pe in pes {
                    collect_pred_names_in_primitive_effect(pe, names);
                }
            }
        },
    }
}

/// Adds the predicate name of an add or delete effect to `names`; other
/// effects are ignored.
fn collect_pred_names_in_primitive_effect(pe: &PrimitiveEffect, names: &mut FxHashSet<String>) {
    match pe {
        PrimitiveEffect::AtomicFormula(AtomicFormula::Predicate(pred))
        | PrimitiveEffect::NotAtomicFormula(AtomicFormula::Predicate(pred)) => {
            names.insert(pred.predicate().to_string());
        }
        _ => {}
    }
}

/// A predicate that a formula mentions.
#[derive(Debug)]
struct Reference {
    /// The name of the predicate.
    predicate: String,
    /// Whether it is under an odd number of negations.
    negated: bool,
}

/// The predicates that `gd` mentions.
fn references(gd: &GoalDescription) -> Vec<Reference> {
    let mut found = Vec::new();
    collect_references(gd, false, &mut found);

    found
}

/// Recursive worker of [`references`]. `negated` tells whether `gd` itself is negated.
fn collect_references(gd: &GoalDescription, negated: bool, found: &mut Vec<Reference>) {
    let mut push = |atom: &AtomicFormula<Term>, negated| {
        let predicate = match atom {
            AtomicFormula::Predicate(pred) => pred.predicate().to_string(),
            AtomicFormula::Equality(equality) if numeric_equality(equality).is_some() => {
                COMPARISON.to_owned()
            }
            AtomicFormula::Equality(_) => return,
        };
        found.push(Reference { predicate, negated });
    };

    match gd {
        GoalDescription::AtomicFormula(atom)
        | GoalDescription::Literal(Literal::AtomicFormula(atom)) => push(atom, negated),
        GoalDescription::Literal(Literal::NotAtomicFormula(atom)) => push(atom, !negated),
        GoalDescription::And(gds) | GoalDescription::Or(gds) => {
            for gd in gds {
                collect_references(gd, negated, found);
            }
        }
        GoalDescription::Not(inner) => collect_references(inner, !negated, found),
        GoalDescription::Imply(premise, conclusion) => {
            collect_references(premise, !negated, found);
            collect_references(conclusion, negated, found);
        }
        GoalDescription::Exists(_, body) | GoalDescription::ForAll(_, body) => {
            collect_references(body, negated, found);
        }
        GoalDescription::FluentComparison(_) => found.push(Reference {
            predicate: COMPARISON.to_owned(),
            negated,
        }),
    }
}

/// Evaluates the static rules from the initial facts and returns the facts they derive.
///
/// # Errors
///
/// Returns [`MiniplanError::Ground`] when a rule body contains a numeric
/// comparison or an atom [`Vocabulary::check`] rejects, and the error of
/// [`Vocabulary::bindings`].
pub(crate) fn derive(
    rule_set: &DerivedRuleSet,
    init_facts: &FxHashSet<Fact>,
    vocab: &Vocabulary<'_>,
) -> Result<Vec<Fact>, MiniplanError> {
    let mut facts = init_facts.clone();
    let mut derived = Vec::new();
    for layer in rule_set.rules.chunk_by(|a, b| a.layer == b.layer) {
        let mut before = None;
        while before != Some(derived.len()) {
            before = Some(derived.len());
            for rule in layer.iter().filter(|rule| rule.is_static) {
                derive_once(rule, &mut facts, &mut derived, vocab)?;
            }
        }
    }

    Ok(derived)
}

/// Adds the facts that `rule` derives from `facts` and that are not among them yet to `facts`
/// and `derived`.
///
/// # Errors
///
/// As for [`derive()`].
fn derive_once(
    rule: &DerivedRule,
    facts: &mut FxHashSet<Fact>,
    derived: &mut Vec<Fact>,
    vocab: &Vocabulary<'_>,
) -> Result<(), MiniplanError> {
    for bindings in &vocab.bindings(&rule.params)? {
        vocab.check_limits()?;
        let fact = Fact {
            predicate: rule.head_name.clone(),
            args: bindings.iter().map(|(_, v)| v.clone()).collect(),
        };
        if !facts.contains(&fact) && eval_gd(&rule.body, bindings, facts, vocab)? {
            facts.insert(fact.clone());
            derived.push(fact);
        }
    }

    Ok(())
}

/// Evaluates a goal definition under `bindings` against a fixed fact set.
///
/// Unlike [`walk_goal_description`](crate::ground::formula::walk_goal_description),
/// quantifiers are expanded over the typed objects of `vocab`, and `imply` is supported.
///
/// # Errors
///
/// Returns [`MiniplanError::Ground`] when `gd` contains a numeric comparison or an
/// atom [`Vocabulary::check`] rejects.
pub(crate) fn eval_gd(
    gd: &GoalDescription,
    bindings: &[Binding],
    facts: &FxHashSet<Fact>,
    vocab: &Vocabulary<'_>,
) -> Result<bool, MiniplanError> {
    let eval = |g: &GoalDescription| eval_gd(g, bindings, facts, vocab);

    match gd {
        GoalDescription::AtomicFormula(af)
        | GoalDescription::Literal(Literal::AtomicFormula(af)) => {
            eval_atomic_formula(af, bindings, facts, vocab)
        }
        GoalDescription::Literal(Literal::NotAtomicFormula(af)) => {
            Ok(!eval_atomic_formula(af, bindings, facts, vocab)?)
        }
        GoalDescription::And(gds) => {
            for g in gds {
                if !eval(g)? {
                    return Ok(false);
                }
            }

            Ok(true)
        }
        GoalDescription::Or(gds) => {
            for g in gds {
                if eval(g)? {
                    return Ok(true);
                }
            }

            Ok(false)
        }
        GoalDescription::Not(inner) => Ok(!eval(inner)?),
        GoalDescription::Imply(a, b) => {
            if !eval(a)? {
                return Ok(true);
            }

            eval(b)
        }
        GoalDescription::Exists(vars, body) => {
            eval_quantified(Quantifier::Exists, vars, body, bindings, facts, vocab)
        }
        GoalDescription::ForAll(vars, body) => {
            eval_quantified(Quantifier::ForAll, vars, body, bindings, facts, vocab)
        }
        GoalDescription::FluentComparison(_) => Err(MiniplanError::Ground(
            "numeric comparison in a static rule".into(),
        )),
    }
}

/// The two quantifiers of PDDL goal definitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Quantifier {
    /// `exists`: true if the body holds for at least one assignment.
    Exists,
    /// `forall`: true if the body holds for every assignment.
    ForAll,
}

/// Evaluates `(exists vars body)` or `(forall vars body)` by trying every
/// assignment of objects to `vars`, short-circuiting on the first decisive one.
///
/// The quantified variables shadow outer `bindings` of the same name. With no
/// assignment at all, `exists` is false and `forall` is true.
///
/// # Errors
///
/// Returns [`MiniplanError::Ground`] when `body` contains a numeric
/// comparison.
fn eval_quantified(
    quantifier: Quantifier,
    vars: &[pddl::Typed<pddl::Variable>],
    body: &GoalDescription,
    bindings: &[Binding],
    facts: &FxHashSet<Fact>,
    vocab: &Vocabulary<'_>,
) -> Result<bool, MiniplanError> {
    let decisive = quantifier == Quantifier::Exists;

    for combined in vocab.quantified_bindings(vars, bindings)? {
        if eval_gd(body, &combined, facts, vocab)? == decisive {
            return Ok(decisive);
        }
    }

    Ok(!decisive)
}

/// Evaluates an atomic formula: equality compares the grounded names,
/// a predicate is checked against `vocab` and looked up in `facts`.
///
/// # Errors
///
/// Returns the error of [`Vocabulary::check`] for the atom or of
/// [`Vocabulary::equality_holds`].
fn eval_atomic_formula(
    af: &AtomicFormula<Term>,
    bindings: &[Binding],
    facts: &FxHashSet<Fact>,
    vocab: &Vocabulary<'_>,
) -> Result<bool, MiniplanError> {
    match af {
        AtomicFormula::Equality(eq) => vocab.equality_holds(eq, bindings),
        AtomicFormula::Predicate(pred) => {
            let atom = ground_atom(pred, bindings);
            vocab.check(&atom)?;
            let (predicate, args) = atom;
            Ok(facts.contains(&Fact { predicate, args }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task::Task;
    use pddl::{Domain, Parser, Problem};

    /// Domain whose `can-place` rule combines `or`, `exists` and static facts.
    const MINI_CAN_DOMAIN: &str = r"
(define (domain mini-can)
  (:requirements :strips :typing :derived-predicates)
  (:types disc - location)
  (:predicates (smaller ?d1 - disc ?d2 - disc) (on ?d - disc ?x - location) (is-peg ?x - location) (done))
  (:derived (can-place ?d - disc ?x - location)
    (or
      (is-peg ?x)
      (exists (?od - disc)
        (and
          (on ?d ?od)
          (smaller ?d ?od)
        )
      )
    )
  )
  (:action move
    :parameters (?d - disc ?from ?to - location)
    :precondition (can-place ?d ?to)
    :effect (done)
  )
)
";

    /// Problem for [`MINI_CAN_DOMAIN`]: `d1` sits on the larger `d2`.
    const MINI_CAN_PROBLEM: &str = r"
(define (problem mini-can-1)
  (:domain mini-can)
  (:objects d1 d2 - disc peg1 peg2 - location)
  (:init
    (on d1 d2)
    (smaller d1 d2)
    (is-peg peg1)
    (is-peg peg2)
  )
  (:goal (done))
)
";

    /// Parses a domain, panicking on invalid input.
    fn parse_domain(src: &str) -> Domain {
        Domain::from_str(src).expect("domain should parse")
    }

    /// Parses a problem, panicking on invalid input.
    fn parse_problem(src: &str) -> Problem {
        Problem::from_str(src).expect("problem should parse")
    }

    /// Parses and grounds a domain/problem pair, panicking on any error.
    fn ground_task(domain_src: &str, problem_src: &str) -> Task {
        let domain = parse_domain(domain_src);
        let problem = parse_problem(problem_src);
        crate::ground::ground(&domain, &problem).expect("grounding should succeed")
    }

    /// Builds the fact `predicate(args...)`.
    fn fact(predicate: &str, args: &[&str]) -> Fact {
        Fact {
            predicate: predicate.to_owned(),
            args: args.iter().map(|&a| a.to_owned()).collect(),
        }
    }

    /// Whether `fact` exists in the universe and holds in the initial state.
    fn holds_in_init(task: &Task, fact: &Fact) -> bool {
        task.fact_id(fact).is_some_and(|id| task.init.contains(id))
    }

    /// A static derived rule adds its facts to the initial state and enables
    /// the operators that depend on it.
    #[test]
    fn derived_static_expands_to_facts() {
        let domain = r"
(define (domain test-derived)
  (:requirements :strips :typing :derived-predicates)
  (:types obj - object)
  (:predicates (color ?x - obj) (done))
  (:derived (red ?x - obj) (color ?x))
  (:action check
    :parameters (?x - obj)
    :precondition (red ?x)
    :effect (done)
  )
)
";
        let problem = r"
(define (problem test-derived-1)
  (:domain test-derived)
  (:objects a - obj)
  (:init (color a))
  (:goal (done))
)
";
        let task = ground_task(domain, problem);

        let red_a = fact("red", &["a"]);
        let id = task.fact_id(&red_a).expect("red(a) fact should exist");
        assert!(task.init.contains(id), "red(a) should be true in init");

        let check_op = task
            .operators
            .iter()
            .find(|op| op.name.starts_with("check"))
            .expect("check operator should exist");
        assert!(
            task.init.applicable(check_op),
            "check(a) should be applicable in init"
        );
    }

    /// Quantified bodies are expanded over typed objects: `exists` finds the
    /// disc below `d1`, and no fact is derived where no disjunct holds.
    #[test]
    fn derived_with_exists_and_equality() {
        let task = ground_task(MINI_CAN_DOMAIN, MINI_CAN_PROBLEM);

        assert!(
            holds_in_init(&task, &fact("can-place", &["d1", "peg1"])),
            "can-place(d1,peg1) should be true"
        );
        assert!(
            holds_in_init(&task, &fact("can-place", &["d1", "d2"])),
            "can-place(d1,d2) should be true"
        );
        assert!(
            !holds_in_init(&task, &fact("can-place", &["d2", "d1"])),
            "can-place(d2,d1) should be false"
        );
    }

    /// Static rules feed each other, in whatever order they are declared, and themselves. A
    /// negated predicate is settled first.
    #[test]
    fn static_rules_build_on_each_other() {
        let domain = parse_domain(
            "(define (domain layered) (:requirements :strips :derived-predicates)
               (:predicates (edge ?x ?y) (node ?x) (root ?x))
               (:derived (cut-off ?x) (and (node ?x) (not (reached ?x))))
               (:derived (reached ?x) (exists (?y) (and (reached ?y) (edge ?y ?x))))
               (:derived (reached ?x) (root ?x)))",
        );
        let problem = parse_problem(
            "(define (problem p) (:domain layered) (:objects a b c d)
               (:init (root a) (edge b c) (edge a b) (edge d d) (node c) (node d))
               (:goal (cut-off d)))",
        );
        let task = crate::ground::ground(&domain, &problem).expect("grounds");

        assert!(task.axioms.is_empty());
        let holds = |predicate, arg| holds_in_init(&task, &fact(predicate, &[arg]));
        for (object, reached) in [("a", true), ("b", true), ("c", true), ("d", false)] {
            assert_eq!(holds("reached", object), reached, "{object}");
        }
        assert!(holds("cut-off", "d") && !holds("cut-off", "c"));
    }
}
