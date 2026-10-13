use super::*;

#[derive(Clone)]
pub(crate) struct ResolvedTemporalTargets(pub(crate) Arc<[ColumnId]>);

#[derive(Clone)]
pub(crate) struct ResolvedChangeFilter {
    pub(crate) targets: ResolvedTemporalTargets,
}

#[derive(Clone)]
pub(crate) struct ResolvedTemporalCountFilter {
    pub(crate) targets: ResolvedTemporalTargets,
    pub(crate) min: usize,
    pub(crate) max: usize,
    pub(crate) kind: TemporalFilterKind,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum TemporalFilterKind {
    Added,
    Changed,
    Modified,
}

#[derive(Clone)]
pub(crate) enum QueryFilterExpr {
    True,
    False,
    Count(Arc<[TypeId]>, usize, usize),
    TemporalCount(Arc<[TypeId]>, usize, usize, TemporalFilterKind),
    Added(TypeId),
    Changed(TypeId),
    Modified(TypeId),
    Spawned,
    And(Vec<Self>),
    Or(Vec<Self>),
    Not(Box<Self>),
}

impl QueryFilterExpr {
    pub(super) fn count(type_ids: Arc<[TypeId]>, min: usize, max: usize) -> Self {
        if min > max || (type_ids.is_empty() && min > 0) {
            Self::False
        } else if type_ids.is_empty() {
            Self::True
        } else {
            Self::Count(type_ids, min, max)
        }
    }

    pub(super) fn temporal_count(
        type_ids: Arc<[TypeId]>,
        min: usize,
        max: usize,
        kind: TemporalFilterKind,
    ) -> Self {
        if min > max || (type_ids.is_empty() && min > 0) {
            Self::False
        } else if type_ids.is_empty() {
            Self::True
        } else {
            Self::TemporalCount(type_ids, min, max, kind)
        }
    }

    pub(super) fn and(filters: Vec<Self>) -> Self {
        let mut flattened = Vec::new();
        for filter in filters {
            match filter {
                Self::True => {}
                Self::False => return Self::False,
                Self::And(filters) => flattened.extend(filters),
                filter => flattened.push(filter),
            }
        }
        match flattened.len() {
            0 => Self::True,
            1 => flattened.pop().unwrap(),
            _ => Self::And(flattened),
        }
    }

    pub(super) fn or(filters: Vec<Self>) -> Self {
        let mut flattened = Vec::new();
        for filter in filters {
            match filter {
                Self::True => return Self::True,
                Self::False => {}
                Self::Or(filters) => flattened.extend(filters),
                filter => flattened.push(filter),
            }
        }
        match flattened.len() {
            0 => Self::False,
            1 => flattened.pop().unwrap(),
            _ => Self::Or(flattened),
        }
    }

    pub(super) fn not(filter: Self) -> Self {
        match filter {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Not(filter) => *filter,
            filter => Self::Not(Box::new(filter)),
        }
    }

    pub(crate) fn archetype_match(
        &self,
        target_count: &impl Fn(&[TypeId]) -> usize,
    ) -> ArchetypeFilterMatch {
        match self {
            Self::True => ArchetypeFilterMatch::Always,
            Self::False => ArchetypeFilterMatch::Never,
            Self::Count(type_ids, min, max) => {
                let count = target_count(type_ids);
                ArchetypeFilterMatch::from_bool(count >= *min && count <= *max)
            }
            Self::TemporalCount(type_ids, min, max, _) => {
                let count = target_count(type_ids);
                if min > max || *min > count {
                    ArchetypeFilterMatch::Never
                } else if *min == 0 && *max >= count {
                    ArchetypeFilterMatch::Always
                } else {
                    ArchetypeFilterMatch::Dynamic
                }
            }
            Self::Added(type_id) | Self::Changed(type_id) | Self::Modified(type_id) => {
                if target_count(std::slice::from_ref(type_id)) > 0 {
                    ArchetypeFilterMatch::Dynamic
                } else {
                    ArchetypeFilterMatch::Never
                }
            }
            Self::Spawned => ArchetypeFilterMatch::Dynamic,
            Self::And(filters) => filters
                .iter()
                .fold(ArchetypeFilterMatch::Always, |result, filter| {
                    result.and(filter.archetype_match(target_count))
                }),
            Self::Or(filters) => filters
                .iter()
                .fold(ArchetypeFilterMatch::Never, |result, filter| {
                    result.or(filter.archetype_match(target_count))
                }),
            Self::Not(filter) => filter.archetype_match(target_count).not(),
        }
    }

