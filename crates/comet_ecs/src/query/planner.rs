use super::predicate::{Candidate, Predicate, Target, Targets};
use super::query_data::{Projection, ProjectionKind};
use super::{
    QueryData, QueryDiagnostics, QueryFilterSet, QueryId, QueryRange, ResolvedQueryFilter,
    MAX_QUERY_COMPONENTS, MAX_QUERY_PROJECTIONS,
};
use crate::archetypes::Archetype;
use crate::structural_id::{ArchetypeId, ColumnId, ComponentId};
use crate::{QueryCaster, Scene};
use std::any::TypeId;
use std::collections::HashMap;
use std::sync::Arc;

type Columns = [Option<ColumnId>; MAX_QUERY_COMPONENTS];
const MAX_CACHED_EXPANDED_COMBINATIONS: usize = 64;

type Structure = (usize, usize, usize, usize);

#[derive(Clone, Copy)]
pub(super) enum CastMode {
    Direct,
    Contiguous,
    PerRow,
}

#[derive(Clone, Copy)]
pub(super) struct PlanCasters {
    pub(super) slots: [Option<QueryCaster>; MAX_QUERY_COMPONENTS],
    pub(super) mode: CastMode,
}

impl PlanCasters {
    pub(super) const DIRECT: Self = Self {
        slots: [None; MAX_QUERY_COMPONENTS],
        mode: CastMode::Direct,
    };
}

#[derive(Clone)]
pub(super) struct QueryPlanEntry {
    pub(super) archetype: ArchetypeId,
    pub(super) columns: Columns,
    pub(super) amounts: [usize; MAX_QUERY_PROJECTIONS],
    pub(super) filter: Option<Arc<ResolvedQueryFilter>>,
}

#[derive(Clone)]
pub(super) struct QueryPlan {
    pub(super) entries: Vec<QueryPlanEntry>,
    pub(super) casters: Vec<PlanCasters>,
    pub(super) entity_ranges: Vec<QueryRange>,
    pub(super) row_ranges: Vec<QueryRange>,
    pub(super) amount_count: usize,
    pub(super) component_count: usize,
    pub(super) direct: bool,
    pub(super) writes: bool,
    fallback_reason: Option<&'static str>,
    combinations: usize,
}

#[derive(Clone)]
pub(crate) struct CachedPlan {
    plan: Arc<QueryPlan>,
    concrete: Option<Arc<ConcreteRefresh>>,
    structure: Structure,
}

impl CachedPlan {
    pub(crate) fn is_concrete(&self) -> bool {
        self.concrete.is_some()
    }
}

struct ConcreteRefresh {
    descriptor: Descriptor,
    dependencies: Vec<(TypeId, ComponentId)>,
}

struct ResolvedComponentProjection {
    type_id: TypeId,
    target: Target,
    required: bool,
    writes: bool,
    candidate_ranges: Vec<QueryRange>,
}

struct Descriptor {
    components: Vec<ResolvedComponentProjection>,
    amounts: Vec<Target>,
    predicate: Predicate,
    required_by_filter: Vec<ComponentId>,
    excluded_by_filter: Vec<ComponentId>,
    projected_filter: bool,
    has_writes: bool,
}

