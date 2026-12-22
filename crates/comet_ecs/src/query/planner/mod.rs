use super::predicate::{Predicate, Target, Targets};
use super::query_data::{Projection, ProjectionKind};
use super::{
    QueryData, QueryDiagnostics, QueryFilterSet, QueryId, ResolvedQueryFilter, Selector, Selectors,
    MAX_QUERY_COMPONENTS,
};
use crate::archetypes::Archetype;
use crate::structural_id::{ArchetypeId, ColumnId, ComponentId};
use crate::Scene;
use std::any::TypeId;
use std::collections::{HashMap, HashSet};
use std::mem::{size_of, size_of_val};
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

mod column;
mod plan;
mod construction;

use column::Columns;
pub(crate) use column::PlannedColumn;
use construction::{ConcreteRefresh, Descriptor, PlanVersion, ResolvedComponentProjection};
pub(crate) use plan::CachedPlan;
pub(super) use plan::{PlanRef, QueryPlan, QueryPlanEntry};

fn resolve_entry(filter: ResolvedQueryFilter) -> Option<Option<Arc<ResolvedQueryFilter>>> {
    match filter {
        ResolvedQueryFilter::False => None,
        ResolvedQueryFilter::True => Some(None),
        filter => Some(Some(Arc::new(filter))),
    }
}

pub(super) fn query_plan<'a, Data: QueryData<'a>, Filters: QueryFilterSet>(
    scene: &Scene,
    id: QueryId,
    diagnostics: &mut QueryDiagnostics,
) -> (Arc<QueryPlan>, bool, bool) {
    diagnostics.begin_planning();
    let structure = scene.query_structure_state();
    if let Some(mut cached) = scene.cached_query(id) {
        if compatible(scene, &cached, structure) {
            let changed = cached.structure != structure;
            cached.refresh(scene, structure, diagnostics);
            if changed {
                scene.cache_query(id, cached.clone());
            }
            let (plan, concrete, unfiltered) = cached.execution();
            return (plan.clone(), concrete, unfiltered);
        }
        scene.remove_cached_query(id);
    }
    let cached = build_plan::<Data, Filters>(scene, structure, diagnostics);
    let (plan, concrete, unfiltered) = cached.execution();
    let execution = (plan.clone(), concrete, unfiltered);
    if scene.cache_query(id, cached) {
        diagnostics.query_state_eviction();
    }
    execution
}

pub(super) fn build_plan<'a, Data: QueryData<'a>, Filters: QueryFilterSet>(
    scene: &Scene,
    structure: PlanVersion,
    diagnostics: &mut QueryDiagnostics,
) -> CachedPlan {
    diagnostics.query_state_miss();
    let (descriptor, mut plan, concrete, fallback_reason) =
        Descriptor::new::<Filters>(scene, Data::projections());
    let is_concrete = concrete.is_some();
    diagnostics.route(
        if concrete.is_some() {
            "concrete"
        } else {
            "expanded"
        },
        fallback_reason,
    );
    let _combinations = if is_concrete {
        descriptor.concrete_entries(scene, 0, &mut plan, diagnostics);
        0
    } else {
        diagnostics.cache_miss();
        descriptor.expanded_entries(scene, &mut plan, diagnostics)
    };
    let unfiltered = plan.entries.iter().all(|entry| entry.filter.is_none());
    CachedPlan {
        plan: Arc::new(plan),
        concrete: concrete.map(|dependencies| {
            Arc::new(ConcreteRefresh {
                descriptor,
                dependencies,
            })
        }),
        structure,
        unfiltered,
        #[cfg(feature = "diagnostics")]
        fallback_reason,
        #[cfg(feature = "diagnostics")]
        combinations: _combinations,
    }
}

fn compatible(scene: &Scene, cached: &CachedPlan, structure: PlanVersion) -> bool {
    if cached.structure == structure {
        return true;
    }
    let Some(concrete) = &cached.concrete else {
        return false;
    };
    cached.structure.0 == structure.0
        || concrete.dependencies.iter().all(|&(type_id, component)| {
            scene.component_id(type_id) == Some(component)
                && matches!(
                    scene.query_targets(type_id), [target] if target.component_type == type_id
                )
        })
}
