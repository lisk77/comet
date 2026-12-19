use crate::component_changes::ComponentChangeState;
use crate::structural_id::ColumnId;
use crate::{Component, Entity, Scene, Tick};
use std::any::TypeId;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::sync::Arc;

use query_data::RowFetch;

mod aggregates;
mod binding;
mod declaration;
mod diagnostics;
mod fetch;
mod filters;
mod iterators;
mod planner;
mod predicate;
mod query_data;
mod query_types;
mod scene_query;
mod selectors;

pub use aggregates::Amount;
pub(crate) use declaration::QueryId;
pub(crate) use diagnostics::QueryDiagnostics;
pub(crate) use fetch::{DenseChangeState, QueryAccess};
pub use filters::{
    Added, AddedAll, AddedAny, AddedAtLeast, AddedAtLeastOf, AddedAtMost, AddedAtMostOf,
    AddedExactly, AddedExactlyOf, AtLeast, AtLeastOf, AtMost, AtMostOf, Changed, ChangedAll,
    ChangedAny, ChangedAtLeast, ChangedAtLeastOf, ChangedAtMost, ChangedAtMostOf, ChangedExactly,
    ChangedExactlyOf, Count, CountOf, Exactly, ExactlyOf, Modified, ModifiedAll, ModifiedAny,
    ModifiedAtLeast, ModifiedAtLeastOf, ModifiedAtMost, ModifiedAtMostOf, ModifiedExactly,
    ModifiedExactlyOf, Not, Or, QueryParam, Spawned, With, WithAll, WithAny, Without, WithoutAll,
    WithoutAny,
};
pub(crate) use filters::{
    QueryFilterExpr, QueryFilterSet, ResolvedQueryFilter, TemporalFilterKind,
};
pub(crate) use planner::CachedPlan;
use query_data::{QueryData, MAX_QUERY_COMPONENTS, MAX_QUERY_PROJECTIONS};
pub use query_data::{QueryItem, QueryShape};
pub use query_types::{Query, QueryState};
pub use selectors::{First, Last, Range, Skip, Take};
use selectors::{Selector, Selectors};

/// Describes data that can be fetched by a read-only query.
pub trait QuerySpec<'a> {
    type Data: QueryItem<'a>;
    type Filters;

    fn build(scene: &'a Scene) -> Query<'a, Self::Data, Self::Filters>;
}

/// Describes data that can be fetched by a query.
pub trait QuerySpecMut<'a> {
    type Data: QueryItem<'a>;
    type Filters;

    fn build(scene: &'a mut Scene) -> Query<'a, Self::Data, Self::Filters>;
}
