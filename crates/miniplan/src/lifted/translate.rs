//! Translation of a parsed PDDL domain and problem into a [`LiftedTask`].
//!
//! The translation reads PDDL exactly as the grounder does, so that a lifted planner and a
//! grounded one see the same task: the same object order and names, the same precondition
//! DNF (one schema per disjunct), the same goal, and the same rejection of atoms with an
//! undeclared predicate, a wrong arity, an unbound variable or an unknown object. Equality
//! is kept as a constraint on the parameters instead of being decided per binding.

use std::time::Instant;

use fixedbitset::FixedBitSet;
use pddl::{
    ActionDefinition, AtomicFormula, ConditionalEffect, Domain, GoalDescription, InitElement,
    Literal, PredicateAtomicFormula, PrimitiveEffect, Problem, StructureDef, Term,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::error::MiniplanError;
use crate::ground::{
    ActionCost, Atom, Vocabulary, check_metric, check_product, combined_precondition,
    declared_predicates, default_cost, extract_objects, extract_types, goal_literals,
    objects_of_type, reject_unsupported, term_to_string, type_to_string,
};
use crate::lifted::state::LiftedState;
use crate::lifted::task::{
    Arg, AtomPattern, GroundAtom, LiftedTask, ObjectId, Parameter, Predicate, PredicateId, Schema,
};
use crate::task::{Object, TaskMeta, TypeHierarchy};

/// Translates `domain` and `problem` into a [`LiftedTask`] without grounding any action.
///
/// Supported: STRIPS with typing, constants, negative preconditions, equality and
/// inequality, disjunctive preconditions and action costs.
///
/// # Errors
///
/// - [`MiniplanError::Unsupported`] for durative actions, PDDL+ processes and events,
///   `:constraints`, timed initial literals, `either` types, derived predicates,
///   quantified preconditions (`exists`, `forall`), conditional or quantified effects
///   (`when`, `forall`), function terms, and equalities over names that are not objects.
/// - [`MiniplanError::Ground`] for a negated non-atom, an `imply` or a numeric comparison
///   in a precondition or the goal, an unsatisfiable goal, or an atom with an undeclared
///   predicate, a wrong arity, an unbound variable or an unknown object, as for
///   [`ground`](crate::ground::ground).
/// - [`MiniplanError::Unsupported`] for a disjunctive goal, a `:metric` other than
///   `(minimize (total-cost))` and action costs read from numeric fluents, and the other errors of action-cost extraction, as for
///   [`ground`](crate::ground::ground).
///
/// # Examples
///
/// ```
/// use miniplan::lifted::lift;
/// use miniplan::pddl_io::load_combined_str;
///
/// let (domain, problem) = load_combined_str(
///     "(define (domain d) (:requirements :strips) (:predicates (a) (b))
///        (:action go :parameters () :precondition (a) :effect (and (b) (not (a)))))
///      (define (problem p) (:domain d) (:init (a)) (:goal (b)))",
/// )
/// .unwrap();
/// let task = lift(&domain, &problem).unwrap();
/// assert_eq!(task.schemas.len(), 1);
/// assert!(!task.is_goal(&task.init));
/// ```
pub fn lift(domain: &Domain, problem: &Problem) -> Result<LiftedTask, MiniplanError> {
    lift_until(domain, problem, None)
}

/// Lifts like [`lift`], but gives up at `deadline`.
///
/// Only expanding a quantified goal takes long enough to need it.
///
/// # Errors
///
/// Returns the errors of [`lift`], and [`MiniplanError::SearchLimit`] once `deadline` has
/// passed.
pub(crate) fn lift_until(
    domain: &Domain,
    problem: &Problem,
    deadline: Option<Instant>,
) -> Result<LiftedTask, MiniplanError> {
    reject_unsupported(domain, problem)?;
    check_metric(problem)?;
    reject_derived_predicates(domain)?;

    let types = extract_types(domain)?;
    let objects = extract_objects(domain, problem)?;
    let mut symbols = Symbols::new(domain, &objects);

    let actions: Vec<&ActionDefinition> = domain
        .structure()
        .iter()
        .filter_map(|def| match def {
            StructureDef::Action(action) => Some(action),
            _ => None,
        })
        .collect();
    mark_fluents(&mut symbols.predicates, &actions);

    let mut schemas = Vec::new();
    for action in actions {
        schemas.extend(lift_action(
            action,
            &symbols,
            &objects,
            &types,
            default_cost(problem),
        )?);
    }

    let vocab = Vocabulary::new(declared_predicates(domain), &objects, &types, deadline);
    let (static_facts, init) = initial_facts(&symbols, &vocab, problem)?;
    let goal = goal_literals(problem, &vocab)?;
    let resolve = |atoms: &[Atom]| {
        atoms
            .iter()
            .map(|(name, args)| symbols.ground_atom(name, args))
            .collect()
    };
    let (goal_pos, goal_neg) = (resolve(&goal.pos), resolve(&goal.neg));

    Ok(LiftedTask {
        predicates: symbols.predicates,
        objects,
        schemas,
        static_facts,
        init,
        goal_pos,
        goal_neg,
        metadata: TaskMeta {
            domain_name: domain.name().to_string(),
            problem_name: problem.name().to_string(),
            requirements: domain
                .requirements()
                .iter()
                .map(std::string::ToString::to_string)
                .collect(),
        },
    })
}

/// Fails on the first derived predicate of `domain`.
///
/// # Errors
///
/// Returns [`MiniplanError::Unsupported`] naming the derived predicate.
fn reject_derived_predicates(domain: &Domain) -> Result<(), MiniplanError> {
    for def in domain.structure().iter() {
        if let StructureDef::Derived(derived) = def {
            let name = derived.predicate().predicate().to_string();
            return Err(MiniplanError::Unsupported(format!(
                "derived predicate `{name}` in lifted planning"
            )));
        }
    }

    Ok(())
}

/// The names of predicates and objects, resolved to ids.
struct Symbols {
    /// The domain's predicates; [`Predicate::fluent`] is filled in by [`mark_fluents`].
    predicates: Vec<Predicate>,
    /// Predicate ids by name.
    predicate_ids: FxHashMap<String, PredicateId>,
    /// Object ids by name.
    object_ids: FxHashMap<String, ObjectId>,
}

impl Symbols {
    /// Indexes the predicates of `domain` and `objects`.
    fn new(domain: &Domain, objects: &[Object]) -> Self {
        let predicates: Vec<Predicate> = domain
            .predicates()
            .iter()
            .map(|pred| Predicate {
                name: pred.predicate().to_string(),
                arity: pred.variables().len(),
                fluent: false,
            })
            .collect();
        let predicate_ids = predicates
            .iter()
            .enumerate()
            .map(|(id, p)| (p.name.clone(), id))
            .collect();
        let object_ids = objects
            .iter()
            .enumerate()
            .map(|(id, o)| (o.name.clone(), object_id(id)))
            .collect();

        Self {
            predicates,
            predicate_ids,
            object_ids,
        }
    }

    /// The ground atom `name(args)`.
    ///
    /// # Panics
    ///
    /// Panics if the atom was not checked by [`Vocabulary::check`] first.
    fn ground_atom(&self, name: &str, args: &[String]) -> GroundAtom {
        GroundAtom {
            predicate: self.predicate_ids[name],
            args: args.iter().map(|a| self.object_ids[a]).collect(),
        }
    }
}

/// Converts an object index into an [`ObjectId`].
///
/// # Panics
///
/// Panics with more than `u32::MAX` objects.
fn object_id(index: usize) -> ObjectId {
    ObjectId::try_from(index).expect("fewer than 2^32 objects")
}

/// Marks every predicate that some plain effect of `actions` adds or deletes as fluent.
fn mark_fluents(predicates: &mut [Predicate], actions: &[&ActionDefinition]) {
    for action in actions {
        let Some(effects) = action.effect() else {
            continue;
        };

        for effect in effects {
            let ConditionalEffect::Effect(
                PrimitiveEffect::AtomicFormula(AtomicFormula::Predicate(pred))
                | PrimitiveEffect::NotAtomicFormula(AtomicFormula::Predicate(pred)),
            ) = effect
            else {
                continue;
            };

            let name = pred.predicate().to_string();
            if let Some(p) = predicates.iter_mut().find(|p| p.name == name) {
                p.fluent = true;
            }
        }
    }
}

/// Splits the problem's `:init` atoms into the static facts and the initial state.
///
/// Only positive predicate atoms count, as in the grounder.
///
/// # Errors
///
/// Returns the error of [`Vocabulary::check`] for an atom outside `vocab`.
fn initial_facts(
    symbols: &Symbols,
    vocab: &Vocabulary<'_>,
    problem: &Problem,
) -> Result<(LiftedState, LiftedState), MiniplanError> {
    let mut static_facts = LiftedState::empty(symbols.predicates.len());
    let mut init = LiftedState::empty(symbols.predicates.len());

    for elem in problem.init().iter() {
        let InitElement::Literal(Literal::AtomicFormula(AtomicFormula::Predicate(pred))) = elem
        else {
            continue;
        };

        let checked: Atom = (
            pred.predicate().to_string(),
            pred.values().iter().map(ToString::to_string).collect(),
        );
        vocab.check(&checked)?;
        let atom = symbols.ground_atom(&checked.0, &checked.1);

        let target = if symbols.predicates[atom.predicate].fluent {
            &mut init
        } else {
            &mut static_facts
        };
        target.insert(atom.predicate, &atom.args);
    }

    Ok((static_facts, init))
}

/// One conjunction of a lifted precondition in DNF.
#[derive(Debug, Clone, Default)]
struct Conjunction {
    /// Atoms that must hold.
    pos: Vec<AtomPattern>,
    /// Atoms that must not hold.
    neg: Vec<AtomPattern>,
    /// Arguments that must be equal.
    equal: Vec<(Arg, Arg)>,
    /// Arguments that must differ.
    distinct: Vec<(Arg, Arg)>,
}

impl Conjunction {
    /// The conjunction of `self` and `other`.
    fn and(&self, other: &Self) -> Self {
        Self {
            pos: [self.pos.as_slice(), &other.pos].concat(),
            neg: [self.neg.as_slice(), &other.neg].concat(),
            equal: [self.equal.as_slice(), &other.equal].concat(),
            distinct: [self.distinct.as_slice(), &other.distinct].concat(),
        }
    }
}

/// Resolves the terms of one action's formulas against its parameters and the objects.
struct Scope<'a> {
    /// Predicate and object ids.
    symbols: &'a Symbols,
    /// Parameter indices by variable name (with `?`).
    params: FxHashMap<String, usize>,
}