impl Descriptor {
    fn new<Filters: QueryFilterSet>(
        scene: &Scene,
        projections: impl IntoIterator<Item = Projection>,
    ) -> (Self, QueryPlan, Option<Vec<(TypeId, ComponentId)>>) {
        let mut targets = Targets::default();
        let mut components = Vec::new();
        let mut amounts = Vec::new();
        let mut entity_ranges = Vec::new();
        let mut row_ranges = Vec::new();

        for Projection { kind, ranges } in projections {
            match kind {
                ProjectionKind::Entity if !ranges.is_empty() => {
                    assert!(
                        entity_ranges.is_empty(),
                        "query cannot contain multiple ranged entity fetches"
                    );
                    entity_ranges = ranges;
                }
                ProjectionKind::Entity => {}
                ProjectionKind::Component {
                    target: type_id,
                    required,
                    writes,
                } => {
                    let target = targets.get(scene, type_id);
                    let candidate_ranges = if matches!(target, Target::Concrete(_)) {
                        row_ranges.extend(ranges);
                        Vec::new()
                    } else {
                        ranges
                    };
                    components.push(ResolvedComponentProjection {
                        type_id,
                        target,
                        required,
                        writes,
                        candidate_ranges,
                    });
                }
                ProjectionKind::Amount { target } => {
                    amounts.push(targets.get(scene, target));
                    row_ranges.extend(ranges);
                }
            }
        }

        assert!(
            components.len() <= MAX_QUERY_COMPONENTS,
            "query fetches more than {MAX_QUERY_COMPONENTS} components"
        );
        for (index, component) in components.iter().enumerate() {
            assert!(
                !components[..index].iter().any(|previous| {
                    previous.type_id == component.type_id && (previous.writes || component.writes)
                }),
                "query called with duplicate component types"
            );
        }

        let mut projected_filter = false;
        let mut predicate = Predicate::compile(
            Filters::expression(),
            &mut |id| targets.get(scene, id),
            &mut |id| {
                let mut slots = 0;
                for (slot, component) in components.iter().enumerate() {
                    if component.type_id == id && matches!(component.target, Target::Trait(..)) {
                        slots |= 1 << slot;
                    }
                }
                projected_filter |= slots != 0;
                slots
            },
        );
        let fallback_reason = targets.fallback_reason();
        let dependencies = targets.concrete_dependencies();
        let mut required_by_filter = Vec::new();
        let mut excluded_by_filter = Vec::new();
        if dependencies.is_some() {
            predicate
                .extract_concrete_requirements(&mut required_by_filter, &mut excluded_by_filter);
            required_by_filter.retain(|&id| {
                !components
                    .iter()
                    .any(|component| component.required && component.target == Target::Concrete(id))
            });
        }
        let has_writes = components.iter().any(|component| component.writes);
        let plan = QueryPlan {
            entries: Vec::new(),
            casters: Vec::new(),
            entity_ranges,
            row_ranges,
            amount_count: amounts.len(),
            component_count: components.len(),
            direct: false,
            writes: has_writes,
            fallback_reason,
            combinations: 0,
        };
        (
            Self {
                components,
                amounts,
                predicate,
                required_by_filter,
                excluded_by_filter,
                projected_filter,
                has_writes,
            },
            plan,
            dependencies,
        )
    }

    fn amount_values(&self, scene: &Scene, archetype: &Archetype) -> [usize; MAX_QUERY_PROJECTIONS] {
        let mut amounts = [0; MAX_QUERY_PROJECTIONS];
        for (value, target) in amounts.iter_mut().zip(&self.amounts) {
            *value = target.count(scene, archetype);
        }
        amounts
    }

    fn validate_expansion(&self) {
        if !self.has_writes {
            return;
        }
        let mut traits = self
            .components
            .iter()
            .enumerate()
            .filter(|(_, component)| matches!(component.target, Target::Trait(..)));
        if let Some((first, _)) = traits.next() {
            if traits.next().is_some() {
                assert!(
                    self.components.iter().all(|component| !component.writes),
                    "multiple flattened trait fetches must be immutable"
                );
            } else {
                assert!(
                    self.components
                        .iter()
                        .enumerate()
                        .all(|(slot, component)| slot == first || !component.writes),
                    "a flattened trait query cannot repeat mutable concrete query data"
                );
            }
        }
    }

