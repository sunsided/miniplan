//! Lifted planning: search over states of a [`LiftedTask`] whose successors are generated
//! from the action schemas per state, without grounding the task first.
//!
//! The grounder ([`ground`](crate::ground::ground)) instantiates every action for every
//! typed binding up front. A lifted task keeps the schemas and finds the applicable actions
//! of a state by joining each schema's precondition atoms against the atoms true in it
//! (Corrêa et al., ICAPS 2020). That avoids the up-front blowup on tasks with many objects
//! or high-arity actions, at the price of a slower successor generator.
//!
//! [`lift`] reads PDDL exactly as the grounder does, so plans of lifted and grounded
//! planners are interchangeable and use the same operator names.
//!
//! ```mermaid
//! flowchart LR
//!     pddl[Domain + Problem] --> lift
//!     lift --> task[LiftedTask]
//!     task --> succ[for_each_applicable: join per schema]
//!     succ --> apply[apply: deletes, then adds]
//!     apply --> succ
//! ```

mod relaxed;
mod state;
mod successors;
mod task;
mod translate;

pub use state::LiftedState;
pub use successors::LiftedAction;
pub use task::{
    Arg, AtomPattern, GroundAtom, LiftedTask, ObjectId, Parameter, Predicate, PredicateId, Schema,
};
pub use translate::lift;

pub(crate) use translate::lift_until;

pub(crate) use relaxed::{Aggregate, Exploration};
pub(crate) use successors::instantiate;

#[cfg(test)]
mod tests;
