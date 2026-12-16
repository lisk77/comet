use super::planner::{PlanCasters, QueryPlanEntry};
use super::{QueryAccess, ResolvedQueryFilter, MAX_QUERY_COMPONENTS, MAX_QUERY_PROJECTIONS};
use crate::{Scene, Tick};
use std::{ptr, sync::Arc};

fn query_access(
    entities: *const crate::Entity,
    columns: [*mut comet_structs::Column; MAX_QUERY_COMPONENTS],
    component_columns: [Option<crate::structural_id::ColumnId>; MAX_QUERY_COMPONENTS],
    casters: [Option<crate::QueryCaster>; MAX_QUERY_COMPONENTS],
    amounts: [usize; MAX_QUERY_PROJECTIONS],
    amount_count: usize,
    dense_change_state: super::DenseChangeState,
    spawn_ticks: *const std::collections::HashMap<crate::Entity, Tick>,
    component_event_tick: Tick,
    filter: Option<Arc<ResolvedQueryFilter>>,
    len: usize,
) -> QueryAccess {
    QueryAccess {
        entities,
        columns,
        component_columns,
        casters,
        amounts,
        amount_count,
        dense_change_state,
        spawn_ticks,
        component_event_tick,
        filter,
        len,
        full_len: len,
        row: 0,
    }
}

pub(super) fn bind_query_plan(
    scene: &Scene,
    plan: &[QueryPlanEntry],
    plan_casters: Option<&[PlanCasters]>,
    amount_count: usize,
) -> Vec<QueryAccess> {
    match plan_casters {
        Some(casters) => bind_shared(scene, plan, amount_count, |index| casters[index]),
        None => bind_shared(scene, plan, amount_count, |_| [None; MAX_QUERY_COMPONENTS]),
    }
}

fn bind_shared(
    scene: &Scene,
    plan: &[QueryPlanEntry],
    amount_count: usize,
    casters: impl Fn(usize) -> PlanCasters,
) -> Vec<QueryAccess> {
    let spawn_ticks = scene.query_spawn_ticks() as *const _;
    let component_event_tick = scene.component_event_tick();
    let mut accesses = Vec::with_capacity(plan.len());

    for (index, entry) in plan.iter().enumerate() {
        let archetype = scene.archetypes().get(entry.archetype);
        let mut columns = [ptr::null_mut(); MAX_QUERY_COMPONENTS];
        for (slot, column) in entry.columns.iter().copied().enumerate() {
            if let Some(column) = column {
                columns[slot] = archetype.column(column) as *const comet_structs::Column as *mut _;
            }
        }
        let dense_change_state =
            super::DenseChangeState::from_shared(archetype.component_change_tracking());
        accesses.push(query_access(
            archetype.entities().as_ptr(),
            columns,
            entry.columns,
            casters(index),
            entry.amounts,
            amount_count,
            dense_change_state,
            spawn_ticks,
            component_event_tick,
            entry.filter.clone(),
            archetype.len(),
        ));
    }
    accesses
}

#[derive(Clone, Copy)]
struct MutableBinding {
    entities: *const crate::Entity,
    columns: *mut comet_structs::Column,
    changes: super::DenseChangeState,
    len: usize,
}

impl MutableBinding {
    fn new(archetype: &mut crate::archetypes::Archetype) -> Self {
        let (entities, columns, changes) = archetype.query_parts_mut();
        Self {
            entities: entities.as_ptr(),
            columns: columns.as_mut_ptr(),
            changes: super::DenseChangeState::from_mut(changes),
            len: entities.len(),
        }
    }
}

pub(super) fn bind_query_plan_mut(
    scene: &mut Scene,
    plan: &[QueryPlanEntry],
    plan_casters: Option<&[PlanCasters]>,
    amount_count: usize,
) -> Vec<QueryAccess> {
    let (archetypes, spawn_ticks, component_event_tick) = scene.query_parts_mut();
    let spawn_ticks = spawn_ticks as *const _;
    let mut accesses = Vec::with_capacity(plan.len());
    let mut bindings = std::collections::HashMap::new();

    for (index, entry) in plan.iter().enumerate() {
        let binding = if plan_casters.is_some() {
            *bindings
                .entry(entry.archetype)
                .or_insert_with(|| MutableBinding::new(archetypes.get_mut(entry.archetype)))
        } else {
            MutableBinding::new(archetypes.get_mut(entry.archetype))
        };
        let mut columns = [ptr::null_mut(); MAX_QUERY_COMPONENTS];
        for (slot, column) in entry.columns.iter().copied().enumerate() {
            if let Some(column) = column {
                columns[slot] = unsafe { binding.columns.add(column.index()) };
            }
        }
        accesses.push(query_access(
            binding.entities,
            columns,
            entry.columns,
            plan_casters.map_or([None; MAX_QUERY_COMPONENTS], |casters| casters[index]),
            entry.amounts,
            amount_count,
            binding.changes,
            spawn_ticks,
            component_event_tick,
            entry.filter.clone(),
            binding.len,
        ));
    }
    accesses
}