    fn concrete_entries(
        &self,
        scene: &Scene,
        first_archetype: usize,
        plan: &mut QueryPlan,
        diagnostics: &mut QueryDiagnostics,
    ) {
        let archetypes = scene.archetypes();
        let required = self
            .components
            .iter()
            .filter_map(|component| match component.target {
                Target::Concrete(id) if component.required => Some(id),
                _ => None,
            })
            .chain(self.required_by_filter.iter().copied());
        let matching_mask = (archetypes.len() <= u128::BITS as usize
            && (required.clone().nth(1).is_some() || !self.excluded_by_filter.is_empty()))
        .then(|| {
            let mut matching = u128::MAX
                .checked_shr(u128::BITS - archetypes.len() as u32)
                .unwrap_or(0);
            matching &= u128::MAX.checked_shl(first_archetype as u32).unwrap_or(0);
            for component in required.clone() {
                matching &= archetypes.archetype_mask(component);
            }
            for &component in &self.excluded_by_filter {
                matching &= !archetypes.archetype_mask(component);
            }
            matching
        });

        let before = plan.entries.len();
        let anchor = matching_mask
            .is_none()
            .then(|| {
                required
                    .map(|component| archetypes.archetypes_with(component))
                    .map(|ids| &ids[ids.partition_point(|id| id.index() < first_archetype)..])
                    .min_by_key(|ids| ids.len())
            })
            .flatten();
        plan.entries.reserve(match (matching_mask, anchor) {
            (Some(mask), _) => mask.count_ones() as usize,
            (None, Some(ids)) => ids.len(),
            (None, None) => archetypes.len() - first_archetype,
        });

        let mut emit = |id, archetype: &Archetype, matched: bool| {
            diagnostics.inspect_archetype();
            if !matched
                && (self
                    .required_by_filter
                    .iter()
                    .any(|&id| !archetype.set().contains(id))
                    || self
                        .excluded_by_filter
                        .iter()
                        .any(|&id| archetype.set().contains(id)))
            {
                diagnostics.filtered_access();
                return;
            }
            let mut columns = [None; MAX_QUERY_COMPONENTS];
            for (slot, component) in self.components.iter().enumerate() {
                let Target::Concrete(target) = component.target else {
                    unreachable!()
                };
                columns[slot] = archetype.component_column_id(target);
                if !matched && component.required && columns[slot].is_none() {
                    diagnostics.filtered_access();
                    return;
                }
            }

            let Some(filter) = resolve_entry(self.predicate.resolve(scene, archetype, None)) else {
                diagnostics.filtered_access();
                return;
            };
            plan.entries.push(QueryPlanEntry {
                archetype: id,
                columns,
                amounts: self.amount_values(scene, archetype),
                filter,
            });
            plan.combinations += 1;
        };

        if let Some(mut mask) = matching_mask {
            while mask != 0 {
                let id = ArchetypeId::new(mask.trailing_zeros() as usize);
                mask &= mask - 1;
                emit(id, archetypes.get(id), true);
            }
        } else if let Some(ids) = anchor {
            for &id in ids {
                emit(id, archetypes.get(id), false);
            }
        } else {
            for (id, archetype) in archetypes.iter_with_ids().skip(first_archetype) {
                emit(id, archetype, false);
            }
        }

        diagnostics.planned_combinations(plan.entries.len() - before);
        plan.direct = plan.entries.iter().all(|entry| entry.filter.is_none());
    }