    fn has_trait_cardinality_filter(&self, scene: &Scene) -> bool {
        match self {
            Self::Count(type_ids, _, _) | Self::TemporalCount(type_ids, _, _, _) => {
                type_ids.iter().any(|type_id| {
                    scene
                        .query_targets(*type_id)
                        .iter()
                        .any(|target| target.component_type != *type_id)
                })
            }
            Self::And(filters) | Self::Or(filters) => filters
                .iter()
                .any(|filter| filter.has_trait_cardinality_filter(scene)),
            Self::Not(filter) => filter.has_trait_cardinality_filter(scene),
            Self::True
            | Self::False
            | Self::Added(_)
            | Self::Changed(_)
            | Self::Modified(_)
            | Self::Spawned => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArchetypeFilterMatch {
    Always,
    Never,
    Dynamic,
}

impl ArchetypeFilterMatch {
    fn from_bool(value: bool) -> Self {
        if value {
            Self::Always
        } else {
            Self::Never
        }
    }

    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Never, _) | (_, Self::Never) => Self::Never,
            (Self::Always, Self::Always) => Self::Always,
            _ => Self::Dynamic,
        }
    }

    fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::Always, _) | (_, Self::Always) => Self::Always,
            (Self::Never, Self::Never) => Self::Never,
            _ => Self::Dynamic,
        }
    }

    fn not(self) -> Self {
        match self {
            Self::Always => Self::Never,
            Self::Never => Self::Always,
            Self::Dynamic => Self::Dynamic,
        }
    }
}

#[derive(Clone)]
pub(crate) enum ResolvedQueryFilter {
    True,
    False,
    Added(ResolvedChangeFilter),
    Changed(ResolvedChangeFilter),
    Modified(ResolvedChangeFilter),
    TemporalCount(ResolvedTemporalCountFilter),
    Spawned,
    And(Vec<Self>),
    Or(Vec<Self>),
    Not(Box<Self>),
}

impl ResolvedQueryFilter {
    pub(crate) fn and(filters: Vec<Self>) -> Self {
        let mut flattened = Vec::new();
        for filter in filters {
            match filter {
                Self::True => {}
                Self::False => return Self::False,
                Self::And(filters) => flattened.extend(filters),
                filter => flattened.push(filter),
            }
        }
        match flattened.len() {
            0 => Self::True,
            1 => flattened.pop().unwrap(),
            _ => Self::And(flattened),
        }
    }

    pub(crate) fn or(filters: Vec<Self>) -> Self {
        let mut flattened = Vec::new();
        for filter in filters {
            match filter {
                Self::True => return Self::True,
                Self::False => {}
                Self::Or(filters) => flattened.extend(filters),
                filter => flattened.push(filter),
            }
        }
        match flattened.len() {
            0 => Self::False,
            1 => flattened.pop().unwrap(),
            _ => Self::Or(flattened),
        }
    }

    pub(crate) fn not(filter: Self) -> Self {
        match filter {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Not(filter) => *filter,
            filter => Self::Not(Box::new(filter)),
        }
    }

    pub(crate) fn is_false(&self) -> bool {
        matches!(self, Self::False)
    }

    pub(crate) fn is_true(&self) -> bool {
        matches!(self, Self::True)
    }

    pub(crate) unsafe fn may_match(
        &self,
        dense_change_state: &DenseChangeState,
        baseline_tick: Tick,
    ) -> bool {
        unsafe { self.may_match_summary(dense_change_state, baseline_tick, None) }
    }

    pub(crate) unsafe fn may_match_chunk(
        &self,
        dense_change_state: &DenseChangeState,
        baseline_tick: Tick,
        chunk: usize,
    ) -> bool {
        unsafe { self.may_match_summary(dense_change_state, baseline_tick, Some(chunk)) }
    }

