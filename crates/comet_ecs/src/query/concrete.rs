use super::{
    ConcreteQuerySpec, QueryAccess, QueryDiagnostics, QueryId, ResolvedQueryFilter,
    MAX_QUERY_COMPONENTS, MAX_QUERY_PROJECTIONS,
};
use crate::query_plan_cache::{CachedConcreteQuery, QueryPlanEntry};
use crate::structural_id::ArchetypeId;
use crate::{Scene, Tick};
use std::ptr;
use std::sync::Arc;

fn matches_components(archetype: &crate::archetypes::Archetype, spec: &ConcreteQuerySpec) -> bool {
    spec.components[..spec.component_count]
        .iter()
        .flatten()
        .filter(|projection| projection.required)
        .all(|projection| {
            archetype
                .set()
                .contains(projection.requirement.component_id)
        })
}

fn push_plan_entry(
    archetype_id: ArchetypeId,
    archetype: &crate::archetypes::Archetype,
    spec: &ConcreteQuerySpec,
    diagnostics: &mut QueryDiagnostics,
    entries: &mut Vec<QueryPlanEntry>,
) {
    diagnostics.inspect_archetype();
    if !matches_components(archetype, spec) {
        diagnostics.filtered_access();
        return;
    }
    let filter = match spec.predicate.resolve(archetype.set()) {
        ResolvedQueryFilter::False => {
            diagnostics.filtered_access();
            return;
        }
        ResolvedQueryFilter::True => None,
        filter => Some(Arc::new(filter)),
    };

    let mut columns = [None; MAX_QUERY_COMPONENTS];
    for (slot, projection) in spec.components[..spec.component_count]
        .iter()
        .flatten()
        .enumerate()
    {
        let column = archetype.component_column_id(projection.requirement.component_id);
        columns[slot] = if projection.required {
            Some(column.expect("concrete query component is missing its archetype column"))
        } else {
            column
        };
    }
    let mut amounts = [0; MAX_QUERY_PROJECTIONS];
    for (slot, requirement) in spec.amounts[..spec.amount_count]
        .iter()
        .flatten()
        .enumerate()
    {
        amounts[slot] = usize::from(archetype.set().contains(requirement.component_id));
    }
    entries.push(QueryPlanEntry {
        archetype: archetype_id,
        columns,
        amounts,
        filter,
    });
}

fn append_plan_entries(
    scene: &Scene,
    spec: &ConcreteQuerySpec,
    first_archetype: usize,
    diagnostics: &mut QueryDiagnostics,
    entries: &mut Vec<QueryPlanEntry>,
) {
    let before = entries.len();
    if let Some(anchor) = spec.anchor(scene) {
        for &archetype_id in scene.archetypes().archetypes_with(anchor) {
            if archetype_id.index() < first_archetype {
                continue;
            }
            push_plan_entry(
                archetype_id,
                scene.archetypes().get(archetype_id),
                spec,
                diagnostics,
                entries,
            );
        }
    } else {
        for (archetype_id, archetype) in scene.archetypes().iter_with_ids().skip(first_archetype) {
            push_plan_entry(archetype_id, archetype, spec, diagnostics, entries);
        }
    }
    diagnostics.planned_combinations(entries.len() - before);
}

fn build_plan(
    scene: &Scene,
    spec: &ConcreteQuerySpec,
    diagnostics: &mut QueryDiagnostics,
) -> Arc<[QueryPlanEntry]> {
    let capacity = spec.anchor(scene).map_or_else(
        || scene.archetypes().len(),
        |anchor| scene.archetypes().archetypes_with(anchor).len(),
    );
    let mut entries = Vec::with_capacity(capacity);
    append_plan_entries(scene, spec, 0, diagnostics, &mut entries);
    entries.into()
}

fn dependencies_valid(scene: &Scene, spec: &ConcreteQuerySpec) -> bool {
    spec.requirements().all(|requirement| {
        scene.component_id(requirement.type_id) == Some(requirement.component_id)
            && matches!(
                scene.query_targets(requirement.type_id),
                [target] if target.component_type == requirement.type_id
            )
    })
}

pub(crate) fn cached_concrete_query(
    scene: &Scene,
    query_id: QueryId,
    diagnostics: &mut QueryDiagnostics,
) -> Option<(ConcreteQuerySpec, Arc<[QueryPlanEntry]>)> {
    let Some(mut state) = scene.cached_concrete_query(query_id) else {
        diagnostics.query_state_miss();
        return None;
    };
    let (
        component_registry_generation,
        archetype_generation,
        archetype_rebuild_generation,
        archetype_count,
    ) = scene.query_structure_state();

    if component_registry_generation != state.component_registry_generation
        && !dependencies_valid(scene, &state.spec)
    {
        scene.remove_cached_concrete_query(query_id);
        diagnostics.query_state_miss();
        return None;
    }

    let mut refreshed = false;
    let mut rebuilt = false;
    if archetype_rebuild_generation != state.archetype_rebuild_generation
        || archetype_count < state.archetype_count
    {
        state.plan = build_plan(scene, &state.spec, diagnostics);
        rebuilt = true;
    } else if archetype_count > state.archetype_count {
        let mut entries = state.plan.as_ref().to_vec();
        append_plan_entries(
            scene,
            &state.spec,
            state.archetype_count,
            diagnostics,
            &mut entries,
        );
        state.plan = entries.into();
        refreshed = true;
    }

    diagnostics.query_state_hit();
    if rebuilt {
        diagnostics.query_state_rebuild();
    } else if refreshed {
        diagnostics.query_state_refresh();
    }
    diagnostics.declaration(
        query_id,
        state.capabilities,
        state.predicate_scope,
        true,
        state.structural_filters,
    );

    if refreshed
        || rebuilt
        || component_registry_generation != state.component_registry_generation
        || archetype_generation != state.archetype_generation
    {
        state.component_registry_generation = component_registry_generation;
        state.archetype_generation = archetype_generation;
        state.archetype_rebuild_generation = archetype_rebuild_generation;
        state.archetype_count = archetype_count;
        scene.cache_concrete_query(query_id, state.clone());
    }

    Some((state.spec, state.plan))
}

