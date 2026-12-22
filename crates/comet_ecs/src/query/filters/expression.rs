use super::*;

#[derive(Clone)]
pub(crate) struct TemporalFilter {
    columns: Arc<[ColumnId]>,
    min: usize,
    max: usize,
    kind: TemporalFilterKind,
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
    Count(Vec<TypeId>, usize, usize, Option<TemporalFilterKind>),
    Change(TypeId, TemporalFilterKind),
    Spawned,
    And(Vec<Self>),
    Or(Vec<Self>),
    Not(Box<Self>),
}

impl QueryFilterExpr {
    pub(super) fn count(
        type_ids: Vec<TypeId>,
        min: usize,
        max: usize,
        kind: Option<TemporalFilterKind>,
    ) -> Self {
        if min > max || (type_ids.is_empty() && min > 0) {
            Self::False
        } else if type_ids.is_empty() {
            Self::True
        } else {
            Self::Count(type_ids, min, max, kind)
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
}

#[derive(Clone)]
pub(crate) enum ResolvedQueryFilter {
    True,
    False,
    Temporal(TemporalFilter),
    Spawned,
    And(Vec<Self>),
    Or(Vec<Self>),
    Not(Box<Self>),
}

impl ResolvedQueryFilter {
    pub(crate) fn retained_bytes(&self) -> usize {
        use std::mem::{size_of, size_of_val};
        match self {
            Self::Temporal(filter) => size_of_val(filter.columns.as_ref()) + 2 * size_of::<usize>(),
            Self::And(filters) | Self::Or(filters) => {
                filters.capacity() * size_of::<Self>()
                    + filters.iter().map(Self::retained_bytes).sum::<usize>()
            }
            Self::Not(filter) => size_of::<Self>() + filter.retained_bytes(),
            _ => 0,
        }
    }

    pub(crate) fn temporal(
        columns: Vec<ColumnId>,
        min: usize,
        max: usize,
        kind: TemporalFilterKind,
    ) -> Self {
        if min > columns.len() {
            Self::False
        } else if min == 0 && max >= columns.len() {
            Self::True
        } else {
            Self::Temporal(TemporalFilter {
                columns: columns.into(),
                min,
                max,
                kind,
            })
        }
    }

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
            Self::Temporal(filter) => {
                filter
                    .columns
                    .iter()
                    .filter(|&&column| {
                        unsafe { temporal_summary(dense_change_state, column, chunk) }
                            .and_then(|summary| summary_tick(summary, filter.kind))
                            .is_some_and(|tick| tick_is_newer_than(tick, baseline_tick))
                    })
                    .take(filter.min)
                    .count()
                    == filter.min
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
            Self::Temporal(filter) => unsafe {
                filter.matches(dense_change_state, row, baseline_tick, dense_lookups)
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

impl TemporalFilter {
    unsafe fn matches(
        &self,
        dense_change_state: &DenseChangeState,
        row: usize,
        baseline_tick: Tick,
        dense_lookups: &mut usize,
    ) -> bool {
        unsafe {
            match self.kind {
                TemporalFilterKind::Added => {
                    self.matches_columns(dense_change_state, row, dense_lookups, |state| {
                        tick_is_newer_than(state.added_tick, baseline_tick)
                    })
                }
                TemporalFilterKind::Changed => {
                    self.matches_columns(dense_change_state, row, dense_lookups, |state| {
                        tick_is_newer_than(state.changed_tick, baseline_tick)
                    })
                }
                TemporalFilterKind::Modified => {
                    self.matches_columns(dense_change_state, row, dense_lookups, |state| {
                        tick_is_newer_than(state.changed_tick, baseline_tick)
                            && !tick_is_newer_than(state.added_tick, baseline_tick)
                    })
                }
            }
        }
    }

    unsafe fn matches_columns(
        &self,
        dense_change_state: &DenseChangeState,
        row: usize,
        dense_lookups: &mut usize,
        matches_tick: impl Fn(&ComponentChangeState) -> bool,
    ) -> bool {
        let mut matches = |column| {
            record_temporal_lookup(dense_lookups);
            unsafe { dense_change_state.get(column, row) }.is_some_and(&matches_tick)
        };
        if self.min == 1 && self.max == usize::MAX {
            return self.columns.iter().copied().any(matches);
        }

        let mut count = 0;
        for (index, &column) in self.columns.iter().enumerate() {
            if matches(column) {
                count += 1;
                if count > self.max {
                    return false;
                }
                if self.max == usize::MAX && count >= self.min {
                    return true;
                }
            }
            if count + self.columns.len() - index - 1 < self.min {
                return false;
            }
        }
        count >= self.min
    }
}

#[cfg(feature = "diagnostics")]
#[inline(always)]
fn record_temporal_lookup(counter: &mut usize) {
    *counter += 1;
}

#[cfg(not(feature = "diagnostics"))]
#[inline(always)]
fn record_temporal_lookup(_: &mut usize) {}

fn tick_is_newer_than(tick: Tick, last_seen_tick: Tick) -> bool {
    tick != last_seen_tick && tick.wrapping_sub(last_seen_tick) <= (u32::MAX / 2)
}
