use super::binding::{bind_query_plan, bind_query_plan_mut, LazyShared};
use super::planner::QueryPlan;
use super::*;
use std::ops::Range as RowWindow;

pub struct Query<'a, Data: QueryItem<'a>, Filters = ()> {
    pub(crate) accesses: Vec<QueryAccess>,
    pub(super) cursor: Option<BoundCursor<Data::Bound>>,
    pub(super) retain_binding: bool,
    pub(super) lazy_shared: Option<LazyShared<'a>>,
    pub(crate) idx: usize,
    pub(super) selection: Selection,
    pub(crate) baseline_tick: Tick,
    pub(crate) temporal_prepared: bool,
    pub(crate) direct: bool,
    pub(crate) diagnostics: QueryDiagnostics,
    pub(crate) _marker: PhantomData<(&'a (), Data, Filters)>,
}

pub(super) struct BoundCursor<B> {
    pub(super) rows: RowWindow<usize>,
    pub(super) columns: B,
}

pub(super) enum Selection {
    All,
    Stream {
        window: RowWindow<usize>,
        rank: usize,
    },
    Buffered {
        selectors: Selectors,
        rows: Option<std::vec::IntoIter<(usize, usize, Entity)>>,
        recheck: bool,
    },
}

fn clip_accesses(accesses: &mut [QueryAccess], selectors: &Selectors) {
    let mut start = 0;
    let mut end = accesses.iter().map(|access| access.len).sum();
    for range in selectors.entities.iter().chain(&selectors.results) {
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

impl<'a, Data: QueryItem<'a>, Filters> Query<'a, Data, Filters> {
    pub(super) fn from_plan(
        scene: &'a Scene,
        plan: Arc<QueryPlan>,
        concrete: bool,
        unfiltered: bool,
        diagnostics: QueryDiagnostics,
    ) -> Self
    where
        Data: QueryData<'a>,
    {
        #[cfg(feature = "diagnostics")]
        let mut diagnostics = diagnostics;
        let baseline = scene.default_query_since_tick();
        let component_types = if concrete {
            &[][..]
        } else {
            Data::COMPONENT_TYPES
        };
        if !Data::WRITES && plan.selectors.is_empty() && unfiltered {
            let lazy_shared = LazyShared::new(scene, plan, component_types);
            #[cfg(feature = "diagnostics")]
            Self::finish_build(&mut diagnostics, 0, 0, lazy_shared.len(), || {
                lazy_shared.remaining_rows()
            });
            return Self {
                accesses: Vec::new(),
                cursor: None,
                retain_binding: Data::WIDE_FETCH && !concrete,
                lazy_shared: Some(lazy_shared),
                idx: 0,
                selection: Selection::All,
                baseline_tick: baseline,
                temporal_prepared: false,
                direct: true,
                diagnostics,
                _marker: PhantomData,
            };
        }
        let accesses = bind_query_plan(scene, &plan.entries, component_types);
        Self::from_accesses(accesses, &plan, concrete, unfiltered, baseline, diagnostics)
    }

    pub(super) fn from_plan_mut(
        scene: &'a mut Scene,
        plan: &QueryPlan,
        concrete: bool,
        unfiltered: bool,
        diagnostics: QueryDiagnostics,
    ) -> Self
    where
        Data: QueryData<'a>,
    {
        let baseline = scene.default_query_since_tick();
        let component_types = if concrete {
            &[][..]
        } else {
            Data::COMPONENT_TYPES
        };
        let accesses = bind_query_plan_mut(scene, &plan.entries, component_types, concrete);
        Self::from_accesses(accesses, plan, concrete, unfiltered, baseline, diagnostics)
    }

    fn from_accesses(
        mut accesses: Vec<QueryAccess>,
        plan: &QueryPlan,
        concrete: bool,
        unfiltered: bool,
        baseline_tick: Tick,
        diagnostics: QueryDiagnostics,
    ) -> Self
    where
        Data: QueryData<'a>,
    {
        #[cfg(feature = "diagnostics")]
        let mut diagnostics = diagnostics;
        let selectors = &plan.selectors;
        let recheck = Data::WRITES && !concrete && !plan.entries.is_empty();
        let selection = if selectors.is_empty() {
            Selection::All
        } else if concrete && unfiltered {
            clip_accesses(&mut accesses, selectors);
            Selection::All
        } else if selectors.entities.is_empty()
            && !selectors.results.iter().any(|range| range.needs_length())
            && !recheck
        {
            Selection::Stream {
                window: Selector::window(&selectors.results, usize::MAX),
                rank: 0,
            }
        } else {
            Selection::Buffered {
                selectors: selectors.clone(),
                rows: None,
                recheck,
            }
        };
        let direct = unfiltered && matches!(&selection, Selection::All);
        #[cfg(feature = "diagnostics")]
        Self::finish_build(
            &mut diagnostics,
            selectors.entities.len(),
            selectors.results.len(),
            accesses.len(),
            || accesses.iter().map(|access| access.len).sum(),
        );
        Self {
            accesses,
            cursor: None,
            retain_binding: false,
            lazy_shared: None,
            idx: 0,
            selection,
            baseline_tick,
            temporal_prepared: false,
            direct,
            diagnostics,
            _marker: PhantomData,
        }
    }

    #[cfg(feature = "diagnostics")]
    fn finish_build(
        diagnostics: &mut QueryDiagnostics,
        entities: usize,
        results: usize,
        accesses: usize,
        rows: impl FnOnce() -> usize,
    ) where
        Data: QueryData<'a>,
    {
        use super::query_data::ProjectionKind;
        let mut components = 0;
        let mut amounts = 0;
        for projection in Data::projections() {
            match projection.kind {
                ProjectionKind::Component { .. } => components += 1,
                ProjectionKind::Amount { .. } => amounts += 1,
                ProjectionKind::Entity => {}
            }
        }
        diagnostics.finish_build(components, amounts, entities, results, accesses, rows);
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