pub(crate) fn build_and_cache_concrete_query(
    scene: &Scene,
    query_id: QueryId,
    spec: ConcreteQuerySpec,
    capabilities: u16,
    predicate_scope: u8,
    structural_filters: usize,
    diagnostics: &mut QueryDiagnostics,
) -> Arc<[QueryPlanEntry]> {
    let plan = build_plan(scene, &spec, diagnostics);
    let (
        component_registry_generation,
        archetype_generation,
        archetype_rebuild_generation,
        archetype_count,
    ) = scene.query_structure_state();
    let evicted = scene.cache_concrete_query(
        query_id,
        CachedConcreteQuery {
            spec,
            plan: plan.clone(),
            capabilities,
            predicate_scope,
            structural_filters,
            component_registry_generation,
            archetype_generation,
            archetype_rebuild_generation,
            archetype_count,
        },
    );
    if evicted {
        diagnostics.query_state_eviction();
    }
    plan
}

fn component_types(spec: &ConcreteQuerySpec) -> [Option<std::any::TypeId>; MAX_QUERY_COMPONENTS] {
    let mut component_types = [None; MAX_QUERY_COMPONENTS];
    for (slot, projection) in spec.components[..spec.component_count]
        .iter()
        .flatten()
        .enumerate()
    {
        component_types[slot] = Some(projection.requirement.type_id);
    }
    component_types
}

fn query_access(
    entities: *const crate::Entity,
    columns: [*mut comet_structs::Column; MAX_QUERY_COMPONENTS],
    component_types: [Option<std::any::TypeId>; MAX_QUERY_COMPONENTS],
    casters: [Option<crate::QueryCaster>; MAX_QUERY_COMPONENTS],
    amounts: [usize; MAX_QUERY_PROJECTIONS],
    amount_count: usize,
    change_state: *mut std::collections::HashMap<
        (u32, std::any::TypeId),
        crate::component_changes::ComponentChangeState,
    >,
    spawn_ticks: *const std::collections::HashMap<crate::Entity, Tick>,
    component_event_tick: Tick,
    filter: Option<Arc<ResolvedQueryFilter>>,
    len: usize,
) -> QueryAccess {
    QueryAccess {
        entities,
        columns,
        component_types,
        casters,
        amounts,
        amount_count,
        change_state,
        spawn_ticks,
        component_event_tick,
        filter,
        len,
        row: 0,
    }
}

pub(crate) fn bind_concrete_query_accesses(
    scene: &Scene,
    spec: &ConcreteQuerySpec,
    plan: &[QueryPlanEntry],
) -> Vec<QueryAccess> {
    let change_state = scene.query_change_state() as *const _ as *mut _;
    let spawn_ticks = scene.query_spawn_ticks() as *const _;
    let component_event_tick = scene.component_event_tick();
    let component_types = component_types(spec);
    let casters = [None; MAX_QUERY_COMPONENTS];
    let mut accesses = Vec::with_capacity(plan.len());

    for entry in plan {
        let archetype = scene.archetypes().get(entry.archetype);
        let mut columns = [ptr::null_mut(); MAX_QUERY_COMPONENTS];
        for (slot, column) in entry.columns.iter().copied().enumerate() {
            if let Some(column) = column {
                columns[slot] = archetype.column(column) as *const comet_structs::Column as *mut _;
            }
        }
        accesses.push(query_access(
            archetype.entities().as_ptr(),
            columns,
            component_types,
            casters,
            entry.amounts,
            spec.amount_count,
            change_state,
            spawn_ticks,
            component_event_tick,
            entry.filter.clone(),
            archetype.len(),
        ));
    }
    accesses
}

pub(crate) fn bind_concrete_query_accesses_mut(
    scene: &mut Scene,
    spec: &ConcreteQuerySpec,
    plan: &[QueryPlanEntry],
) -> Vec<QueryAccess> {
    let component_types = component_types(spec);
    let casters = [None; MAX_QUERY_COMPONENTS];
    let (archetypes, change_state, spawn_ticks, component_event_tick) = scene.query_parts_mut();
    let change_state = change_state as *mut _;
    let spawn_ticks = spawn_ticks as *const _;
    let mut accesses = Vec::with_capacity(plan.len());

    for entry in plan {
        let archetype = archetypes.get_mut(entry.archetype);
        let entities = archetype.entities().as_ptr();
        let len = archetype.len();
        let columns_ptr = archetype.columns_mut().as_mut_ptr();
        let mut columns = [ptr::null_mut(); MAX_QUERY_COMPONENTS];
        for (slot, column) in entry.columns.iter().copied().enumerate() {
            if let Some(column) = column {
                columns[slot] = unsafe { columns_ptr.add(column.index()) };
            }
        }
        accesses.push(query_access(
            entities,
            columns,
            component_types,
            casters,
            entry.amounts,
            spec.amount_count,
            change_state,
            spawn_ticks,
            component_event_tick,
            entry.filter.clone(),
            len,
        ));
    }
    accesses
}