impl Scope<'_> {
    /// The argument a term stands for, or `None` for an unknown variable or object.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::Unsupported`] for a function term.
    fn arg(&self, term: &Term) -> Result<Option<Arg>, MiniplanError> {
        match term {
            Term::Variable(v) => Ok(self.params.get(&v.to_string()).copied().map(Arg::Param)),
            Term::Name(n) => Ok(self
                .symbols
                .object_ids
                .get(&n.to_string())
                .copied()
                .map(Arg::Object)),
            Term::Function(f) => {
                let name = f.symbol().to_string();
                Err(MiniplanError::Unsupported(format!(
                    "function term `{name}` in lifted planning"
                )))
            }
        }
    }

    /// The pattern of `pred`.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::Unsupported`] for a function term, and
    /// [`MiniplanError::Ground`] for an undeclared predicate, a wrong arity, an unbound
    /// variable or an unknown object, as [`Vocabulary::check`] does for ground atoms.
    fn pattern(&self, pred: &PredicateAtomicFormula<Term>) -> Result<AtomPattern, MiniplanError> {
        let name = pred.predicate().to_string();
        let error = |what: String| {
            let shown = std::iter::once(name.clone())
                .chain(pred.values().iter().map(|t| term_to_string(t, &[])))
                .collect::<Vec<_>>()
                .join(" ");
            Err(MiniplanError::Ground(format!("{what} in `({shown})`")))
        };

        let Some(&predicate) = self.symbols.predicate_ids.get(&name) else {
            return error(format!("undeclared predicate `{name}`"));
        };
        let arity = self.symbols.predicates[predicate].arity;
        if arity != pred.values().len() {
            return error(format!(
                "`{name}` takes {arity} arguments, not {}",
                pred.values().len()
            ));
        }

        let mut args = Vec::with_capacity(pred.values().len());
        for term in pred.values() {
            let Some(arg) = self.arg(term)? else {
                let shown = term_to_string(term, &[]);
                return match term {
                    Term::Variable(_) => error(format!("unbound variable `{shown}`")),
                    _ => error(format!("unknown object `{shown}`")),
                };
            };
            args.push(arg);
        }

        Ok(AtomPattern { predicate, args })
    }

    /// The two sides of an equality.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::Unsupported`] if a side is not a parameter or an object.
    fn equality_sides(&self, first: &Term, second: &Term) -> Result<(Arg, Arg), MiniplanError> {
        match (self.arg(first)?, self.arg(second)?) {
            (Some(a), Some(b)) => Ok((a, b)),
            _ => Err(MiniplanError::Unsupported(format!(
                "equality `(= {} {})` over a name that is not an object",
                term_to_string(first, &[]),
                term_to_string(second, &[])
            ))),
        }
    }

    /// Converts `gd` into lifted DNF, mirroring the grounder's `walk_goal_description`.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::Unsupported`] for quantifiers and function terms, and
    /// [`MiniplanError::Ground`] for a negated non-atom, `imply` and numeric comparisons.
    fn dnf(&self, gd: &GoalDescription) -> Result<Vec<Conjunction>, MiniplanError> {
        match gd {
            GoalDescription::AtomicFormula(af)
            | GoalDescription::Literal(Literal::AtomicFormula(af)) => self.atomic(af, true),
            GoalDescription::Literal(Literal::NotAtomicFormula(af)) => self.atomic(af, false),
            GoalDescription::And(gds) => self.conjunction(gds),
            GoalDescription::Or(gds) => {
                let mut all = Vec::new();
                for g in gds {
                    all.extend(self.dnf(g)?);
                }

                Ok(all)
            }
            GoalDescription::Not(inner) => match inner.as_ref() {
                GoalDescription::AtomicFormula(af)
                | GoalDescription::Literal(Literal::AtomicFormula(af)) => self.atomic(af, false),
                GoalDescription::Literal(Literal::NotAtomicFormula(af)) => self.atomic(af, true),
                _ => Err(MiniplanError::Ground(
                    "negation of non-atom in goal not supported".into(),
                )),
            },
            GoalDescription::Imply(_, _) => {
                Err(MiniplanError::Ground("imply in goal not supported".into()))
            }
            GoalDescription::ForAll(_, _) | GoalDescription::Exists(_, _) => Err(
                MiniplanError::Unsupported("quantified precondition in lifted planning".into()),
            ),
            GoalDescription::FluentComparison(_) => Err(MiniplanError::Ground(
                "numeric comparison in goal not supported in v1".into(),
            )),
        }
    }

    /// The DNF of the conjunction of `gds`, multiplied out left to right. A false operand
    /// makes the result false.
    ///
    /// # Errors
    ///
    /// Propagates the errors of [`Self::dnf`] and [`check_product`].
    fn conjunction(&self, gds: &[GoalDescription]) -> Result<Vec<Conjunction>, MiniplanError> {
        let mut results = vec![Conjunction::default()];
        for g in gds {
            let sub = self.dnf(g)?;
            check_product(results.len(), sub.len())?;
            results = results
                .iter()
                .flat_map(|l| sub.iter().map(move |r| l.and(r)))
                .collect();
        }

        Ok(results)
    }

    /// The DNF of the atomic formula `af`, or of its negation when `!positive`.
    ///
    /// Equalities between two objects are decided here; others become constraints.
    ///
    /// # Errors
    ///
    /// Propagates the errors of [`Self::pattern`] and [`Self::equality_sides`].
    fn atomic(
        &self,
        af: &AtomicFormula<Term>,
        positive: bool,
    ) -> Result<Vec<Conjunction>, MiniplanError> {
        let mut conj = Conjunction::default();
        match af {
            AtomicFormula::Equality(eq) => {
                let (a, b) = self.equality_sides(eq.first(), eq.second())?;
                if let (Arg::Object(x), Arg::Object(y)) = (a, b) {
                    let holds = (x == y) == positive;
                    return Ok(if holds { vec![conj] } else { vec![] });
                }

                if positive {
                    conj.equal.push((a, b));
                } else {
                    conj.distinct.push((a, b));
                }
            }
            AtomicFormula::Predicate(pred) => {
                let pattern = self.pattern(pred)?;
                if positive {
                    conj.pos.push(pattern);
                } else {
                    conj.neg.push(pattern);
                }
            }
        }

        Ok(vec![conj])
    }
}

