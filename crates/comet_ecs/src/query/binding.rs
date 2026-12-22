use super::planner::{PlanRef, PlannedColumn, QueryPlanEntry};
use super::query_types::BoundCursor;
use super::{QueryAccess, MAX_QUERY_COMPONENTS, MAX_QUERY_PROJECTIONS};
use super::{QueryData, RowFetch};
use crate::query_target_registry::QueryTargetRegistry;
use crate::{Entity, Scene, Tick};
use std::{collections::HashMap, ptr};

pub(super) struct LazyShared<'a> {
    scene: &'a Scene,
    plan: PlanRef<'a>,
    concrete: bool,
    index: usize,
}

impl<'a> LazyShared<'a> {
    pub(super) fn new(scene: &'a Scene, plan: PlanRef<'a>, concrete: bool) -> Self {
        Self {
            scene,
            plan,
            concrete,
            index: 0,
        }
    }

    pub(super) fn static_strides(&self) -> bool {
        self.plan.static_strides
    }

    pub(super) fn is_concrete(&self) -> bool {
        self.concrete
    }

    #[cfg(feature = "diagnostics")]
    pub(super) fn len(&self) -> usize {
        self.plan.entries.len()
    }

    pub(super) fn remaining_rows(&self) -> usize {
        if self.index == 0 {
            return self.plan.row_count(self.scene);
        }
        self.plan.entries[self.index..]
            .iter()
            .map(|entry| self.scene.archetypes().get(entry.archetype).len())
            .sum()
    }

    pub(super) fn bind_next(&mut self) -> Option<QueryAccess> {
        let index = self.index;
        let entry = self.plan.entries.get(index)?;
        self.index += 1;
        Some(bind_shared_entry(self.scene, entry, self.concrete))
    }

    #[inline(never)]
    fn bind_next_wide<Data: QueryData<'a>>(
        &mut self,
        cursor: &mut BoundCursor<Data::Bound>,
    ) -> Option<()> {
        self.bind_next_contiguous::<Data>(cursor)
    }

    #[inline(always)]
    pub(super) fn bind_next_direct<Data: QueryData<'a>>(
        &mut self,
        cursor: &mut BoundCursor<Data::Bound>,
    ) -> Option<()> {
        if Data::WIDE_FETCH {
            self.bind_next_wide::<Data>(cursor)
        } else {
            self.bind_next_contiguous::<Data>(cursor)
        }
    }

    #[inline(always)]
    fn bind_next_contiguous<Data: QueryData<'a>>(
        &mut self,
        cursor: &mut BoundCursor<Data::Bound>,
    ) -> Option<()> {
        for entry in &self.plan.entries[self.index..] {
            self.index += 1;
            let archetype = unsafe { self.scene.archetypes().get_unchecked(entry.archetype) };
            let len = archetype.len();
            if len == 0 {
                continue;
            }
            let bound = if Data::WIDE_FETCH {
                unsafe {
                    Data::set_cursor::<false>(
                        &mut cursor.columns,
                        archetype,
                        &entry.columns,
                        &entry.amounts,
                        self.scene.query_target_registry(),
                    )
                }
            } else {
                unsafe {
                    Data::set_cursor::<true>(
                        &mut cursor.columns,
                        archetype,
                        &entry.columns,
                        &entry.amounts,
                        self.scene.query_target_registry(),
                    )
                }
            };
            bound.expect("contiguous column binding");
            cursor.rows = 0..len;
            return Some(());
        }
        None
    }

    #[inline(always)]
    pub(super) fn bind_next_cursor<Data: QueryData<'a>>(
        &mut self,
        cursor: &mut BoundCursor<Data::Bound>,
        accesses: &mut Vec<QueryAccess>,
    ) -> Option<()> {
        while let Some(entry) = self.plan.entries.get(self.index) {
            self.index += 1;
            let archetype = self.scene.archetypes().get(entry.archetype);
            let len = archetype.len();
            if len == 0 {
                continue;
            }
            let registry = self.scene.query_target_registry();
            let columns = &mut cursor.columns;
            let bound = if self.concrete {
                unsafe {
                    Data::set_cursor::<true>(
                        columns,
                        archetype,
                        &entry.columns,
                        &entry.amounts,
                        registry,
                    )
                }
            } else {
                unsafe {
                    Data::set_cursor::<false>(
                        columns,
                        archetype,
                        &entry.columns,
                        &entry.amounts,
                        registry,
                    )
                }
            };
            if bound.is_some() {
                cursor.rows = 0..len;
            } else {
                let access = bind_shared_entry(self.scene, entry, self.concrete);
                if let Some(current) = accesses.first_mut() {
                    *current = access;
                } else {
                    accesses.push(access);
                }
            }
            return Some(());
        }
        None
    }
}

fn bind_casters(
    entry: &QueryPlanEntry,
    registry: &QueryTargetRegistry,
) -> (
    [Option<crate::QueryCaster>; MAX_QUERY_COMPONENTS],
    bool,
    bool,
) {
    let mut casters = [None; MAX_QUERY_COMPONENTS];
    let mut has_casters = false;
    let mut per_row = false;
    for (slot, column) in entry.columns.iter().enumerate() {
        if let Some(id) = column.and_then(|column| column.caster) {
            let caster = registry.caster(id);
            casters[slot] = Some(caster.caster);
            has_casters = true;
            per_row |= !caster.contiguous;
        }
    }
    (casters, has_casters, per_row)
}

