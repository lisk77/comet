use super::*;
use crate::query_plan_cache::QueryPlanEntry;

pub struct Query<'a, Data, Filters = ()> {
    pub(crate) accesses: Vec<QueryAccess>,
    pub(crate) idx: usize,
    pub(crate) entity_ranges: Vec<QueryRange>,
    pub(crate) row_ranges: Vec<QueryRange>,
    pub(crate) selected_entities: Option<HashSet<Entity>>,
    pub(crate) selected_rows: Option<HashSet<(usize, usize)>>,
    pub(crate) concrete: bool,
    pub(crate) diagnostics: QueryDiagnostics,
    pub(crate) _marker: PhantomData<(&'a (), Data, Filters)>,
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
        offset = access_end;
    }
}

impl<'a, Data, Filters> Query<'a, Data, Filters> {
    pub(crate) fn from_state(
        scene: &'a Scene,
        declaration: QueryDeclaration,
        mut diagnostics: QueryDiagnostics,
    ) -> Self {
        let (layout, state) = declaration.into_legacy();
        let row_ranges = concrete_row_ranges(scene, &layout.components, &layout.amounts);
        let accesses = build_query_accesses(scene, &state, &layout, &mut diagnostics);
        diagnostics.finish_build(&layout, &accesses, row_ranges.len());
        Self {
            accesses,
            idx: 0,
            entity_ranges: layout.entity_ranges,
            row_ranges,
            selected_entities: None,
            selected_rows: None,
            concrete: false,
            diagnostics,
            _marker: PhantomData,
        }
    }

    pub(crate) fn from_concrete(
        scene: &'a Scene,
        spec: ConcreteQuerySpec,
        plan: Arc<[QueryPlanEntry]>,
        mut diagnostics: QueryDiagnostics,
    ) -> Self
    where
        Data: QueryData<'a>,
    {
        let layout = Data::layout();
        let row_ranges = concrete_row_ranges(scene, &layout.components, &layout.amounts);
        let mut accesses = bind_concrete_query_accesses(scene, &spec, &plan);
        clip_accesses(&mut accesses, &layout.entity_ranges, &row_ranges);
        diagnostics.finish_concrete_build(
            spec.component_count,
            spec.amount_count,
            layout.entity_ranges.len(),
            row_ranges.len(),
            &accesses,
        );
        Self {
            accesses,
            idx: 0,
            entity_ranges: Vec::new(),
            row_ranges: Vec::new(),
            selected_entities: None,
            selected_rows: None,
            concrete: true,
            diagnostics,
            _marker: PhantomData,
        }
    }

    pub(crate) fn from_state_mut(
        scene: &'a mut Scene,
        declaration: QueryDeclaration,
        mut diagnostics: QueryDiagnostics,
    ) -> Self {
        let (layout, state) = declaration.into_legacy();
        let row_ranges = concrete_row_ranges(scene, &layout.components, &layout.amounts);
        let accesses = build_query_accesses_mut(scene, &state, &layout, &mut diagnostics);
        diagnostics.finish_build(&layout, &accesses, row_ranges.len());
        Self {
            accesses,
            idx: 0,
            entity_ranges: layout.entity_ranges,
            row_ranges,
            selected_entities: None,
            selected_rows: None,
            concrete: false,
            diagnostics,
            _marker: PhantomData,
        }
    }

    pub(crate) fn from_concrete_mut(
        scene: &'a mut Scene,
        spec: ConcreteQuerySpec,
        plan: Arc<[QueryPlanEntry]>,
        mut diagnostics: QueryDiagnostics,
    ) -> Self
    where
        Data: QueryData<'a>,
    {
        let layout = Data::layout();
        let row_ranges = concrete_row_ranges(scene, &layout.components, &layout.amounts);
        let mut accesses = bind_concrete_query_accesses_mut(scene, &spec, &plan);
        clip_accesses(&mut accesses, &layout.entity_ranges, &row_ranges);
        diagnostics.finish_concrete_build(
            spec.component_count,
            spec.amount_count,
            layout.entity_ranges.len(),
            row_ranges.len(),
            &accesses,
        );
        Self {
            accesses,
            idx: 0,
            entity_ranges: Vec::new(),
            row_ranges: Vec::new(),
            selected_entities: None,
            selected_rows: None,
            concrete: true,
            diagnostics,
            _marker: PhantomData,
        }
    }

    pub fn baseline_tick(mut self, tick: Tick) -> Self {
        if self.concrete {
            return self;
        }
        for access in &mut self.accesses {
            unsafe {
                access.filter.set_baseline_tick(
                    tick,
                    access.change_state,
                    access.entities,
                    access.len,
                )
            };
        }
        self.selected_entities = None;
        self.selected_rows = None;
        self
    }
}

impl<Data, Filters> Drop for Query<'_, Data, Filters> {
    fn drop(&mut self) {
        self.diagnostics.publish();
    }
}
