//! Finds groups of facts of which at most one holds in any reachable state.
//!
//! Follows the invariant synthesis of Helmert (2009). A candidate combines predicates, such as
//! `at(?p, _)` and `in(?p, _)`, and claims that for every value of `?p` at most one of these
//! facts holds. It is an invariant if the initial state agrees and every operator that adds
//! such a fact also requires and deletes one. A candidate that fails is extended by a
//! predicate the failing operator deletes, and tried again.
//!
//! Unlike the original, candidates are checked against the grounded operators, which needs no
//! reasoning about variables.

use std::collections::VecDeque;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::task::{self, State, Task};

/// How many candidates are checked at most. Bounds the time on tasks with many predicates.
const MAX_CANDIDATES: usize = 300;

/// How many add effects are looked at in all checks together. Bounds the time on tasks with
/// many operators.
const MAX_WORK: usize = 20_000_000;

/// A fact with interned names.
struct Atom {
    /// The number of the predicate.
    predicate: usize,
    /// The numbers of the argument objects.
    args: Vec<usize>,
}

/// One predicate of a candidate.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Part {
    /// The number of the predicate.
    predicate: usize,
    /// The argument positions that hold the candidate's parameters, in parameter order. At
    /// most one position is missing: its argument may take any value.
    params: Vec<usize>,
}

/// A possible invariant: for every parameter tuple, at most one fact of its parts holds.
/// Sorted, with each predicate at most once and the same number of parameters in every part.
type Candidate = Vec<Part>;

/// One add effect of an operator.
struct Add {
    /// The fact it adds.
    fact: usize,
    /// Whether that fact is certain to hold before, so that adding it changes nothing.
    held_before: bool,
    /// The facts that are certain to hold before, and that are deleted when this effect fires.
    replaced: Vec<usize>,
}

/// What the check of an operator needs to know about it.
struct Changes {
    /// The positive preconditions.
    pre: Vec<usize>,
    /// The add effects, conditional ones included.
    adds: Vec<Add>,
}

/// The outcome of checking a candidate.
enum Verdict {
    /// Every operator keeps the number of true facts of a group at one or below.
    Invariant,
    /// Some operator breaks the candidate; the extensions that might repair it.
    Broken(Vec<Candidate>),
}

/// Groups of at least two facts of `task` of which at most one holds in any reachable state.
/// A fact can be in several groups.
pub(super) fn groups(task: &Task) -> Vec<Vec<usize>> {
    let search = Synthesis::new(task);
    let mut queue: VecDeque<Candidate> = search.initial_candidates().into();
    let mut seen: FxHashSet<Candidate> = queue.iter().cloned().collect();
    let mut groups = Vec::new();
    let mut work = 0;

    for _ in 0..MAX_CANDIDATES {
        let Some(candidate) = queue.pop_front() else {
            break;
        };

        let instances = search.instances(&candidate);
        match search.check(&candidate, &instances, &mut work) {
            Verdict::Invariant => groups.extend(instances.at_most_one_in(&task.init)),
            Verdict::Broken(extended) => {
                queue.extend(extended.into_iter().filter(|c| seen.insert(c.clone())));
            }
        }

        if work > MAX_WORK {
            break;
        }
    }

    groups
}

/// The groups of facts a candidate stands for, one per parameter tuple.
struct Instances {
    /// The facts of each group.
    members: Vec<Vec<usize>>,
    /// The group of each fact, `None` if the candidate does not cover it.
    group_of: Vec<Option<usize>>,
}

impl Instances {
    /// The groups with at least two facts of which at most one holds in `init`.
    fn at_most_one_in(self, init: &State) -> impl Iterator<Item = Vec<usize>> {
        self.members.into_iter().filter(|members| {
            let holding = members.iter().filter(|&&fact| init.0.contains(fact));
            members.len() >= 2 && holding.count() <= 1
        })
    }
}

/// The task in the form the candidate checks use.
struct Synthesis {
    /// Every fact of the task, by fact index.
    atoms: Vec<Atom>,
    /// The changes of each operator that adds something.
    changes: Vec<Changes>,
    /// The facts of each predicate.
    facts_of: Vec<Vec<usize>>,
    /// The operators that add a fact of each predicate, as indices into `changes`.
    adders_of: Vec<Vec<usize>>,
}

impl Synthesis {
    /// Prepares the checks for `task`.
    fn new(task: &Task) -> Self {
        let atoms = intern(task);
        let predicates = atoms.iter().map(|atom| atom.predicate + 1).max();
        let mut facts_of = vec![Vec::new(); predicates.unwrap_or(0)];
        for (fact, atom) in atoms.iter().enumerate() {
            facts_of[atom.predicate].push(fact);
        }

        let changes: Vec<Changes> = task.operators.iter().map(Changes::new).collect();
        let mut adders_of = vec![Vec::new(); facts_of.len()];
        for (index, change) in changes.iter().enumerate() {
            for add in &change.adds {
                let adders: &mut Vec<usize> = &mut adders_of[atoms[add.fact].predicate];
                if adders.last() != Some(&index) {
                    adders.push(index);
                }
            }
        }

        Self {
            atoms,
            changes,
            facts_of,
            adders_of,
        }
    }

