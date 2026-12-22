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

type Columns = [Option<PlannedColumn>; MAX_QUERY_COMPONENTS];

#[derive(Clone, Copy)]
pub(crate) struct PlannedColumn {
    column: NonZeroUsize,
    pub(super) caster: Option<NonZeroUsize>,
}

impl PlannedColumn {
    pub(super) fn new(column: ColumnId, caster: Option<NonZeroUsize>) -> Self {
        Self {
            column: NonZeroUsize::new(column.index() + 1).expect("planned column index"),
            caster,
        }
    }

    #[inline(always)]
    pub(super) fn column(self) -> ColumnId {
        ColumnId::new(self.column.get() - 1)
    }
}

type Structure = (usize, usize, usize, usize);

#[derive(Clone)]
pub(super) struct QueryPlanEntry {
    pub(super) archetype: ArchetypeId,
    pub(super) columns: Columns,
    pub(super) amounts: Box<[usize]>,
    pub(super) filter: Option<Arc<ResolvedQueryFilter>>,
}

pub(super) struct QueryPlan {
    pub(super) entries: Vec<QueryPlanEntry>,
    pub(super) selectors: Selectors,
    pub(super) contiguous: bool,
    pub(super) static_strides: bool,
    count_generation: AtomicU64,
    count: AtomicUsize,
}

impl Clone for QueryPlan {
    fn clone(&self) -> Self {
        Self {
            entries: self.entries.clone(),
            selectors: self.selectors.clone(),
            contiguous: self.contiguous,
            static_strides: self.static_strides,
            count_generation: AtomicU64::new(0),
            count: AtomicUsize::new(0),
        }
    }
}

impl QueryPlan {
    #[inline]
    pub(super) fn row_count(&self, scene: &Scene) -> usize {
        let generation = scene.population_generation();
        if self.count_generation.load(Ordering::Acquire) == generation {
            return self.count.load(Ordering::Relaxed);
        }
        self.recount(scene, generation)
    }

    #[cold]
    #[inline(never)]
    fn recount(&self, scene: &Scene, generation: u64) -> usize {
        let count = self
            .entries
            .iter()
            .map(|entry| scene.archetypes().get(entry.archetype).len())
            .sum();
        self.count.store(count, Ordering::Relaxed);
        self.count_generation.store(generation, Ordering::Release);
        count
    }

    fn invalidate_count(&mut self) {
        *self.count_generation.get_mut() = 0;
    }
}

pub(super) enum PlanRef<'a> {
    Shared(Arc<QueryPlan>),
    Borrowed(&'a QueryPlan),
}

impl std::ops::Deref for PlanRef<'_> {
    type Target = QueryPlan;

    #[inline(always)]
    fn deref(&self) -> &QueryPlan {
        match self {
            Self::Shared(plan) => plan,
            Self::Borrowed(plan) => plan,
        }
    }
}

#[derive(Clone)]
pub(crate) struct CachedPlan {
    plan: Arc<QueryPlan>,
    concrete: Option<Arc<ConcreteRefresh>>,
    structure: Structure,
    unfiltered: bool,
    #[cfg(feature = "diagnostics")]
    fallback_reason: Option<&'static str>,
    #[cfg(feature = "diagnostics")]
    combinations: usize,
}

