use super::planner::{PlanCasters, QueryPlan, QueryPlanEntry};
use super::{QueryAccess, ResolvedQueryFilter, MAX_QUERY_COMPONENTS, MAX_QUERY_PROJECTIONS};
use crate::archetypes::{Archetype, Archetypes};
use crate::{Entity, Scene, Tick};
use std::{collections::HashMap, ptr, sync::Arc};

pub(super) struct LazyShared<'a> {
    archetypes: &'a Archetypes,
    spawn_ticks: &'a HashMap<Entity, Tick>,
    component_event_tick: Tick,
    plan: Arc<QueryPlan>,
    index: usize,
}

impl<'a> LazyShared<'a> {
    pub(super) fn new(scene: &'a Scene, plan: Arc<QueryPlan>) -> Self {
        Self {
            archetypes: scene.archetypes(),
            spawn_ticks: scene.query_spawn_ticks(),
            component_event_tick: scene.component_event_tick(),
            plan,
            index: 0,
        }
    }

    pub(super) fn len(&self) -> usize {
        self.plan.entries.len()
    }

    pub(super) fn remaining_rows(&self) -> usize {
        self.plan.entries[self.index..]
            .iter()
            .map(|entry| self.archetypes.get(entry.archetype).len())
            .sum()
    }

    pub(super) fn bind_next(&mut self) -> Option<QueryAccess> {
        let index = self.index;
        let entry = self.plan.entries.get(index)?;
        self.index += 1;
        Some(bind_shared_entry(
            self.archetypes.get(entry.archetype),
            entry,
            self.plan
                .casters
                .get(index)
                .copied()
                .unwrap_or(PlanCasters::DIRECT),
            self.plan.amount_count,
            self.spawn_ticks,
            self.component_event_tick,
        ))
    }
}

fn query_access(
    entities: *const Entity,
    columns: [*mut comet_structs::Column; MAX_QUERY_COMPONENTS],
    component_columns: [Option<crate::structural_id::ColumnId>; MAX_QUERY_COMPONENTS],
    casters: PlanCasters,
    amounts: [usize; MAX_QUERY_PROJECTIONS],
    amount_count: usize,
    dense_change_state: super::DenseChangeState,
    spawn_ticks: *const HashMap<Entity, Tick>,
    component_event_tick: Tick,
    filter: Option<Arc<ResolvedQueryFilter>>,
    len: usize,
) -> QueryAccess {
    QueryAccess {
        entities,
        columns,
        component_columns,
        casters: casters.slots,
        cast_mode: casters.mode,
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
        None => bind_shared(scene, plan, amount_count, |_| PlanCasters::DIRECT),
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
        accesses.push(bind_shared_entry(
            scene.archetypes().get(entry.archetype),
            entry,
            casters(index),
            amount_count,
            spawn_ticks,
            component_event_tick,
        ));
    }
    accesses
}

fn bind_shared_entry(
    archetype: &Archetype,
    entry: &QueryPlanEntry,
    casters: PlanCasters,
    amount_count: usize,
    spawn_ticks: *const HashMap<Entity, Tick>,
    component_event_tick: Tick,
) -> QueryAccess {
    let mut columns = [ptr::null_mut(); MAX_QUERY_COMPONENTS];
    for (slot, column) in entry.columns.iter().copied().enumerate() {
        if let Some(column) = column {
            columns[slot] = archetype.column(column) as *const comet_structs::Column as *mut _;
        }
    }
    query_access(
        archetype.entities().as_ptr(),
        columns,
        entry.columns,
        casters,
        entry.amounts,
        amount_count,
        super::DenseChangeState::from_shared(archetype.component_change_tracking()),
        spawn_ticks,
        component_event_tick,
        entry.filter.clone(),
        archetype.len(),
    )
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
            plan_casters.map_or(PlanCasters::DIRECT, |casters| casters[index]),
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