/// Lifts one action into one schema per disjunct of its precondition. An action that does
/// not increase `total-cost` costs `default_cost`.
///
/// # Errors
///
/// Returns the errors of [`parameters`], [`Scope::dnf`], [`lift_effects`] and action-cost
/// extraction.
fn lift_action(
    action: &ActionDefinition,
    symbols: &Symbols,
    objects: &[Object],
    types: &TypeHierarchy,
    default_cost: u32,
) -> Result<Vec<Schema>, MiniplanError> {
    let parameters = parameters(action, objects, types)?;
    let scope = Scope {
        symbols,
        params: parameters
            .iter()
            .enumerate()
            .map(|(i, p)| (p.name.clone(), i))
            .collect(),
    };

    let cost = match ActionCost::of(action, default_cost)? {
        ActionCost::Constant(cost) => cost,
        ActionCost::Fluent(_) => {
            return Err(MiniplanError::Unsupported(format!(
                "action cost from a numeric fluent in action `{}` in lifted planning",
                **action.symbol()
            )));
        }
    };
    let dnf = scope.dnf(&combined_precondition(action))?;
    let (add, del) = lift_effects(action, &scope)?;

    Ok(dnf
        .into_iter()
        .map(|conj| {
            let join_order = join_order(&conj.pos, &symbols.predicates);
            Schema {
                name: action.symbol().to_string(),
                parameters: parameters.clone(),
                pre_pos: conj.pos,
                pre_neg: conj.neg,
                equal: conj.equal,
                distinct: conj.distinct,
                add: add.clone(),
                del: del.clone(),
                cost,
                join_order,
            }
        })
        .collect())
}

