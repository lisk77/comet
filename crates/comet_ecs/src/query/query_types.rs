use super::binding::{bind_query_plan, bind_query_plan_mut, LazyShared};
use super::planner::QueryPlan;
use super::*;
use std::ops::Range as RowWindow;

pub struct Query<'a, Data, Filters = ()> {
    pub(crate) accesses: Vec<QueryAccess>,
    pub(super) lazy_shared: Option<LazyShared<'a>>,
    pub(crate) idx: usize,
    pub(super) selection: Selection,
    pub(crate) baseline_tick: Tick,
    pub(crate) temporal_prepared: bool,
    pub(crate) direct: bool,
    pub(super) writes: bool,
    pub(crate) diagnostics: QueryDiagnostics,
    pub(crate) _marker: PhantomData<(&'a (), Data, Filters)>,
}

pub(super) enum Selection {
    All,
    Stream {
        window: RowWindow<usize>,
        rank: usize,
    },
    Buffered {
        entity_ranges: Vec<QueryRange>,
        row_ranges: Vec<QueryRange>,
        rows: Option<std::vec::IntoIter<(usize, usize, Entity)>>,
        recheck: bool,
    },
}

fn clip_accesses(
    accesses: &mut [QueryAccess],
    entity_ranges: &[QueryRange],
    row_ranges: &[QueryRange],
) {
    let mut start = 0;
    let mut end = accesses.iter().map(|access| access.len).sum();
    for range in entity_ranges.iter().chain(row_ranges) {
        (start, end) = range.clip(start, end);
    }

    let mut offset = 0;
    for access in accesses {
        let access_end = offset + access.len;
        access.row = start.saturating_sub(offset).min(access.len);
        access.len = end.saturating_sub(offset).min(access.len);
        access.full_len = access.len;
        offset = access_end;
    }
}

impl<'a, Data, Filters> Query<'a, Data, Filters> {
    pub(super) fn from_plan(
        scene: &'a Scene,
        plan: Arc<QueryPlan>,
        mut diagnostics: QueryDiagnostics,
    ) -> Self {
        let baseline = scene.default_query_since_tick();
        if !plan.writes
            && plan.entity_ranges.is_empty()
            && plan.row_ranges.is_empty()
            && (plan.direct || plan.entries.iter().all(|entry| entry.filter.is_none()))
        {
            let component_count = plan.component_count;
            let amount_count = plan.amount_count;
            let lazy_shared = LazyShared::new(scene, plan);
            diagnostics.finish_build(
                component_count,
                amount_count,
                0,
                0,
                lazy_shared.len(),
                || lazy_shared.remaining_rows(),
            );
            return Self {
                accesses: Vec::new(),
                lazy_shared: Some(lazy_shared),
                idx: 0,
                selection: Selection::All,
                baseline_tick: baseline,
                temporal_prepared: false,
                direct: true,
                writes: false,
                diagnostics,
                _marker: PhantomData,
            };
        }
        let casters = (!plan.casters.is_empty()).then_some(plan.casters.as_slice());
        let accesses = bind_query_plan(scene, &plan.entries, casters, plan.amount_count);
        Self::from_accesses(accesses, &plan, baseline, diagnostics)
    }

    pub(super) fn from_plan_mut(
        scene: &'a mut Scene,
        plan: &QueryPlan,
        diagnostics: QueryDiagnostics,
    ) -> Self {
        let baseline = scene.default_query_since_tick();
        let casters = (!plan.casters.is_empty()).then_some(plan.casters.as_slice());
        let accesses = bind_query_plan_mut(scene, &plan.entries, casters, plan.amount_count);
        Self::from_accesses(accesses, plan, baseline, diagnostics)
    }

    fn from_accesses(
        mut accesses: Vec<QueryAccess>,
        plan: &QueryPlan,
        baseline_tick: Tick,
        mut diagnostics: QueryDiagnostics,
    ) -> Self {
        let recheck = plan.writes && !plan.casters.is_empty();
        let selection = if plan.direct {
            if !plan.entity_ranges.is_empty() || !plan.row_ranges.is_empty() {
                clip_accesses(&mut accesses, &plan.entity_ranges, &plan.row_ranges);
            }
            Selection::All
        } else if plan.entity_ranges.is_empty() && plan.row_ranges.is_empty() {
            Selection::All
        } else if plan.entity_ranges.is_empty()
            && !plan.row_ranges.iter().any(|range| range.needs_length())
            && !recheck
        {
            Selection::Stream {
                window: QueryRange::window(&plan.row_ranges, usize::MAX),
                rank: 0,
            }
        } else {
            Selection::Buffered {
                entity_ranges: plan.entity_ranges.clone(),
                row_ranges: plan.row_ranges.clone(),
                rows: None,
                recheck,
            }
        };
        let direct = plan.direct
            || (matches!(&selection, Selection::All)
                && accesses.iter().all(|access| access.filter.is_none()));
        diagnostics.finish_build(
            plan.component_count,
            plan.amount_count,
            plan.entity_ranges.len(),
            plan.row_ranges.len(),
            accesses.len(),
            || accesses.iter().map(|access| access.len).sum(),
        );
        Self {
            accesses,
            lazy_shared: None,
            idx: 0,
            selection,
            baseline_tick,
            temporal_prepared: false,
            direct,
            writes: plan.writes,
            diagnostics,
            _marker: PhantomData,
        }
    }

    pub fn baseline_tick(mut self, tick: Tick) -> Self {
        self.baseline_tick = tick;
        if self.temporal_prepared {
            for access in &mut self.accesses {
                access.len = access.full_len;
            }
            self.temporal_prepared = false;
            self.rebase_selection();
        }
        self
    }
}
