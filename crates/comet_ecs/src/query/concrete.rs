use super::{
    ConcreteQuerySpec, QueryAccess, QueryDiagnostics, ResolvedQueryFilter, MAX_QUERY_COMPONENTS,
};
use crate::structural_id::{ArchetypeId, ColumnId};
use crate::{Scene, Tick};
use std::ptr;

struct ConcreteQueryPlanEntry {
    archetype: ArchetypeId,
    columns: [Option<ColumnId>; MAX_QUERY_COMPONENTS],
}

struct ConcreteQueryPlan {
    entries: Vec<ConcreteQueryPlanEntry>,
}

fn matches_spec(archetype: &crate::archetypes::Archetype, spec: &ConcreteQuerySpec) -> bool {
    spec.components[..spec.component_count]
        .iter()
        .flatten()
        .all(|component| archetype.set().contains(component.component_id))
        && spec.with[..spec.with_count]
            .iter()
            .flatten()
            .all(|component| archetype.set().contains(*component))
        && spec.without[..spec.without_count]
            .iter()
            .flatten()
            .all(|component| !archetype.set().contains(*component))
}

fn push_plan_entry(
    archetype_id: ArchetypeId,
    archetype: &crate::archetypes::Archetype,
    spec: &ConcreteQuerySpec,
    diagnostics: &mut QueryDiagnostics,
    entries: &mut Vec<ConcreteQueryPlanEntry>,
) {
    diagnostics.inspect_archetype();
    if !matches_spec(archetype, spec) {
        diagnostics.filtered_access();
        return;
    }

    let mut columns = [None; MAX_QUERY_COMPONENTS];
    for (slot, component) in spec.components[..spec.component_count]
        .iter()
        .flatten()
        .enumerate()
    {
        columns[slot] = Some(
            archetype
                .component_column_id(component.component_id)
                .expect("concrete query component is missing its archetype column"),
        );
    }
    entries.push(ConcreteQueryPlanEntry {
        archetype: archetype_id,
        columns,
    });
}

fn build_plan(
    scene: &Scene,
    spec: &ConcreteQuerySpec,
    diagnostics: &mut QueryDiagnostics,
) -> ConcreteQueryPlan {
    let mut entries = Vec::new();
    if let Some(anchor) = spec.anchor() {
        let candidates = scene.archetypes().archetypes_with(anchor);
        entries.reserve(candidates.len());
        for &archetype_id in candidates {
            push_plan_entry(
                archetype_id,
                scene.archetypes().get(archetype_id),
                spec,
                diagnostics,
                &mut entries,
            );
        }
    } else {
        entries.reserve(scene.archetypes().len());
        for (archetype_id, archetype) in scene.archetypes().iter_with_ids() {
            push_plan_entry(archetype_id, archetype, spec, diagnostics, &mut entries);
        }
    }
    diagnostics.planned_combinations(entries.len());
    ConcreteQueryPlan { entries }
}

fn component_types(spec: &ConcreteQuerySpec) -> [Option<std::any::TypeId>; MAX_QUERY_COMPONENTS] {
    let mut component_types = [None; MAX_QUERY_COMPONENTS];
    for (slot, component) in spec.components[..spec.component_count]
        .iter()
        .flatten()
        .enumerate()
    {
        component_types[slot] = Some(component.type_id);
    }
    component_types
}

fn query_access(
    entities: *const crate::Entity,
    columns: [*mut comet_structs::Column; MAX_QUERY_COMPONENTS],
    component_types: [Option<std::any::TypeId>; MAX_QUERY_COMPONENTS],
    casters: [Option<crate::QueryCaster>; MAX_QUERY_COMPONENTS],
    change_state: *mut std::collections::HashMap<
        (u32, std::any::TypeId),
        crate::component_changes::ComponentChangeState,
    >,
    spawn_ticks: *const std::collections::HashMap<crate::Entity, Tick>,
    component_event_tick: Tick,
    len: usize,
) -> QueryAccess {
    QueryAccess {
        entities,
        columns,
        component_types,
        casters,
        amounts: None,
        change_state,
        spawn_ticks,
        component_event_tick,
        filter: ResolvedQueryFilter::True,
        len,
        row: 0,
    }
}

pub(crate) fn build_concrete_query_accesses(
    scene: &Scene,
    spec: &ConcreteQuerySpec,
    diagnostics: &mut QueryDiagnostics,
) -> Vec<QueryAccess> {
    let plan = build_plan(scene, spec, diagnostics);
    let change_state = scene.query_change_state() as *const _ as *mut _;
    let spawn_ticks = scene.query_spawn_ticks() as *const _;
    let component_event_tick = scene.component_event_tick();
    let component_types = component_types(spec);
    let casters = [None; MAX_QUERY_COMPONENTS];
    let mut accesses = Vec::with_capacity(plan.entries.len());

    for entry in plan.entries {
        let archetype = scene.archetypes().get(entry.archetype);
        let mut columns = [ptr::null_mut(); MAX_QUERY_COMPONENTS];
        for (slot, column) in entry.columns.into_iter().enumerate() {
            if let Some(column) = column {
                columns[slot] = archetype.column(column) as *const comet_structs::Column as *mut _;
            }
        }
        accesses.push(query_access(
            archetype.entities().as_ptr(),
            columns,
            component_types,
            casters,
            change_state,
            spawn_ticks,
            component_event_tick,
            archetype.len(),
        ));
    }
    accesses
}

pub(crate) fn build_concrete_query_accesses_mut(
    scene: &mut Scene,
    spec: &ConcreteQuerySpec,
    diagnostics: &mut QueryDiagnostics,
) -> Vec<QueryAccess> {
    let plan = build_plan(scene, spec, diagnostics);
    let component_types = component_types(spec);
    let casters = [None; MAX_QUERY_COMPONENTS];
    let (archetypes, change_state, spawn_ticks, component_event_tick) = scene.query_parts_mut();
    let change_state = change_state as *mut _;
    let spawn_ticks = spawn_ticks as *const _;
    let mut accesses = Vec::with_capacity(plan.entries.len());

    for entry in plan.entries {
        let archetype = archetypes.get_mut(entry.archetype);
        let entities = archetype.entities().as_ptr();
        let len = archetype.len();
        let columns_ptr = archetype.columns_mut().as_mut_ptr();
        let mut columns = [ptr::null_mut(); MAX_QUERY_COMPONENTS];
        for (slot, column) in entry.columns.into_iter().enumerate() {
            if let Some(column) = column {
                columns[slot] = unsafe { columns_ptr.add(column.index()) };
            }
        }
        accesses.push(query_access(
            entities,
            columns,
            component_types,
            casters,
            change_state,
            spawn_ticks,
            component_event_tick,
            len,
        ));
    }
    accesses
}