    /// For each predicate that some operator adds: at most one fact per argument tuple, and at
    /// most one per tuple without one of the arguments.
    fn initial_candidates(&self) -> Vec<Candidate> {
        let mut candidates = Vec::new();
        for (predicate, facts) in self.facts_of.iter().enumerate() {
            if self.adders_of[predicate].is_empty() {
                continue;
            }

            let arity = self.atoms[facts[0]].args.len();
            let part = |params: Vec<usize>| vec![Part { predicate, params }];
            candidates.push(part((0..arity).collect()));
            candidates.extend(
                (0..arity).map(|counted| {
                    part((0..arity).filter(|&position| position != counted).collect())
                }),
            );
        }

        candidates
    }

    /// Sorts the facts `candidate` covers by their parameters.
    fn instances(&self, candidate: &Candidate) -> Instances {
        let mut index_of: FxHashMap<Vec<usize>, usize> = FxHashMap::default();
        let mut instances = Instances {
            members: Vec::new(),
            group_of: vec![None; self.atoms.len()],
        };

        for part in candidate {
            for &fact in &self.facts_of[part.predicate] {
                let group = *index_of
                    .entry(self.parameters(part, fact))
                    .or_insert(instances.members.len());
                if group == instances.members.len() {
                    instances.members.push(Vec::new());
                }

                instances.members[group].push(fact);
                instances.group_of[fact] = Some(group);
            }
        }

        instances
    }

    /// The parameter values of `fact` under `part`, whose predicate it has.
    fn parameters(&self, part: &Part, fact: usize) -> Vec<usize> {
        let args = &self.atoms[fact].args;

        part.params.iter().map(|&position| args[position]).collect()
    }

    /// Checks `candidate` against every operator that adds one of its facts. Adds the number
    /// of effects it looked at to `work`.
    fn check(&self, candidate: &Candidate, instances: &Instances, work: &mut usize) -> Verdict {
        for part in candidate {
            for &index in &self.adders_of[part.predicate] {
                let change = &self.changes[index];
                *work += change.adds.len();

                for add in &change.adds {
                    let Some(group) = instances.group_of[add.fact] else {
                        continue;
                    };
                    let in_group = |fact: &usize| instances.group_of[*fact] == Some(group);

                    // The operator needs two facts of the group, so it never applies.
                    if change.pre.iter().filter(|fact| in_group(fact)).count() >= 2 {
                        continue;
                    }

                    let mut added = change.adds.iter().map(|other| other.fact);
                    if added.any(|other| other != add.fact && in_group(&other)) {
                        return Verdict::Broken(Vec::new());
                    }

                    if !add.held_before && !add.replaced.iter().any(in_group) {
                        return Verdict::Broken(self.extensions(candidate, add));
                    }
                }
            }
        }

        Verdict::Invariant
    }

    /// The candidates that cover one more predicate, so that `add` replaces a fact.
    fn extensions(&self, candidate: &Candidate, add: &Add) -> Vec<Candidate> {
        let predicate = self.atoms[add.fact].predicate;
        let covering = candidate.iter().find(|part| part.predicate == predicate);
        let Some(covering) = covering else {
            return Vec::new();
        };
        let wanted = self.parameters(covering, add.fact);

        let mut extended = Vec::new();
        for &fact in &add.replaced {
            let Atom { predicate, args } = &self.atoms[fact];
            let covered = candidate.iter().any(|part| part.predicate == *predicate);
            if covered || args.len() < wanted.len() || args.len() > wanted.len() + 1 {
                continue;
            }

            for params in placements(&wanted, args) {
                let mut candidate = candidate.clone();
                let predicate = *predicate;
                candidate.push(Part { predicate, params });
                candidate.sort_unstable();
                extended.push(candidate);
            }
        }

        extended
    }
}

impl Changes {
    /// Collects the add effects of `op` with the facts they replace.
    fn new(op: &task::Operator) -> Self {
        let pre: Vec<usize> = op.pre_pos.0.ones().collect();
        let mut adds: Vec<Add> = op
            .add
            .0
            .ones()
            .map(|fact| Add {
                fact,
                held_before: op.pre_pos.0.contains(fact),
                replaced: op.pre_pos.0.intersection(&op.del.0).collect(),
            })
            .collect();

        for cond in &op.conditional {
            let mut held = op.pre_pos.0.clone();
            held.union_with(&cond.cond_pos.0);
            let mut deleted = op.del.0.clone();
            deleted.union_with(&cond.del.0);
            adds.extend(cond.add.0.ones().map(|fact| Add {
                fact,
                held_before: held.contains(fact),
                replaced: held.intersection(&deleted).collect(),
            }));
        }

        // Replacing a fact by itself frees nothing.
        for add in &mut adds {
            let fact = add.fact;
            add.replaced.retain(|&replaced| replaced != fact);
        }

        Self { pre, adds }
    }
}