impl CachedPlan {
    pub(crate) fn retained_bytes(&self) -> usize {
        let mut filters = HashSet::new();
        let mut bytes = size_of::<QueryPlan>()
            + 2 * size_of::<usize>()
            + self.plan.entries.capacity() * size_of::<QueryPlanEntry>()
            + (self.plan.selectors.entities.capacity() + self.plan.selectors.results.capacity())
                * size_of::<Selector>();
        for entry in &self.plan.entries {
            bytes += size_of_val(entry.amounts.as_ref());
            if let Some(filter) = &entry.filter {
                if filters.insert(Arc::as_ptr(filter)) {
                    bytes += size_of::<ResolvedQueryFilter>()
                        + 2 * size_of::<usize>()
                        + filter.retained_bytes();
                }
            }
        }
        if let Some(refresh) = &self.concrete {
            let descriptor = &refresh.descriptor;
            bytes += size_of::<ConcreteRefresh>()
                + 2 * size_of::<usize>()
                + refresh.dependencies.capacity() * size_of::<(TypeId, ComponentId)>()
                + descriptor.components.capacity() * size_of::<ResolvedComponentProjection>()
                + descriptor.amounts.capacity() * size_of::<Target>()
                + (descriptor.required_by_filter.capacity()
                    + descriptor.excluded_by_filter.capacity())
                    * size_of::<ComponentId>()
                + descriptor.predicate.retained_bytes();
            for component in &descriptor.components {
                bytes += component.candidate_ranges.capacity() * size_of::<Selector>();
            }
        }
        bytes
    }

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
    candidate_ranges: Vec<Selector>,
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
    ) -> (
        Self,
        QueryPlan,
        Option<Vec<(TypeId, ComponentId)>>,
        Option<&'static str>,
    ) {
        let mut targets = Targets::default();
        let mut components = Vec::new();
        let mut amounts = Vec::new();
        let mut entity_ranges = Vec::new();
        let mut row_ranges = Vec::new();
        let mut static_strides = true;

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
                    wide,
                } => {
                    let target = targets.get(scene, type_id);
                    static_strides &= wide || !matches!(target, Target::Trait(..));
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
        let contiguous = components.iter().all(|component| match component.target {
            Target::Trait(target, _) => scene.query_targets(target).iter().all(|target| {
                target
                    .caster
                    .is_none_or(|id| scene.query_target_registry().caster(id).contiguous)
            }),
            _ => true,
        });
        let plan = QueryPlan {
            count_generation: AtomicU64::new(0),
            count: AtomicUsize::new(0),
            contiguous,
            static_strides,
            entries: Vec::new(),
            selectors: Selectors {
                entities: entity_ranges,
                results: row_ranges,
            },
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
            fallback_reason,
        )
    }

    fn amount_values(&self, scene: &Scene, archetype: &Archetype) -> Box<[usize]> {
        if self.amounts.is_empty() {
            return Box::new([]);
        }
        self.amounts
            .iter()
            .map(|target| target.count(scene, archetype))
            .collect()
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
                columns[slot] = archetype
                    .component_column_id(target)
                    .map(|column| PlannedColumn::new(column, None));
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
    }

    fn expanded_entries(
        &self,
        scene: &Scene,
        plan: &mut QueryPlan,
        diagnostics: &mut QueryDiagnostics,
    ) -> usize {
        self.validate_expansion();
        let mut combinations = 0;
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
                    let column = archetype
                        .component_column_id(component)
                        .expect("indexed component column");
                    Expansion {
                        scene,
                        descriptor: self,
                        archetype,
                        id,
                        prepared,
                        plan,
                        diagnostics,
                        combinations: &mut combinations,
                    }
                    .emit(
                        Some(PlannedColumn::new(column, anchor.caster)),
                        0,
                        &mut [None; MAX_QUERY_COMPONENTS],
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
                        combinations: &mut combinations,
                    }
                    .emit(None, 0, &mut [None; MAX_QUERY_COMPONENTS]);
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
        diagnostics.planned_combinations(combinations);
        combinations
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
                let range = Selector::window(&component.candidate_ranges, values.len());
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
    candidates: Vec<Vec<PlannedColumn>>,
    amounts: Box<[usize]>,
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
    combinations: &'a mut usize,
}

