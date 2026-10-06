use crate::{Entity, Tick};
use std::any::TypeId;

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
}

impl ComponentChangeColumn {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            states: Vec::with_capacity(capacity),
            summary: ComponentChangeSummary::default(),
        }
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

fn record_latest(latest: &mut Option<Tick>, tick: Tick) {
    if latest.is_none_or(|current| tick_is_newer_than(tick, current)) {
        *latest = Some(tick);
    }
}

pub(crate) fn tick_is_newer_than(tick: Tick, baseline_tick: Tick) -> bool {
    tick != baseline_tick && tick.wrapping_sub(baseline_tick) <= (u32::MAX / 2)
}
