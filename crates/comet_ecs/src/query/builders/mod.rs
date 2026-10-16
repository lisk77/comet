use super::*;
use crate::structural_id::ArchetypeId;
use crate::QueryTarget;
use std::ptr;

#[derive(Clone, Copy)]
struct MutableArchetypeBinding {
    entities: *const Entity,
    columns: *mut comet_structs::Column,
    dense_change_state: DenseChangeState,
    len: usize,
}

fn mutable_archetype_bindings(
    archetypes: &mut crate::archetypes::Archetypes,
) -> Vec<MutableArchetypeBinding> {
    archetypes
        .iter_mut()
        .map(|archetype| {
            let (entities, columns, change_state) = archetype.query_parts_mut();
            MutableArchetypeBinding {
                entities: entities.as_ptr(),
                columns: columns.as_mut_ptr(),
                dense_change_state: DenseChangeState::from_mut(change_state),
                len: entities.len(),
            }
        })
        .collect()
}

fn archetype_target_types(
    scene: &Scene,
    archetype: ArchetypeId,
    target_types: &[TypeId],
) -> Vec<TypeId> {
    let mut seen = HashSet::new();
    let mut component_types = Vec::new();
    for target_type in target_types {
        for target in scene
            .archetype_query_targets(archetype, *target_type)
            .iter()
        {
            if seen.insert(target.component_type) {
                component_types.push(target.component_type);
            }
        }
    }
    component_types
}

fn archetype_target_count(scene: &Scene, archetype: ArchetypeId, target_types: &[TypeId]) -> usize {
    let mut component_types = HashSet::new();
    for target_type in target_types {
        component_types.extend(
            scene
                .archetype_query_targets(archetype, *target_type)
                .iter()
                .map(|target| target.component_type),
        );
    }
    component_types.len()
}

fn resolve_amounts(
    scene: &Scene,
    archetype: ArchetypeId,
    requested: &[QueryAmount],
) -> ([usize; MAX_QUERY_PROJECTIONS], usize) {
    let mut amounts = [0; MAX_QUERY_PROJECTIONS];
    for (slot, amount) in requested.iter().enumerate() {
        amounts[slot] = scene
            .archetype_query_targets(archetype, amount.type_id)
            .len();
    }
    (amounts, requested.len())
}

fn archetype_matches_filters(
    scene: &Scene,
    archetype: ArchetypeId,
    state: &QueryFilterState,
) -> bool {
    state
        .expression
        .archetype_match(&|type_ids| archetype_target_count(scene, archetype, type_ids))
        != ArchetypeFilterMatch::Never
}

fn selected_archetype_targets(
    scene: &Scene,
    archetype: ArchetypeId,
    component: &QueryComponent,
) -> Vec<QueryTarget> {
    let mut targets = scene
        .archetype_query_targets(archetype, component.type_id)
        .to_vec();
    if uses_candidate_ranges(scene, component.type_id) {
        for range in &component.ranges {
            targets = range.select(targets);
        }
    }
    targets
}

fn resolve_archetype_targets(
    scene: &Scene,
    archetype: ArchetypeId,
    components: &[QueryComponent],
    anchor: Option<QueryTarget>,
) -> Vec<[Option<QueryTarget>; MAX_QUERY_COMPONENTS]> {
    let mut initial: [Option<QueryTarget>; MAX_QUERY_COMPONENTS] = std::array::from_fn(|_| None);
    initial[0] = anchor;
    let mut resolved = vec![initial];

    for (slot, component) in components.iter().enumerate().skip(1) {
        let candidates = selected_archetype_targets(scene, archetype, component);

        if candidates.is_empty() {
            if component.required {
                return Vec::new();
            }
            continue;
        }

        let mut expanded = Vec::with_capacity(resolved.len() * candidates.len());
        for targets in resolved {
            for candidate in &candidates {
                let mut targets = targets.clone();
                targets[slot] = Some(candidate.clone());
                expanded.push(targets);
            }
        }
        resolved = expanded;
    }

    resolved.retain(|targets| {
        for first in 0..components.len() {
            let Some(first_target) = targets[first].as_ref() else {
                continue;
            };
            for second in (first + 1)..components.len() {
                let Some(second_target) = targets[second].as_ref() else {
                    continue;
                };
                if first_target.component_type == second_target.component_type
                    && (components[first].writes || components[second].writes)
                {
                    return false;
                }
            }
        }
        true
    });
    resolved
}