fn query_access(
    entities: *const Entity,
    columns: [*mut comet_structs::Column; MAX_QUERY_COMPONENTS],
    entry: &QueryPlanEntry,
    registry: &QueryTargetRegistry,
    concrete: bool,
    dense_change_state: super::DenseChangeState,
    spawn_ticks: *const HashMap<Entity, Tick>,
    component_event_tick: Tick,
    len: usize,
) -> QueryAccess {
    let (casters, has_casters, per_row) = if concrete {
        ([None; MAX_QUERY_COMPONENTS], false, false)
    } else {
        bind_casters(entry, registry)
    };

    let mut amounts = [0; MAX_QUERY_PROJECTIONS];
    let amount_count = entry.amounts.len();
    amounts[..amount_count].copy_from_slice(&entry.amounts);
    QueryAccess {
        entities,
        columns,
        component_columns: entry
            .columns
            .map(|column| column.map(PlannedColumn::column)),
        casters,
        has_casters,
        per_row,
        amounts,
        amount_count,
        dense_change_state,
        spawn_ticks,
        component_event_tick,
        filter: entry.filter.clone(),
        len,
        full_len: len,
        row: 0,
    }
}

pub(super) fn bind_query_plan(
    scene: &Scene,
    plan: &[QueryPlanEntry],
    concrete: bool,
) -> Vec<QueryAccess> {
    plan.iter()
        .map(|entry| bind_shared_entry(scene, entry, concrete))
        .collect()
}

fn bind_shared_entry(scene: &Scene, entry: &QueryPlanEntry, concrete: bool) -> QueryAccess {
    let archetype = scene.archetypes().get(entry.archetype);
    let mut columns = [ptr::null_mut(); MAX_QUERY_COMPONENTS];
    for (slot, column) in entry.columns.iter().copied().enumerate() {
        if let Some(column) = column {
            columns[slot] =
                archetype.column(column.column()) as *const comet_structs::Column as *mut _;
        }
    }
    query_access(
        archetype.entities().as_ptr(),
        columns,
        entry,
        scene.query_target_registry(),
        concrete,
        super::DenseChangeState::from_shared(archetype.component_change_tracking()),
        scene.query_spawn_ticks(),
        scene.component_event_tick(),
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

pub(super) struct LazyMut<'a> {
    archetypes: *mut crate::archetypes::Archetype,
    plan: PlanRef<'a>,
    registry: &'a QueryTargetRegistry,
    spawn_ticks: &'a HashMap<Entity, Tick>,
    tick: Tick,
    index: usize,
    marker: std::marker::PhantomData<&'a mut crate::archetypes::Archetype>,
}

impl<'a> LazyMut<'a> {
    pub(super) fn new(scene: &'a mut Scene, plan: PlanRef<'a>) -> Self {
        let (archetypes, spawn_ticks, tick, registry) = scene.query_parts_mut();
        Self {
            archetypes: archetypes.as_mut_ptr(),
            plan,
            registry,
            spawn_ticks,
            tick,
            index: 0,
            marker: std::marker::PhantomData,
        }
    }

    pub(super) fn remaining_rows(&self) -> usize {
        self.plan.entries[self.index..]
            .iter()
            .map(|entry| unsafe { (*self.archetypes.add(entry.archetype.index())).len() })
            .sum()
    }

    #[cfg(feature = "diagnostics")]
    pub(super) fn len(&self) -> usize {
        self.plan.entries.len()
    }

    #[inline(never)]
    pub(super) fn bind_next<Data: QueryData<'a>>(
        &mut self,
        cursor: &mut BoundCursor<Data::Bound>,
    ) -> Option<()> {
        for entry in &self.plan.entries[self.index..] {
            self.index += 1;
            let archetype = unsafe { &mut *self.archetypes.add(entry.archetype.index()) };
            if archetype.is_empty() {
                continue;
            }
            let binding = MutableBinding::new(archetype);
            let mut columns = [ptr::null_mut(); MAX_QUERY_COMPONENTS];
            for (slot, column) in entry.columns.iter().copied().enumerate() {
                if let Some(column) = column {
                    columns[slot] = unsafe { binding.columns.add(column.column().index()) };
                }
            }
            let mut access = query_access(
                binding.entities,
                columns,
                entry,
                self.registry,
                true,
                binding.changes,
                self.spawn_ticks,
                self.tick,
                binding.len,
            );
            cursor.columns = unsafe { Data::bind::<true>(&mut RowFetch::new(&mut access, 0)) };
            cursor.rows = 0..binding.len;
            return Some(());
        }
        None
    }
}

pub(super) fn bind_query_plan_mut(
    scene: &mut Scene,
    plan: &[QueryPlanEntry],
    concrete: bool,
) -> Vec<QueryAccess> {
    let (archetypes, spawn_ticks, component_event_tick, registry) = scene.query_parts_mut();
    let spawn_ticks = spawn_ticks as *const _;
    let mut accesses = Vec::with_capacity(plan.len());
    let mut bindings = std::collections::HashMap::new();

    for entry in plan {
        let binding = if !concrete {
            *bindings
                .entry(entry.archetype)
                .or_insert_with(|| MutableBinding::new(archetypes.get_mut(entry.archetype)))
        } else {
            MutableBinding::new(archetypes.get_mut(entry.archetype))
        };
        let mut columns = [ptr::null_mut(); MAX_QUERY_COMPONENTS];
        for (slot, column) in entry.columns.iter().copied().enumerate() {
            if let Some(column) = column {
                columns[slot] = unsafe { binding.columns.add(column.column().index()) };
            }
        }
        accesses.push(query_access(
            binding.entities,
            columns,
            entry,
            registry,
            concrete,
            binding.changes,
            spawn_ticks,
            component_event_tick,
            binding.len,
        ));
    }
    accesses
}