impl Expansion<'_> {
    fn emit(&mut self, anchor: Option<PlannedColumn>, slot: usize, columns: &mut Columns) {
        let Some(candidates) = self.prepared.candidates.get(slot) else {
            *self.combinations += 1;
            let filter = if self.descriptor.projected_filter {
                let Some(filter) = resolve_entry(self.descriptor.predicate.resolve(
                    self.scene,
                    self.archetype,
                    Some(&columns.map(|column| column.map(PlannedColumn::column))),
                )) else {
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
                amounts: self.prepared.amounts.clone(),
                filter,
            });
            return;
        };

        let candidates = anchor
            .as_ref()
            .map_or(candidates.as_slice(), std::slice::from_ref);
        if candidates.is_empty() {
            columns[slot] = None;
            self.emit(None, slot + 1, columns);
            return;
        }

        let writes = self.descriptor.components[slot].writes;
        for &candidate in candidates {
            if self.descriptor.has_writes
                && columns[..slot].iter().zip(&self.descriptor.components).any(
                    |(column, previous)| {
                        column.is_some_and(|column| column.column() == candidate.column())
                            && (writes || previous.writes)
                    },
                )
            {
                continue;
            }
            columns[slot] = Some(candidate);
            self.emit(None, slot + 1, columns);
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

impl CachedPlan {
    #[inline]
    pub(super) fn execution(&self) -> (&Arc<QueryPlan>, bool, bool) {
        (&self.plan, self.is_concrete(), self.unfiltered)
    }

    #[inline(always)]
    pub(super) fn update<'a, Data: QueryData<'a>, Filters: QueryFilterSet>(
        &mut self,
        scene: &Scene,
        diagnostics: &mut QueryDiagnostics,
    ) {
        diagnostics.begin_planning();
        if self.structure.1 == scene.query_generation() {
            #[cfg(feature = "diagnostics")]
            self.refresh(scene, self.structure, diagnostics);
            return;
        }
        self.update_changed::<Data, Filters>(scene, diagnostics);
    }

    #[cold]
    #[inline(never)]
    fn update_changed<'a, Data: QueryData<'a>, Filters: QueryFilterSet>(
        &mut self,
        scene: &Scene,
        diagnostics: &mut QueryDiagnostics,
    ) {
        let structure = scene.query_structure_state();
        if compatible(scene, self, structure) {
            self.refresh(scene, structure, diagnostics);
        } else {
            *self = build_plan::<Data, Filters>(scene, structure, diagnostics);
        }
    }

    #[inline]
    fn refresh(&mut self, scene: &Scene, structure: Structure, diagnostics: &mut QueryDiagnostics) {
        #[cfg(feature = "diagnostics")]
        diagnostics.route(
            if self.is_concrete() {
                "concrete"
            } else {
                "expanded"
            },
            self.fallback_reason,
        );
        diagnostics.query_state_hit();
        if let Some(concrete) = &self.concrete {
            if self.structure != structure {
                let (_, _, rebuild, count) = structure;
                let (_, _, old_rebuild, old_count) = self.structure;
                if old_rebuild != rebuild || count < old_count {
                    let plan = Arc::make_mut(&mut self.plan);
                    plan.invalidate_count();
                    plan.entries.clear();
                    concrete
                        .descriptor
                        .concrete_entries(scene, 0, plan, diagnostics);
                    diagnostics.query_state_rebuild();
                } else if count > old_count {
                    let plan = Arc::make_mut(&mut self.plan);
                    plan.invalidate_count();
                    concrete
                        .descriptor
                        .concrete_entries(scene, old_count, plan, diagnostics);
                    diagnostics.query_state_refresh();
                }
                self.unfiltered = self.plan.entries.iter().all(|entry| entry.filter.is_none());
                self.structure = structure;
            }
        } else {
            diagnostics.cache_hit();
            #[cfg(feature = "diagnostics")]
            diagnostics.planned_combinations(self.combinations);
        }
    }
}

pub(super) fn build_plan<'a, Data: QueryData<'a>, Filters: QueryFilterSet>(
    scene: &Scene,
    structure: Structure,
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