fn resolve_change_filter(
    scene: &Scene,
    archetype: ArchetypeId,
    components: &[QueryComponent],
    targets: &[Option<QueryTarget>; MAX_QUERY_COMPONENTS],
    target_type: TypeId,
) -> ResolvedChangeFilter {
    let selected_slots = components
        .iter()
        .enumerate()
        .filter(|(_, component)| component.type_id == target_type)
        .map(|(slot, _)| slot)
        .collect::<Vec<_>>();
    let component_types: Vec<TypeId> = if selected_slots.is_empty() {
        scene
            .archetype_query_targets(archetype, target_type)
            .iter()
            .map(|target| target.component_type)
            .collect()
    } else {
        selected_slots
            .into_iter()
            .filter_map(|slot| targets[slot].as_ref())
            .map(|target| target.component_type)
            .collect()
    };
    let arch = scene.archetypes().get(archetype);
    let columns = component_types
        .into_iter()
        .filter_map(|type_id| arch.column_id(type_id))
        .collect();
    ResolvedChangeFilter {
        targets: ResolvedTemporalTargets(columns),
    }
}

fn resolve_temporal_count_filter(
    scene: &Scene,
    archetype: ArchetypeId,
    target_types: &Arc<[TypeId]>,
    min: usize,
    max: usize,
    kind: TemporalFilterKind,
) -> ResolvedQueryFilter {
    let component_types = archetype_target_types(scene, archetype, target_types);
    let candidate_count = component_types.len();
    if min > max || min > candidate_count {
        ResolvedQueryFilter::False
    } else if min == 0 && max >= candidate_count {
        ResolvedQueryFilter::True
    } else {
        let arch = scene.archetypes().get(archetype);
        let columns = component_types
            .into_iter()
            .filter_map(|type_id| arch.column_id(type_id))
            .collect();
        ResolvedQueryFilter::TemporalCount(ResolvedTemporalCountFilter {
            targets: ResolvedTemporalTargets(columns),
            min,
            max,
            kind,
        })
    }
}

fn resolve_filter(
    scene: &Scene,
    archetype: ArchetypeId,
    components: &[QueryComponent],
    targets: &[Option<QueryTarget>; MAX_QUERY_COMPONENTS],
    filter: &QueryFilterExpr,
) -> ResolvedQueryFilter {
    match filter {
        QueryFilterExpr::True => ResolvedQueryFilter::True,
        QueryFilterExpr::False => ResolvedQueryFilter::False,
        QueryFilterExpr::Count(type_ids, min, max) => {
            let count = archetype_target_count(scene, archetype, type_ids);
            if count >= *min && count <= *max {
                ResolvedQueryFilter::True
            } else {
                ResolvedQueryFilter::False
            }
        }
        QueryFilterExpr::TemporalCount(type_ids, min, max, kind) => {
            resolve_temporal_count_filter(scene, archetype, type_ids, *min, *max, *kind)
        }
        QueryFilterExpr::Added(type_id) => ResolvedQueryFilter::Added(resolve_change_filter(
            scene, archetype, components, targets, *type_id,
        )),
        QueryFilterExpr::Changed(type_id) => ResolvedQueryFilter::Changed(resolve_change_filter(
            scene, archetype, components, targets, *type_id,
        )),
        QueryFilterExpr::Modified(type_id) => ResolvedQueryFilter::Modified(resolve_change_filter(
            scene, archetype, components, targets, *type_id,
        )),
        QueryFilterExpr::Spawned => ResolvedQueryFilter::Spawned,
        QueryFilterExpr::And(filters) => ResolvedQueryFilter::and(
            filters
                .iter()
                .map(|filter| resolve_filter(scene, archetype, components, targets, filter))
                .collect(),
        ),
        QueryFilterExpr::Or(filters) => ResolvedQueryFilter::or(
            filters
                .iter()
                .map(|filter| resolve_filter(scene, archetype, components, targets, filter))
                .collect(),
        ),
        QueryFilterExpr::Not(filter) => ResolvedQueryFilter::not(resolve_filter(
            scene, archetype, components, targets, filter,
        )),
    }
}