    fn expanded_entries(
        &self,
        scene: &Scene,
        plan: &mut QueryPlan,
        diagnostics: &mut QueryDiagnostics,
    ) {
        self.validate_expansion();
        if let Some(first) = self
            .components
            .first()
            .filter(|first| first.required && first.candidate_ranges.is_empty())
        {
            let mut prepared = HashMap::new();
            for anchor in scene.query_targets(first.type_id) {
                let component = anchor.component;
                for &id in scene.archetypes().archetypes_with(component) {
                    let archetype = scene.archetypes().get(id);
                    let Some(prepared) = prepared.entry(id).or_insert_with(|| {
                        self.prepare_archetype(scene, archetype, true, diagnostics)
                    }) else {
                        continue;
                    };
                    let anchor = Candidate {
                        column: archetype
                            .component_column_id(component)
                            .expect("indexed component column"),
                        caster: matches!(first.target, Target::Trait(..)).then_some(anchor.caster),
                    };
                    Expansion {
                        scene,
                        descriptor: self,
                        archetype,
                        id,
                        prepared,
                        plan,
                        diagnostics,
                    }
                    .emit(
                        Some(anchor),
                        0,
                        &mut [None; MAX_QUERY_COMPONENTS],
                        &mut [None; MAX_QUERY_COMPONENTS],
                        CastMode::Direct,
                    );
                }
            }
        } else {
            let mut emit = |id, archetype: &Archetype| {
                if let Some(prepared) = self.prepare_archetype(scene, archetype, false, diagnostics)
                {
                    Expansion {
                        scene,
                        descriptor: self,
                        archetype,
                        id,
                        prepared: &prepared,
                        plan,
                        diagnostics,
                    }
                    .emit(
                        None,
                        0,
                        &mut [None; MAX_QUERY_COMPONENTS],
                        &mut [None; MAX_QUERY_COMPONENTS],
                        CastMode::Direct,
                    );
                }
            };
            if let Some(Target::Trait(type_id, None)) = self
                .components
                .first()
                .filter(|component| component.required)
                .map(|component| &component.target)
            {
                let mut ids: Vec<_> = scene
                    .query_targets(*type_id)
                    .iter()
                    .flat_map(|target| scene.archetypes().archetypes_with(target.component))
                    .copied()
                    .collect();
                ids.sort_unstable();
                ids.dedup();
                for id in ids {
                    emit(id, scene.archetypes().get(id));
                }
            } else {
                for (id, archetype) in scene.archetypes().iter_with_ids() {
                    emit(id, archetype);
                }
            }
        }
        diagnostics.planned_combinations(plan.combinations);
    }

    fn prepare_archetype(
        &self,
        scene: &Scene,
        archetype: &Archetype,
        fixed_anchor: bool,
        diagnostics: &mut QueryDiagnostics,
    ) -> Option<PreparedArchetype> {
        diagnostics.inspect_archetype();
        let Some(filter) = resolve_entry(self.predicate.resolve(scene, archetype, None)) else {
            diagnostics.filtered_access();
            return None;
        };
        let mut candidates = Vec::with_capacity(self.components.len());
        for (slot, component) in self.components.iter().enumerate() {
            if fixed_anchor && slot == 0 {
                candidates.push(Vec::new());
                continue;
            }
            let mut values = component.target.candidates(scene, archetype);
            if !component.candidate_ranges.is_empty() {
                let range = QueryRange::window(&component.candidate_ranges, values.len());
                values.truncate(range.end);
                values.drain(..range.start);
            }
            if component.required && values.is_empty() {
                return None;
            }
            candidates.push(values);
        }
        Some(PreparedArchetype {
            candidates,
            amounts: self.amount_values(scene, archetype),
            filter,
        })
    }
}

struct PreparedArchetype {
    candidates: Vec<Vec<Candidate>>,
    amounts: [usize; MAX_QUERY_PROJECTIONS],
    filter: Option<Arc<ResolvedQueryFilter>>,
}

struct Expansion<'a> {
    scene: &'a Scene,
    descriptor: &'a Descriptor,
    archetype: &'a Archetype,
    id: ArchetypeId,
    prepared: &'a PreparedArchetype,
    plan: &'a mut QueryPlan,
    diagnostics: &'a mut QueryDiagnostics,
}

