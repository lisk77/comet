use crate::{Entity, Tick};
use std::any::TypeId;

pub(crate) const CHANGE_CHUNK_LEN: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComponentChange {
    pub entity: Entity,
    pub component_type: TypeId,
}

#[derive(Clone, Copy)]
pub(crate) struct ComponentChangeState {
    pub(crate) added_tick: Tick,
    pub(crate) changed_tick: Tick,
}

pub(crate) struct ComponentChangeColumn {
    pub(crate) states: Vec<ComponentChangeState>,
    pub(crate) summary: ComponentChangeSummary,
    pub(crate) chunk_summaries: Vec<ComponentChangeSummary>,
}

impl ComponentChangeColumn {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            states: Vec::with_capacity(capacity),
            summary: ComponentChangeSummary::default(),
            chunk_summaries: Vec::with_capacity(capacity.div_ceil(CHANGE_CHUNK_LEN)),
        }
    }

    pub(crate) fn push_added(&mut self, state: ComponentChangeState) {
        let row = self.states.len();
        self.states.push(state);
        self.record_added(row, state.added_tick);
    }

    pub(crate) fn reserve(&mut self, additional: usize) {
        self.states.reserve(additional);
        self.chunk_summaries.reserve(
            (self.states.len() + additional)
                .div_ceil(CHANGE_CHUNK_LEN)
                .saturating_sub(self.chunk_summaries.len()),
        );
    }

    pub(crate) fn record_added(&mut self, row: usize, tick: Tick) {
        self.summary.record_added(tick);
        self.chunk_summary_mut(row).record_added(tick);
    }

    pub(crate) fn record_changed(&mut self, row: usize, tick: Tick) {
        self.summary.record_changed(tick);
        self.chunk_summaries[row / CHANGE_CHUNK_LEN].record_changed(tick);
    }

    pub(crate) fn record_state(&mut self, row: usize, state: ComponentChangeState) {
        self.summary.record_state(state);
        self.chunk_summary_mut(row).record_state(state);
    }

    pub(crate) fn chunk_summary(&self, chunk: usize) -> Option<&ComponentChangeSummary> {
        self.chunk_summaries.get(chunk)
    }

    fn chunk_summary_mut(&mut self, row: usize) -> &mut ComponentChangeSummary {
        let chunk = row / CHANGE_CHUNK_LEN;
        if self.chunk_summaries.len() <= chunk {
            self.chunk_summaries
                .resize(chunk + 1, ComponentChangeSummary::default());
        }
        &mut self.chunk_summaries[chunk]
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct ComponentChangeSummary {
    pub(crate) added_tick: Option<Tick>,
    pub(crate) changed_tick: Option<Tick>,
    pub(crate) modified_tick: Option<Tick>,
}

impl ComponentChangeSummary {
    pub(crate) fn record_added(&mut self, tick: Tick) {
        if self.added_tick == Some(tick) && self.changed_tick == Some(tick) {
            return;
        }
        record_latest(&mut self.added_tick, tick);
        record_latest(&mut self.changed_tick, tick);
    }

    #[inline(always)]
    pub(crate) fn record_changed(&mut self, tick: Tick) {
        if self.changed_tick == Some(tick) && self.modified_tick == Some(tick) {
            return;
        }
        record_latest(&mut self.changed_tick, tick);
        record_latest(&mut self.modified_tick, tick);
    }

    pub(crate) fn record_state(&mut self, state: ComponentChangeState) {
        record_latest(&mut self.added_tick, state.added_tick);
        record_latest(&mut self.changed_tick, state.changed_tick);
        if state.changed_tick != state.added_tick {
            record_latest(&mut self.modified_tick, state.changed_tick);
        }
    }
}

#[inline(always)]
fn record_latest(latest: &mut Option<Tick>, tick: Tick) {
    if latest.is_none_or(|current| tick_is_newer_than(tick, current)) {
        *latest = Some(tick);
    }
}

#[inline(always)]
pub(crate) fn tick_is_newer_than(tick: Tick, baseline_tick: Tick) -> bool {
    tick != baseline_tick && tick.wrapping_sub(baseline_tick) <= (u32::MAX / 2)
}