fn resolve_accesses_uncached(
    scene: &Scene,
    components: &[QueryComponent],
    state: &QueryFilterState,
    diagnostics: &mut QueryDiagnostics,
) -> Vec<(ArchetypeId, [Option<QueryTarget>; MAX_QUERY_COMPONENTS])> {
    if components.is_empty() {
        return scene
            .archetypes()
            .iter_with_ids()
            .inspect(|_| diagnostics.inspect_archetype())
            .filter(|(archetype, _)| archetype_matches_filters(scene, *archetype, state))
            .map(|(archetype, _)| (archetype, std::array::from_fn(|_| None)))
            .collect();
    }

    let anchor_targets = scene.query_targets(components[0].type_id).to_vec();
    let dynamic_slots = components
        .iter()
        .enumerate()
        .filter(|(_, component)| {
            scene
                .query_targets(component.type_id)
                .iter()
                .any(|target| target.component_type != component.type_id)
        })
        .map(|(slot, _)| slot)
        .collect::<Vec<_>>();
    if dynamic_slots.len() > 1 {
        assert!(
            !components.iter().any(|component| component.writes),
            "multiple flattened trait fetches must be immutable"
        );
    } else if let Some(&dynamic_slot) = dynamic_slots.first() {
        assert!(
            !components
                .iter()
                .enumerate()
                .any(|(slot, component)| slot != dynamic_slot && component.writes),
            "a flattened trait query cannot repeat mutable concrete query data"
        );
    }

    let mut resolved = Vec::new();
    if components[0].required
        && !components[0].ranges.is_empty()
        && uses_candidate_ranges(scene, components[0].type_id)
    {
        for (arch_id, _) in scene.archetypes().iter_with_ids() {
            diagnostics.inspect_archetype();
            if !archetype_matches_filters(scene, arch_id, state) {
                continue;
            }
            for anchor in selected_archetype_targets(scene, arch_id, &components[0]) {
                for targets in resolve_archetype_targets(scene, arch_id, components, Some(anchor)) {
                    resolved.push((arch_id, targets));
                }
            }
        }
        return resolved;
    }

    if components[0].required {
        let scan_archetypes = state.simple.is_none() || state.has_trait_cardinality_filter(scene);
        for anchor in anchor_targets {
            if scan_archetypes {
                for (arch_id, arch) in scene.archetypes().iter_with_ids() {
                    diagnostics.inspect_archetype();
                    if arch.column_id(anchor.component_type).is_none()
                        || !archetype_matches_filters(scene, arch_id, state)
                    {
                        continue;
                    }
                    for targets in
                        resolve_archetype_targets(scene, arch_id, components, Some(anchor.clone()))
                    {
                        resolved.push((arch_id, targets));
                    }
                }
            } else {
                let simple = state.simple.as_ref().unwrap();
                let (matches, cache_hit, inspected) = scene.cached_single_plan(
                    anchor.component_type,
                    &simple.with_components,
                    &simple.without_components,
                    &simple.with_any_components,
                    &simple.without_any_components,
                );
                if cache_hit {
                    diagnostics.cache_hit();
                } else {
                    diagnostics.cache_miss();
                }
                for _ in 0..inspected {
                    diagnostics.inspect_archetype();
                }
                for (arch_id, _) in matches {
                    for targets in
                        resolve_archetype_targets(scene, arch_id, components, Some(anchor.clone()))
                    {
                        resolved.push((arch_id, targets));
                    }
                }
            }
        }
        return resolved;
    }

    for (arch_id, _) in scene.archetypes().iter_with_ids() {
        diagnostics.inspect_archetype();
        if !archetype_matches_filters(scene, arch_id, state) {
            continue;
        }
        let present = selected_archetype_targets(scene, arch_id, &components[0]);
        if present.is_empty() {
            for targets in resolve_archetype_targets(scene, arch_id, components, None) {
                resolved.push((arch_id, targets));
            }
        } else {
            for anchor in present {
                for targets in resolve_archetype_targets(scene, arch_id, components, Some(anchor)) {
                    resolved.push((arch_id, targets));
                }
            }
        }
    }
    resolved
}

fn resolved_accesses(
    scene: &Scene,
    query_id: QueryId,
    components: &[QueryComponent],
    state: &QueryFilterState,
    diagnostics: &mut QueryDiagnostics,
) -> Arc<[(ArchetypeId, [Option<QueryTarget>; MAX_QUERY_COMPONENTS])]> {
    if let Some(product) = scene.cached_trait_product(query_id) {
        diagnostics.cache_hit();
        return product;
    }

    diagnostics.cache_miss();
    let product: Arc<[(ArchetypeId, [Option<QueryTarget>; MAX_QUERY_COMPONENTS])]> =
        resolve_accesses_uncached(scene, components, state, diagnostics).into();
    scene.cache_trait_product(query_id, product.clone());
    product
}