    unsafe fn may_match_summary(
        &self,
        dense_change_state: &DenseChangeState,
        baseline_tick: Tick,
        chunk: Option<usize>,
    ) -> bool {
        match self {
            Self::True => true,
            Self::False => false,
            Self::Added(filter) => unsafe {
                temporal_targets_may_match(
                    dense_change_state,
                    &filter.targets,
                    baseline_tick,
                    TemporalFilterKind::Added,
                    chunk,
                )
            },
            Self::Changed(filter) => unsafe {
                temporal_targets_may_match(
                    dense_change_state,
                    &filter.targets,
                    baseline_tick,
                    TemporalFilterKind::Changed,
                    chunk,
                )
            },
            Self::Modified(filter) => unsafe {
                temporal_targets_may_match(
                    dense_change_state,
                    &filter.targets,
                    baseline_tick,
                    TemporalFilterKind::Modified,
                    chunk,
                )
            },
            Self::TemporalCount(filter) => {
                if filter.min == 0 {
                    true
                } else {
                    let mut possible = 0;
                    for column in filter.targets.0.iter() {
                        let Some(summary) =
                            (unsafe { temporal_summary(dense_change_state, *column, chunk) })
                        else {
                            continue;
                        };
                        if summary_tick(summary, filter.kind)
                            .is_some_and(|tick| tick_is_newer_than(tick, baseline_tick))
                        {
                            possible += 1;
                            if possible >= filter.min {
                                return true;
                            }
                        }
                    }
                    false
                }
            }
            Self::Spawned => true,
            Self::And(filters) => filters.iter().all(|filter| unsafe {
                filter.may_match_summary(dense_change_state, baseline_tick, chunk)
            }),
            Self::Or(filters) => filters.iter().any(|filter| unsafe {
                filter.may_match_summary(dense_change_state, baseline_tick, chunk)
            }),
            Self::Not(_) => true,
        }
    }

    pub(crate) unsafe fn matches(
        &self,
        dense_change_state: &DenseChangeState,
        spawn_ticks: *const HashMap<Entity, Tick>,
        entity: Entity,
        row: usize,
        baseline_tick: Tick,
        dense_lookups: &mut usize,
        spawn_lookups: &mut usize,
    ) -> bool {
        match self {
            Self::True => true,
            Self::False => false,
            Self::Added(filter) => unsafe {
                matches_change_filter(
                    dense_change_state,
                    row,
                    filter,
                    baseline_tick,
                    dense_lookups,
                    |state| state.added_tick,
                )
            },
            Self::Changed(filter) => unsafe {
                matches_change_filter(
                    dense_change_state,
                    row,
                    filter,
                    baseline_tick,
                    dense_lookups,
                    |state| state.changed_tick,
                )
            },
            Self::Modified(filter) => unsafe {
                matches_modified_filter(
                    dense_change_state,
                    row,
                    filter,
                    baseline_tick,
                    dense_lookups,
                )
            },
            Self::TemporalCount(filter) => unsafe {
                matches_temporal_count_filter(
                    dense_change_state,
                    row,
                    filter,
                    baseline_tick,
                    dense_lookups,
                )
            },
            Self::Spawned => unsafe {
                record_temporal_lookup(spawn_lookups);
                (&*spawn_ticks)
                    .get(&entity)
                    .is_some_and(|tick| tick_is_newer_than(*tick, baseline_tick))
            },
            Self::And(filters) => filters.iter().all(|filter| unsafe {
                filter.matches(
                    dense_change_state,
                    spawn_ticks,
                    entity,
                    row,
                    baseline_tick,
                    dense_lookups,
                    spawn_lookups,
                )
            }),
            Self::Or(filters) => filters.iter().any(|filter| unsafe {
                filter.matches(
                    dense_change_state,
                    spawn_ticks,
                    entity,
                    row,
                    baseline_tick,
                    dense_lookups,
                    spawn_lookups,
                )
            }),
            Self::Not(filter) => unsafe {
                !filter.matches(
                    dense_change_state,
                    spawn_ticks,
                    entity,
                    row,
                    baseline_tick,
                    dense_lookups,
                    spawn_lookups,
                )
            },
        }
    }
}

unsafe fn temporal_targets_may_match(
    dense_change_state: &DenseChangeState,
    targets: &ResolvedTemporalTargets,
    baseline_tick: Tick,
    kind: TemporalFilterKind,
    chunk: Option<usize>,
) -> bool {
    targets.0.iter().any(|column| {
        unsafe { temporal_summary(dense_change_state, *column, chunk) }
            .and_then(|summary| summary_tick(summary, kind))
            .is_some_and(|tick| tick_is_newer_than(tick, baseline_tick))
    })
}