/// Numbers the predicates and objects of the facts of `task`.
///
/// A predicate used with different numbers of arguments gets one number per arity.
fn intern(task: &Task) -> Vec<Atom> {
    let mut predicates: FxHashMap<(&str, usize), usize> = FxHashMap::default();
    let mut objects: FxHashMap<&str, usize> = FxHashMap::default();

    task.facts
        .iter()
        .map(|fact| {
            let next = predicates.len();
            let predicate = *predicates
                .entry((&fact.predicate, fact.args.len()))
                .or_insert(next);
            let args = fact.args.iter().map(|arg| {
                let next = objects.len();
                *objects.entry(arg).or_insert(next)
            });

            Atom {
                predicate,
                args: args.collect(),
            }
        })
        .collect()
}

/// All ways to find the values `wanted` at different positions of `args`.
fn placements(wanted: &[usize], args: &[usize]) -> Vec<Vec<usize>> {
    let mut placements = vec![Vec::new()];
    for value in wanted {
        placements = placements
            .iter()
            .flat_map(|chosen: &Vec<usize>| {
                let free = (0..args.len()).filter(|p| args[*p] == *value && !chosen.contains(p));
                free.map(|position| {
                    let mut longer = chosen.clone();
                    longer.push(position);
                    longer
                })
            })
            .collect();
    }

    placements
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::ground::ground;
    use crate::pddl_io::load_combined_str;

    /// The groups of the task in `source`, as sorted lists of `predicate(args)`.
    fn named_groups(source: &str) -> Vec<Vec<String>> {
        let (domain, problem) = load_combined_str(source).expect("source parses");
        let task = ground(&domain, &problem).expect("grounds");
        let name = |fact: usize| {
            let fact = &task.facts[fact];
            format!("{}({})", fact.predicate, fact.args.join(","))
        };

        let mut named: Vec<Vec<String>> = groups(&task)
            .into_iter()
            .map(|group| {
                let mut names: Vec<String> = group.into_iter().map(name).collect();
                names.sort();
                names
            })
            .collect();
        named.sort();
        named.dedup();
        named
    }

    /// A package is in one place or in the truck, across two predicates. The truck is in one
    /// place. Places can hold several things, so they form no group.
    #[test]
    fn finds_groups_across_predicates() {
        let groups = named_groups(
            "(define (domain d) (:predicates (tat ?l) (pat ?p ?l) (in ?p) (road ?a ?b))
               (:action drive :parameters (?a ?b) :precondition (and (tat ?a) (road ?a ?b))
                 :effect (and (not (tat ?a)) (tat ?b)))
               (:action load :parameters (?p ?l) :precondition (and (tat ?l) (pat ?p ?l))
                 :effect (and (not (pat ?p ?l)) (in ?p)))
               (:action drop :parameters (?p ?l) :precondition (and (tat ?l) (in ?p))
                 :effect (and (not (in ?p)) (pat ?p ?l))))
             (define (problem p) (:domain d) (:objects x y l m)
               (:init (tat l) (road l m) (road m l) (pat x l) (pat y l)) (:goal (pat x m)))",
        );
        let packages = groups.iter().filter(|group| group[0].starts_with("in("));

        let truck = groups.iter().find(|group| group[0].starts_with("tat("));
        let truck = truck.expect("the truck has a group");
        assert!(truck.contains(&"tat(l)".to_owned()) && truck.contains(&"tat(m)".to_owned()));
        assert!(
            packages
                .clone()
                .any(|g| g.contains(&"pat(x,l)".to_owned()) && g[0] == "in(x)")
        );
        for group in packages {
            let thing = &group[0][3..4];
            assert!(group.iter().all(|fact| fact.contains(thing)), "{group:?}");
        }
    }

    /// Adding without deleting, adding two facts at once, deleting a fact that need not hold,
    /// and an initial state with two facts all break a group.
    #[test]
    fn rejects_groups_that_can_break() {
        let task = |effect: &str, init: &str| {
            format!(
                "(define (domain d) (:requirements :adl) (:predicates (at ?x) (ok ?x ?y))
                   (:action go :parameters (?x ?y) :precondition (ok ?x ?y) :effect {effect}))
                 (define (problem p) (:domain d) (:objects k l m)
                   (:init {init} (ok k l) (ok l m)) (:goal (at m)))"
            )
        };
        let swap = "(when (at ?x) (and (not (at ?x)) (at ?y)))";

        assert_eq!(named_groups(&task(swap, "(at k)")).len(), 1);
        for (effect, init) in [
            ("(at ?y)", "(at k)"),
            ("(and (not (at ?x)) (at ?y))", "(at k)"),
            (
                "(when (at ?x) (and (not (at ?x)) (at ?y) (at k)))",
                "(at k)",
            ),
            (swap, "(at k) (at l)"),
        ] {
            let groups = named_groups(&task(effect, init));
            assert!(groups.is_empty(), "{effect}, {init}: {groups:?}");
        }
    }
}
