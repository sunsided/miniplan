//! Type hierarchy, object extraction and parameter binding enumeration.
//!
//! Everything here works on PDDL type *names*. An untyped item has type `object`, and an
//! `(either a b)` type is rejected.

use indexmap::IndexMap;
use pddl::{Domain, Problem, Type, Typed, Variable};

use crate::error::MiniplanError;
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
///
/// # Errors
///
/// Returns the error of [`type_to_string`] for a supertype.
pub(crate) fn extract_types(domain: &Domain) -> Result<TypeHierarchy, MiniplanError> {
    let mut hierarchy = TypeHierarchy::new();
    hierarchy.add_type("object".to_owned(), None);

    for typed_name in domain.types().iter() {
        let name = typed_name.value().to_string();
        let supertype = type_to_string(typed_name.type_())?;
        let supertype = if supertype == name {
            None
        } else {
            Some(supertype)
        };
        hierarchy.add_type(name, supertype);
    }

    Ok(hierarchy)
}

/// Collects all objects: the domain's `:constants` followed by the problem's
/// `:objects`.
///
/// Order is first-declaration order and duplicates are dropped; when a name is
/// declared twice, the type of its first declaration wins. The order matters
/// because it fixes the order of grounded facts and operators.
///
/// # Errors
///
/// Returns the error of [`type_to_string`] for an object's type.
pub(crate) fn extract_objects(
    domain: &Domain,
    problem: &Problem,
) -> Result<Vec<Object>, MiniplanError> {
    let mut objects: IndexMap<String, String> = IndexMap::new();
    let declarations = domain.constants().iter().chain(problem.objects().iter());

    for typed_name in declarations {
        let name = typed_name.value().to_string();
        let type_name = type_to_string(typed_name.type_())?;
        objects.entry(name).or_insert(type_name);
    }

    Ok(objects
        .into_iter()
        .map(|(name, type_name)| Object { name, type_name })
        .collect())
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

/// Visits the assignments of objects to the typed `params` that `admits` accepts.
///
/// `params` holds `(variable, type name)` pairs. The order is lexicographic by object, with
/// the last parameter varying fastest. No parameters yield one empty binding; a parameter
/// without matching objects yields no bindings at all.
///
/// `admits` sees each partial binding right after its last parameter is bound. If it
/// returns `false`, no binding that starts this way is visited.
///
/// # Errors
///
/// Stops at the first error of `admits` or `visit` and returns it.
pub(super) fn visit_bindings<E>(
    params: &[(String, String)],
    objects: &[Object],
    types: &TypeHierarchy,
    admits: impl Fn(&[Binding]) -> Result<bool, E>,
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
/// Returns the first error of `admits` or `visit`.
fn extend_binding<E>(
    params: &[(String, String)],
    candidates: &[Vec<&str>],
    binding: &mut Vec<Binding>,
    admits: &impl Fn(&[Binding]) -> Result<bool, E>,
    visit: &mut impl FnMut(&[Binding]) -> Result<(), E>,
) -> Result<(), E> {
    let position = binding.len();
    let Some((name, _)) = params.get(position) else {
        return visit(binding);
    };

    for object in &candidates[position] {
        binding.push((name.clone(), (*object).to_owned()));
        if admits(binding)? {
            extend_binding(params, candidates, binding, admits, visit)?;
        }

        binding.pop();
    }

    Ok(())
}

/// Converts a PDDL type to its name. An empty `either` becomes `object`.
///
/// # Errors
///
/// Returns [`MiniplanError::Unsupported`] for an `(either a b ...)` of several types:
/// keeping only one of them would hide the objects of the others.
pub(crate) fn type_to_string(t: &Type) -> Result<String, MiniplanError> {
    match t {
        Type::Exactly(pt) => Ok(pt.to_string()),
        Type::EitherOf(pts) => match pts.as_slice() {
            [] => Ok("object".to_owned()),
            [only] => Ok(only.to_string()),
            _ => {
                let names: Vec<String> = pts.iter().map(ToString::to_string).collect();
                Err(MiniplanError::Unsupported(format!(
                    "type `(either {})`",
                    names.join(" ")
                )))
            }
        },
    }
}

/// Converts typed variables into `(variable, type name)` pairs.
///
/// # Errors
///
/// Returns the error of [`type_to_string`] for a variable's type.
pub(crate) fn typed_params(
    vars: &[Typed<Variable>],
) -> Result<Vec<(String, String)>, MiniplanError> {
    vars.iter()
        .map(|tv| Ok((tv.value().to_string(), type_to_string(tv.type_())?)))
        .collect()
}