unsafe fn temporal_summary(
    dense_change_state: &DenseChangeState,
    column: ColumnId,
    chunk: Option<usize>,
) -> Option<&crate::component_changes::ComponentChangeSummary> {
    if let Some(chunk) = chunk {
        unsafe { dense_change_state.chunk_summary(column, chunk) }
    } else {
        unsafe { dense_change_state.summary(column) }
    }
}

fn summary_tick(
    summary: &crate::component_changes::ComponentChangeSummary,
    kind: TemporalFilterKind,
) -> Option<Tick> {
    match kind {
        TemporalFilterKind::Added => summary.added_tick,
        TemporalFilterKind::Changed => summary.changed_tick,
        TemporalFilterKind::Modified => summary.modified_tick,
    }
}

unsafe fn matches_change_filter(
    dense_change_state: &DenseChangeState,
    row: usize,
    filter: &ResolvedChangeFilter,
    baseline_tick: Tick,
    dense_lookups: &mut usize,
    tick: impl Fn(&ComponentChangeState) -> Tick,
) -> bool {
    filter.targets.0.iter().any(|column| {
        record_temporal_lookup(dense_lookups);
        unsafe { dense_change_state.get(*column, row) }
            .is_some_and(|state| tick_is_newer_than(tick(state), baseline_tick))
    })
}

unsafe fn matches_modified_filter(
    dense_change_state: &DenseChangeState,
    row: usize,
    filter: &ResolvedChangeFilter,
    baseline_tick: Tick,
    dense_lookups: &mut usize,
) -> bool {
    filter.targets.0.iter().any(|column| {
        record_temporal_lookup(dense_lookups);
        unsafe { dense_change_state.get(*column, row) }.is_some_and(|state| {
            tick_is_newer_than(state.changed_tick, baseline_tick)
                && !tick_is_newer_than(state.added_tick, baseline_tick)
        })
    })
}

unsafe fn matches_temporal_count_filter(
    dense_change_state: &DenseChangeState,
    row: usize,
    filter: &ResolvedTemporalCountFilter,
    baseline_tick: Tick,
    dense_lookups: &mut usize,
) -> bool {
    let candidate_count = filter.targets.0.len();
    let mut count = 0;
    for (index, column) in filter.targets.0.iter().enumerate() {
        record_temporal_lookup(dense_lookups);
        let matched = unsafe { dense_change_state.get(*column, row) }
            .is_some_and(|state| temporal_component_matches(state, baseline_tick, filter.kind));
        if matched {
            count += 1;
            if count > filter.max {
                return false;
            }
        }
        if count + candidate_count - index - 1 < filter.min {
            return false;
        }
    }
    count >= filter.min
}

#[cfg(feature = "diagnostics")]
#[inline(always)]
fn record_temporal_lookup(counter: &mut usize) {
    *counter += 1;
}

#[cfg(not(feature = "diagnostics"))]
#[inline(always)]
fn record_temporal_lookup(_: &mut usize) {}

fn temporal_component_matches(
    state: &ComponentChangeState,
    since_tick: Tick,
    kind: TemporalFilterKind,
) -> bool {
    match kind {
        TemporalFilterKind::Added => tick_is_newer_than(state.added_tick, since_tick),
        TemporalFilterKind::Changed => tick_is_newer_than(state.changed_tick, since_tick),
        TemporalFilterKind::Modified => {
            tick_is_newer_than(state.changed_tick, since_tick)
                && !tick_is_newer_than(state.added_tick, since_tick)
        }
    }
}

fn tick_is_newer_than(tick: Tick, last_seen_tick: Tick) -> bool {
    tick != last_seen_tick && tick.wrapping_sub(last_seen_tick) <= (u32::MAX / 2)
}

#[derive(Default)]
pub(crate) struct SimpleQueryFilters {
    pub(crate) with_components: Vec<TypeId>,
    pub(crate) without_components: Vec<TypeId>,
    pub(crate) with_any_components: Vec<TypeId>,
    pub(crate) without_any_components: Vec<TypeId>,
}