/// The typed parameters of `action` with the objects each may take.
///
/// # Errors
///
/// Returns the error of [`type_to_string`] for a parameter's type.
fn parameters(
    action: &ActionDefinition,
    objects: &[Object],
    types: &TypeHierarchy,
) -> Result<Vec<Parameter>, MiniplanError> {
    action
        .parameters()
        .iter()
        .map(|typed| {
            let type_name = type_to_string(typed.type_())?;
            let names = objects_of_type(objects, &type_name, types);
            let candidates: Vec<ObjectId> = objects
                .iter()
                .enumerate()
                .filter(|(_, o)| names.contains(&o.name.as_str()))
                .map(|(i, _)| object_id(i))
                .collect();
            let mut allowed = FixedBitSet::with_capacity(objects.len());
            for &c in &candidates {
                allowed.insert(c as usize);
            }

            Ok(Parameter {
                name: typed.value().to_string(),
                candidates,
                allowed,
            })
        })
        .collect()
}

/// The add and delete patterns of `action`'s effects.
///
/// Equality effects are dropped; numeric and object fluent effects are ignored, as in the
/// grounder.
///
/// # Errors
///
/// Returns [`MiniplanError::Unsupported`] for `when` and `forall` effects and function
/// terms, and the errors of [`Scope::pattern`].
fn lift_effects(
    action: &ActionDefinition,
    scope: &Scope<'_>,
) -> Result<(Vec<AtomPattern>, Vec<AtomPattern>), MiniplanError> {
    let mut add = Vec::new();
    let mut del = Vec::new();
    let Some(effects) = action.effect() else {
        return Ok((add, del));
    };

    for effect in effects {
        let (pred, target) = match effect {
            ConditionalEffect::Effect(PrimitiveEffect::AtomicFormula(
                AtomicFormula::Predicate(pred),
            )) => (pred, &mut add),
            ConditionalEffect::Effect(PrimitiveEffect::NotAtomicFormula(
                AtomicFormula::Predicate(pred),
            )) => (pred, &mut del),
            ConditionalEffect::Effect(_) => continue,
            ConditionalEffect::Forall(_) | ConditionalEffect::When(_) => {
                let name = action.symbol().to_string();
                return Err(MiniplanError::Unsupported(format!(
                    "conditional or quantified effect of `{name}` in lifted planning"
                )));
            }
        };

        target.push(scope.pattern(pred)?);
    }

    Ok((add, del))
}

/// The order in which to join `pre_pos`: repeatedly the atom that binds the fewest new
/// parameters, static atoms first among equals, then declaration order.
fn join_order(pre_pos: &[AtomPattern], predicates: &[Predicate]) -> Vec<usize> {
    let mut bound = FxHashSet::default();
    let mut remaining: Vec<usize> = (0..pre_pos.len()).collect();
    let mut order = Vec::with_capacity(pre_pos.len());

    while !remaining.is_empty() {
        let new_params = |i: &usize| {
            pre_pos[*i]
                .args
                .iter()
                .filter(|a| matches!(a, Arg::Param(p) if !bound.contains(p)))
                .count()
        };
        let (pos, &next) = remaining
            .iter()
            .enumerate()
            .min_by_key(|(_, i)| {
                (
                    new_params(i),
                    predicates[pre_pos[**i].predicate].fluent,
                    **i,
                )
            })
            .expect("remaining is not empty");
        remaining.remove(pos);

        for arg in &pre_pos[next].args {
            if let Arg::Param(p) = arg {
                bound.insert(*p);
            }
        }

        order.push(next);
    }

    order
}