impl Expansion<'_> {
    fn emit(
        &mut self,
        anchor: Option<Candidate>,
        slot: usize,
        columns: &mut Columns,
        casters: &mut [Option<QueryCaster>; MAX_QUERY_COMPONENTS],
        mode: CastMode,
    ) {
        let Some(candidates) = self.prepared.candidates.get(slot) else {
            self.plan.combinations += 1;
            let filter = if self.descriptor.projected_filter {
                let Some(filter) = resolve_entry(
                    self.descriptor
                        .predicate
                        .resolve(self.scene, self.archetype, Some(columns)),
                ) else {
                    self.diagnostics.filtered_access();
                    return;
                };
                filter
            } else {
                self.prepared.filter.clone()
            };
            self.plan.entries.push(QueryPlanEntry {
                archetype: self.id,
                columns: *columns,
                amounts: self.prepared.amounts,
                filter,
            });
            self.plan.casters.push(PlanCasters {
                slots: *casters,
                mode,
            });
            return;
        };

        let candidates = anchor
            .as_ref()
            .map_or(candidates.as_slice(), std::slice::from_ref);
        if candidates.is_empty() {
            columns[slot] = None;
            casters[slot] = None;
            self.emit(None, slot + 1, columns, casters, mode);
            return;
        }

        let writes = self.descriptor.components[slot].writes;
        for candidate in candidates {
            if self.descriptor.has_writes
                && columns[..slot].iter().zip(&self.descriptor.components).any(
                    |(column, previous)| {
                        *column == Some(candidate.column) && (writes || previous.writes)
                    },
                )
            {
                continue;
            }
            columns[slot] = Some(candidate.column);
            casters[slot] = candidate.caster.map(|registered| registered.caster);
            let mode = match candidate.caster {
                None => mode,
                Some(registered) if registered.contiguous && !matches!(mode, CastMode::PerRow) => {
                    CastMode::Contiguous
                }
                Some(_) => CastMode::PerRow,
            };
            self.emit(None, slot + 1, columns, casters, mode);
        }
    }
}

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
) -> Arc<QueryPlan> {
    diagnostics.begin_planning();
    let structure = scene.query_structure_state();
    if let Some(mut cached) = scene.cached_query(id) {
        if compatible(scene, &cached, structure) {
            diagnostics.route(
                if cached.is_concrete() {
                    "concrete"
                } else {
                    "expanded"
                },
                cached.plan.fallback_reason,
            );
            diagnostics.query_state_hit();
            if let Some(concrete) = &cached.concrete {
                if cached.structure != structure {
                    let (_, _, rebuild, count) = structure;
                    let (_, _, old_rebuild, old_count) = cached.structure;
                    if old_rebuild != rebuild || count < old_count {
                        let plan = Arc::make_mut(&mut cached.plan);
                        plan.entries.clear();
                        plan.combinations = 0;
                        concrete
                            .descriptor
                            .concrete_entries(scene, 0, plan, diagnostics);
                        diagnostics.query_state_rebuild();
                    } else if count > old_count {
                        let plan = Arc::make_mut(&mut cached.plan);
                        concrete
                            .descriptor
                            .concrete_entries(scene, old_count, plan, diagnostics);
                        diagnostics.query_state_refresh();
                    }
                    cached.structure = structure;
                    scene.cache_query(id, cached.clone());
                }
            } else {
                diagnostics.cache_hit();
                diagnostics.planned_combinations(cached.plan.combinations);
            }
            return cached.plan;
        }
        scene.remove_cached_query(id);
    }

    diagnostics.query_state_miss();
    let (descriptor, mut plan, concrete) = Descriptor::new::<Filters>(scene, Data::projections());
    diagnostics.route(
        if concrete.is_some() {
            "concrete"
        } else {
            "expanded"
        },
        plan.fallback_reason,
    );
    if concrete.is_some() {
        descriptor.concrete_entries(scene, 0, &mut plan, diagnostics);
    } else {
        diagnostics.cache_miss();
        descriptor.expanded_entries(scene, &mut plan, diagnostics);
    }

    let combinations = plan.combinations;
    let plan = Arc::new(plan);
    if concrete.is_some() || combinations <= MAX_CACHED_EXPANDED_COMBINATIONS {
        let cached = CachedPlan {
            plan: plan.clone(),
            concrete: concrete.map(|dependencies| {
                Arc::new(ConcreteRefresh {
                    descriptor,
                    dependencies,
                })
            }),
            structure,
        };
        if scene.cache_query(id, cached) {
            diagnostics.query_state_eviction();
        }
    }
    plan
}

fn compatible(scene: &Scene, cached: &CachedPlan, structure: Structure) -> bool {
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
