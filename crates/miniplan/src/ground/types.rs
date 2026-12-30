//! Type hierarchy, object extraction and parameter binding enumeration.
//!
//! Everything here works on PDDL type *names*: an `(either a b)` type is
//! collapsed to its first member, and an untyped item has type `object`.

use indexmap::IndexMap;
use pddl::{Domain, Problem, Type, Typed, Variable};

use crate::task::{Object, TypeHierarchy};

/// A variable binding: `(variable name, object name)`, e.g. `("?x", "a")`.
///
/// Variable names keep their leading `?` so they match the `Display` form of
/// `pddl::Variable`.
pub(crate) type Binding = (String, String);

/// Builds the [`TypeHierarchy`] declared in the domain's `:types` section.
///
/// The root type `object` is always registered. A type declared as its own
/// supertype is treated as having no supertype (and so implicitly derives from
/// `object`): some PDDL parsers produce such self-loops for declarations like
/// `(:types location disc peg - location)`, where `location` itself ends up
/// with supertype `location`.
pub(crate) fn extract_types(domain: &Domain) -> TypeHierarchy {
    let mut hierarchy = TypeHierarchy::new();
    hierarchy.add_type("object".to_owned(), None);

    for typed_name in domain.types().iter() {
        let name = typed_name.value().to_string();
        let supertype = type_to_string(typed_name.type_());
        let supertype = if supertype == name {
            None
        } else {
            Some(supertype)
        };
        hierarchy.add_type(name, supertype);
    }

    hierarchy
}

/// Collects all objects: the domain's `:constants` followed by the problem's
/// `:objects`.
///
/// Order is first-declaration order and duplicates are dropped; when a name is
/// declared twice, the type of its first declaration wins. The order matters
/// because it fixes the order of grounded facts and operators.
pub(crate) fn extract_objects(domain: &Domain, problem: &Problem) -> Vec<Object> {
    let mut objects: IndexMap<String, String> = IndexMap::new();
    let declarations = domain.constants().iter().chain(problem.objects().iter());

    for typed_name in declarations {
        let name = typed_name.value().to_string();
        let type_name = type_to_string(typed_name.type_());
        objects.entry(name).or_insert(type_name);
    }

    objects
        .into_iter()
        .map(|(name, type_name)| Object { name, type_name })
        .collect()
}

/// Returns the names of all objects whose type is `type_name` or one of its
/// subtypes, in object order.
pub(crate) fn objects_of_type<'a>(
    objects: &'a [Object],
    type_name: &str,
    types: &'a TypeHierarchy,
) -> Vec<&'a str> {
    objects
        .iter()
        .filter(|o| types.is_subtype_of(&o.type_name, type_name))
        .map(|o| o.name.as_str())
        .collect()
}

/// Enumerates every assignment of objects to the typed `params`.
///
/// `params` holds `(variable, type name)` pairs. The result is the cartesian
/// product of the matching objects in lexicographic order, with the last
/// parameter varying fastest. No parameters yield one empty binding; a
/// parameter without matching objects yields no bindings at all.
pub(super) fn generate_bindings(
    params: &[(String, String)],
    objects: &[Object],
    types: &TypeHierarchy,
) -> Vec<Vec<Binding>> {
    if params.is_empty() {
        return vec![vec![]];
    }

    let param_objects: Vec<Vec<&str>> = params
        .iter()
        .map(|(_, sort)| objects_of_type(objects, sort, types))
        .collect();
    let counts: Vec<usize> = param_objects.iter().map(Vec::len).collect();

    let mut results = Vec::new();
    if counts.contains(&0) {
        return results;
    }

    let mut indices = vec![0usize; params.len()];
    loop {
        let binding: Vec<Binding> = params
            .iter()
            .enumerate()
            .map(|(i, (name, _))| (name.clone(), param_objects[i][indices[i]].to_owned()))
            .collect();
        results.push(binding);

        if !advance_odometer(&mut indices, &counts) {
            return results;
        }
    }
}

/// Visits the assignments of objects to the typed `params` that `admits` accepts, in the
/// order of [`generate_bindings`].
///
/// `admits` sees each partial binding right after its last parameter is bound. If it
/// returns `false`, no binding that starts this way is visited.
///
/// # Errors
///
/// Stops at the first error of `visit` and returns it.
pub(super) fn visit_bindings<E>(
    params: &[(String, String)],
    objects: &[Object],
    types: &TypeHierarchy,
    admits: impl Fn(&[Binding]) -> bool,
    mut visit: impl FnMut(&[Binding]) -> Result<(), E>,
) -> Result<(), E> {
    let candidates: Vec<Vec<&str>> = params
        .iter()
        .map(|(_, sort)| objects_of_type(objects, sort, types))
        .collect();
    let mut binding = Vec::with_capacity(params.len());

    extend_binding(params, &candidates, &mut binding, &admits, &mut visit)
}

/// Binds the first unbound parameter to each of its `candidates` in turn, then the rest.
///
/// `binding` holds the parameters bound so far and is unchanged on success. The recursion
/// is as deep as the action has parameters.
///
/// # Errors
///
/// Returns the first error of `visit`.
fn extend_binding<E>(
    params: &[(String, String)],
    candidates: &[Vec<&str>],
    binding: &mut Vec<Binding>,
    admits: &impl Fn(&[Binding]) -> bool,
    visit: &mut impl FnMut(&[Binding]) -> Result<(), E>,
) -> Result<(), E> {
    let position = binding.len();
    let Some((name, _)) = params.get(position) else {
        return visit(binding);
    };

    for object in &candidates[position] {
        binding.push((name.clone(), (*object).to_owned()));
        if admits(binding) {
            extend_binding(params, candidates, binding, admits, visit)?;
        }

        binding.pop();
    }

    Ok(())
}

/// Advances `indices` to the next combination, like an odometer whose digit
/// `i` counts up to `limits[i]` (exclusive) with the last digit fastest.
///
/// Returns `false` once every combination has been visited; `indices` is then
/// all zeros again. `indices` must not be empty and every limit must be
/// positive.
pub(super) fn advance_odometer(indices: &mut [usize], limits: &[usize]) -> bool {
    for idx in (0..indices.len()).rev() {
        indices[idx] += 1;
        if indices[idx] < limits[idx] {
            return true;
        }

        indices[idx] = 0;
    }

    false
}

/// Converts a PDDL type to its name.
///
/// `(either a b ...)` collapses to its first member `a`; an empty `either`
/// becomes `object`.
pub(crate) fn type_to_string(t: &Type) -> String {
    match t {
        Type::Exactly(pt) => pt.to_string(),
        Type::EitherOf(pts) => pts
            .first()
            .map_or_else(|| "object".to_owned(), std::string::ToString::to_string),
    }
}

/// Converts typed variables into `(variable, type name)` pairs.
pub(crate) fn typed_params(vars: &[Typed<Variable>]) -> Vec<(String, String)> {
    vars.iter()
        .map(|tv| (tv.value().to_string(), type_to_string(tv.type_())))
        .collect()
}