pub(crate) fn build_query_accesses(
    scene: &Scene,
    query_id: QueryId,
    state: &QueryFilterState,
    layout: &QueryLayout,
    diagnostics: &mut QueryDiagnostics,
) -> Vec<QueryAccess> {
    let resolved = resolved_accesses(scene, query_id, &layout.components, state, diagnostics);
    diagnostics.planned_combinations(resolved.len());
    let spawn_ticks = scene.query_spawn_ticks() as *const _;
    let component_event_tick = scene.component_event_tick();
    let mut accesses = Vec::with_capacity(resolved.len());

    for (arch_id, targets) in resolved.iter().cloned() {
        let arch = scene.archetypes().get(arch_id);
        let filter = resolve_filter(
            scene,
            arch_id,
            &layout.components,
            &targets,
            &state.expression,
        );
        if filter.is_false() {
            diagnostics.filtered_access();
            continue;
        }
        let filter = (!filter.is_true()).then(|| Arc::new(filter));
        let (amounts, amount_count) = resolve_amounts(scene, arch_id, &layout.amounts);
        let dense_change_state = DenseChangeState::from_shared(arch.component_change_tracking());
        let mut columns = [ptr::null_mut(); MAX_QUERY_COMPONENTS];
        let mut component_columns = [None; MAX_QUERY_COMPONENTS];
        let mut casters: [Option<crate::QueryCaster>; MAX_QUERY_COMPONENTS] =
            std::array::from_fn(|_| None);

        for (slot, target) in targets.into_iter().enumerate() {
            let Some(target) = target else {
                continue;
            };
            let column_index = arch
                .column_id(target.component_type)
                .expect("resolved query target is missing its archetype column");
            columns[slot] = arch.column(column_index) as *const comet_structs::Column as *mut _;
            component_columns[slot] = Some(column_index);
            casters[slot] = Some(target.caster);
        }

        accesses.push(QueryAccess {
            entities: arch.entities().as_ptr(),
            columns,
            component_columns,
            casters,
            amounts,
            amount_count,
            dense_change_state,
            spawn_ticks,
            component_event_tick,
            filter,
            len: arch.len(),
            row: 0,
        });
    }

    accesses
}

pub(crate) fn build_query_accesses_mut(
    scene: &mut Scene,
    query_id: QueryId,
    state: &QueryFilterState,
    layout: &QueryLayout,
    diagnostics: &mut QueryDiagnostics,
) -> Vec<QueryAccess> {
    let resolved_accesses =
        resolved_accesses(scene, query_id, &layout.components, state, diagnostics);
    diagnostics.planned_combinations(resolved_accesses.len());
    let resolved = resolved_accesses
        .iter()
        .cloned()
        .filter_map(|(arch_id, targets)| {
            let filter = resolve_filter(
                scene,
                arch_id,
                &layout.components,
                &targets,
                &state.expression,
            );
            if filter.is_false() {
                diagnostics.filtered_access();
                return None;
            }
            let filter = (!filter.is_true()).then(|| Arc::new(filter));
            let (amounts, amount_count) = resolve_amounts(scene, arch_id, &layout.amounts);
            let arch = scene.archetypes().get(arch_id);
            let component_columns = std::array::from_fn(|slot| {
                targets[slot].map(|target| {
                    arch.column_id(target.component_type)
                        .expect("resolved query target is missing its archetype column")
                })
            });
            Some((
                arch_id,
                targets,
                component_columns,
                filter,
                amounts,
                amount_count,
            ))
        })
        .collect::<Vec<_>>();
    let (archetypes, spawn_ticks, component_event_tick) = scene.query_parts_mut();
    let bindings = mutable_archetype_bindings(archetypes);
    let spawn_ticks = spawn_ticks as *const _;
    let mut accesses = Vec::with_capacity(resolved.len());

    for (arch_id, targets, component_columns, filter, amounts, amount_count) in resolved {
        let binding = bindings[arch_id.index()];
        let columns = std::array::from_fn(|slot| {
            component_columns[slot]
                .map(|column| unsafe { binding.columns.add(column.index()) })
                .unwrap_or(ptr::null_mut())
        });
        let casters = std::array::from_fn(|slot| targets[slot].map(|target| target.caster));

        accesses.push(QueryAccess {
            entities: binding.entities,
            columns,
            component_columns,
            casters,
            amounts,
            amount_count,
            dense_change_state: binding.dense_change_state,
            spawn_ticks,
            component_event_tick,
            filter,
            len: binding.len,
            row: 0,
        });
    }

    accesses
}
