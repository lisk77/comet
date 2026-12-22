use super::binding::{bind_query_plan, bind_query_plan_mut, LazyMut, LazyShared};
use super::planner::{PlanRef, QueryPlan};
use super::*;
use std::ops::Range as RowWindow;

pub struct Query<'a, Data: QueryItem<'a>, Filters = ()> {
    pub(super) cursor: BoundCursor<Data::Bound>,
    pub(super) state: Traversal<'a>,
    pub(crate) _marker: PhantomData<(&'a (), Data, Filters)>,
}

pub struct QueryState<Data, Filters = ()> {
    plan: CachedPlan,
    scene: u64,
    marker: PhantomData<fn() -> (Data, Filters)>,
}

#[allow(private_bounds)]
impl<Data, Filters> QueryState<Data, Filters>
where
    Data: QueryData<'static>,
    Filters: QueryFilterSet,
{
    pub fn new(scene: &Scene) -> Self {
        let mut diagnostics = QueryDiagnostics::new::<Data, Filters>(
            Data::WRITES,
            scene.archetypes().len(),
            QueryId::of::<Data, Filters>(),
        );
        diagnostics.begin_planning();
        let plan = super::planner::build_plan::<Data, Filters>(
            scene,
            scene.query_structure_state(),
            &mut diagnostics,
        );
        #[cfg(feature = "diagnostics")]
        {
            let (resolved, _, _) = plan.execution();
            QueryTraversal::finish_build::<Data>(
                &mut diagnostics,
                resolved.selectors.entities.len(),
                resolved.selectors.results.len(),
                resolved.entries.len(),
                || {
                    resolved
                        .entries
                        .iter()
                        .map(|entry| scene.archetypes().get(entry.archetype).len())
                        .sum()
                },
            );
        }
        Self {
            plan,
            scene: scene.query_identity(),
            marker: PhantomData,
        }
    }

    #[inline(always)]
    fn prepare(&mut self, scene: &Scene, diagnostics: &mut QueryDiagnostics) {
        if self.scene == scene.query_identity() {
            self.plan.update::<Data, Filters>(scene, diagnostics);
        } else {
            diagnostics.begin_planning();
            self.plan = super::planner::build_plan::<Data, Filters>(
                scene,
                scene.query_structure_state(),
                diagnostics,
            );
            self.scene = scene.query_identity();
        }
    }

    #[inline(always)]
    pub fn query<'a>(&'a mut self, scene: &'a Scene) -> Query<'a, Data::Rebind<'a>, Filters>
    where
        Data::Rebind<'a>: query_data::ReadQueryData<'a>,
    {
        let mut diagnostics = QueryDiagnostics::new::<Data, Filters>(
            false,
            scene.archetypes().len(),
            QueryId::of::<Data, Filters>(),
        );
        self.prepare(scene, &mut diagnostics);
        let (plan, concrete, unfiltered) = self.plan.execution();
        Query::from_plan(
            scene,
            PlanRef::Borrowed(plan),
            concrete,
            unfiltered,
            diagnostics,
        )
    }

    #[inline(always)]
    pub fn query_mut<'a>(&'a mut self, scene: &'a mut Scene) -> Query<'a, Data::Rebind<'a>, Filters>
    where
        Data::Rebind<'a>: QueryData<'a>,
    {
        let mut diagnostics = QueryDiagnostics::new::<Data, Filters>(
            true,
            scene.archetypes().len(),
            QueryId::of::<Data, Filters>(),
        );
        self.prepare(scene, &mut diagnostics);
        let (plan, concrete, unfiltered) = self.plan.execution();
        if Data::WRITES {
            Query::from_plan_mut(
                scene,
                PlanRef::Borrowed(plan),
                concrete,
                unfiltered,
                diagnostics,
            )
        } else {
            Query::from_plan(
                scene,
                PlanRef::Borrowed(plan),
                concrete,
                unfiltered,
                diagnostics,
            )
        }
    }
}

pub(super) enum Traversal<'a> {
    Direct {
        lazy: LazyShared<'a>,
        diagnostics: QueryDiagnostics,
    },
    DirectMut {
        lazy: LazyMut<'a>,
        diagnostics: QueryDiagnostics,
    },
    General(QueryTraversal<'a>),
}

pub(super) struct QueryTraversal<'a> {
    pub(crate) accesses: Vec<QueryAccess>,
    pub(super) lazy_shared: Option<LazyShared<'a>>,
    pub(crate) idx: usize,
    pub(super) selection: Selection,
    pub(crate) baseline_tick: Tick,
    pub(crate) temporal_prepared: bool,
    pub(crate) direct: bool,
    pub(crate) diagnostics: QueryDiagnostics,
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

impl<'a> QueryTraversal<'a> {
    fn from_plan<Data: QueryData<'a>>(
        scene: &'a Scene,
        plan: PlanRef<'a>,
        concrete: bool,
        unfiltered: bool,
        diagnostics: QueryDiagnostics,
    ) -> Self {
        #[cfg(feature = "diagnostics")]
        let mut diagnostics = diagnostics;
        let baseline = scene.default_query_since_tick();
        if !Data::WRITES && plan.selectors.is_empty() && unfiltered {
            let lazy_shared = LazyShared::new(scene, plan, concrete);
            #[cfg(feature = "diagnostics")]
            Self::finish_build::<Data>(&mut diagnostics, 0, 0, lazy_shared.len(), || {
                lazy_shared.remaining_rows()
            });
            return Self {
                accesses: Vec::new(),
                lazy_shared: Some(lazy_shared),
                idx: 0,
                selection: Selection::All,
                baseline_tick: baseline,
                temporal_prepared: false,
                direct: true,
                diagnostics,
            };
        }
        let accesses = bind_query_plan(scene, &plan.entries, concrete);
        Self::from_accesses::<Data>(accesses, &plan, concrete, unfiltered, baseline, diagnostics)
    }