impl SimpleQueryFilters {
    fn merge(&mut self, mut other: Self) -> bool {
        if !self.with_any_components.is_empty() && !other.with_any_components.is_empty() {
            return false;
        }
        self.with_components.append(&mut other.with_components);
        self.without_components
            .append(&mut other.without_components);
        if self.with_any_components.is_empty() {
            self.with_any_components = other.with_any_components;
        }
        self.without_any_components
            .append(&mut other.without_any_components);
        true
    }
}

pub(crate) struct QueryFilterState {
    pub(crate) expression: QueryFilterExpr,
    pub(crate) simple: Option<SimpleQueryFilters>,
}

impl QueryFilterState {
    pub(crate) fn has_trait_cardinality_filter(&self, scene: &Scene) -> bool {
        self.expression.has_trait_cardinality_filter(scene)
    }
}

fn with_type_id(expression: &QueryFilterExpr) -> Option<TypeId> {
    match expression {
        QueryFilterExpr::Count(type_ids, 1, usize::MAX) if type_ids.len() == 1 => {
            type_ids.first().copied()
        }
        _ => None,
    }
}

pub(super) fn simple_filters(expression: &QueryFilterExpr) -> Option<SimpleQueryFilters> {
    match expression {
        QueryFilterExpr::True
        | QueryFilterExpr::TemporalCount(_, _, _, _)
        | QueryFilterExpr::Added(_)
        | QueryFilterExpr::Changed(_)
        | QueryFilterExpr::Modified(_)
        | QueryFilterExpr::Spawned => Some(SimpleQueryFilters::default()),
        QueryFilterExpr::False => None,
        QueryFilterExpr::Count(type_ids, 1, usize::MAX) if type_ids.len() == 1 => {
            Some(SimpleQueryFilters {
                with_components: type_ids.to_vec(),
                ..Default::default()
            })
        }
        QueryFilterExpr::Count(type_ids, 1, usize::MAX) => Some(SimpleQueryFilters {
            with_any_components: type_ids.to_vec(),
            ..Default::default()
        }),
        QueryFilterExpr::Count(type_ids, 0, 0) if type_ids.len() == 1 => Some(SimpleQueryFilters {
            without_components: type_ids.to_vec(),
            ..Default::default()
        }),
        QueryFilterExpr::Count(type_ids, 0, 0) => Some(SimpleQueryFilters {
            without_any_components: type_ids.to_vec(),
            ..Default::default()
        }),
        QueryFilterExpr::Count(_, _, _) => None,
        QueryFilterExpr::Not(filter) => match filter.as_ref() {
            QueryFilterExpr::Count(type_ids, 1, usize::MAX) if type_ids.len() == 1 => {
                Some(SimpleQueryFilters {
                    without_components: type_ids.to_vec(),
                    ..Default::default()
                })
            }
            QueryFilterExpr::Count(type_ids, 1, usize::MAX) => Some(SimpleQueryFilters {
                without_any_components: type_ids.to_vec(),
                ..Default::default()
            }),
            QueryFilterExpr::Count(type_ids, 0, 0) if type_ids.len() == 1 => {
                Some(SimpleQueryFilters {
                    with_components: type_ids.to_vec(),
                    ..Default::default()
                })
            }
            QueryFilterExpr::Count(type_ids, 0, 0) => Some(SimpleQueryFilters {
                with_any_components: type_ids.to_vec(),
                ..Default::default()
            }),
            QueryFilterExpr::Or(filters)
                if filters.iter().all(|filter| with_type_id(filter).is_some()) =>
            {
                Some(SimpleQueryFilters {
                    without_any_components: filters.iter().filter_map(with_type_id).collect(),
                    ..Default::default()
                })
            }
            _ => None,
        },
        QueryFilterExpr::Or(filters)
            if filters.iter().all(|filter| with_type_id(filter).is_some()) =>
        {
            Some(SimpleQueryFilters {
                with_any_components: filters.iter().filter_map(with_type_id).collect(),
                ..Default::default()
            })
        }
        QueryFilterExpr::And(filters) => {
            let mut simple = SimpleQueryFilters::default();
            for filter in filters {
                if !simple.merge(simple_filters(filter)?) {
                    return None;
                }
            }
            Some(simple)
        }
        QueryFilterExpr::Or(_) => None,
    }
}