    fn from_plan_mut<Data: QueryData<'a>>(
        scene: &'a mut Scene,
        plan: &QueryPlan,
        concrete: bool,
        unfiltered: bool,
        diagnostics: QueryDiagnostics,
    ) -> Self {
        let baseline = scene.default_query_since_tick();
        let accesses = bind_query_plan_mut(scene, &plan.entries, concrete);
        Self::from_accesses::<Data>(accesses, plan, concrete, unfiltered, baseline, diagnostics)
    }

    fn from_accesses<Data: QueryData<'a>>(
        mut accesses: Vec<QueryAccess>,
        plan: &QueryPlan,
        concrete: bool,
        unfiltered: bool,
        baseline_tick: Tick,
        diagnostics: QueryDiagnostics,
    ) -> Self {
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
        Self::finish_build::<Data>(
            &mut diagnostics,
            selectors.entities.len(),
            selectors.results.len(),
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
            diagnostics,
        }
    }

    #[cfg(feature = "diagnostics")]
    fn finish_build<Data: QueryData<'a>>(
        diagnostics: &mut QueryDiagnostics,
        entities: usize,
        results: usize,
        accesses: usize,
        rows: impl FnOnce() -> usize,
    ) {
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
}

impl<'a, Data: QueryItem<'a>, Filters> Query<'a, Data, Filters> {
    #[inline(always)]
    pub(super) fn from_plan(
        scene: &'a Scene,
        plan: PlanRef<'a>,
        concrete: bool,
        unfiltered: bool,
        diagnostics: QueryDiagnostics,
    ) -> Self
    where
        Data: QueryData<'a>,
    {
        let state = if !Data::WRITES
            && unfiltered
            && plan.selectors.is_empty()
            && (concrete || Data::WIDE_FETCH && plan.contiguous)
        {
            let lazy = LazyShared::new(scene, plan, concrete);
            #[cfg(feature = "diagnostics")]
            let mut diagnostics = diagnostics;
            #[cfg(feature = "diagnostics")]
            QueryTraversal::finish_build::<Data>(&mut diagnostics, 0, 0, lazy.len(), || {
                lazy.remaining_rows()
            });
            Traversal::Direct { lazy, diagnostics }
        } else {
            Traversal::General(QueryTraversal::from_plan::<Data>(
                scene,
                plan,
                concrete,
                unfiltered,
                diagnostics,
            ))
        };
        Self {
            cursor: BoundCursor {
                rows: 0..0,
                columns: Data::empty_cursor(),
            },
            state,
            _marker: PhantomData,
        }
    }

    #[inline(always)]
    pub(super) fn from_plan_mut(
        scene: &'a mut Scene,
        plan: PlanRef<'a>,
        concrete: bool,
        unfiltered: bool,
        diagnostics: QueryDiagnostics,
    ) -> Self
    where
        Data: QueryData<'a>,
    {
        let state = if concrete && unfiltered && plan.selectors.is_empty() {
            let lazy = LazyMut::new(scene, plan);
            #[cfg(feature = "diagnostics")]
            let mut diagnostics = diagnostics;
            #[cfg(feature = "diagnostics")]
            QueryTraversal::finish_build::<Data>(&mut diagnostics, 0, 0, lazy.len(), || {
                lazy.remaining_rows()
            });
            Traversal::DirectMut { lazy, diagnostics }
        } else {
            Traversal::General(QueryTraversal::from_plan_mut::<Data>(
                scene,
                &plan,
                concrete,
                unfiltered,
                diagnostics,
            ))
        };
        Self {
            cursor: BoundCursor {
                rows: 0..0,
                columns: Data::empty_cursor(),
            },
            state,
            _marker: PhantomData,
        }
    }

    pub fn baseline_tick(mut self, tick: Tick) -> Self {
        if let Traversal::General(state) = &mut self.state {
            state.baseline_tick = tick;
            if state.temporal_prepared {
                for access in &mut state.accesses {
                    access.len = access.full_len;
                }
                state.temporal_prepared = false;
                state.rebase_selection();
            }
        }
        self
    }
}
