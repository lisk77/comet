use super::*;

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
        mut diagnostics: QueryDiagnostics,
    ) -> Self {
        let accesses = build_concrete_query_accesses(scene, &spec, &mut diagnostics);
        diagnostics.finish_concrete_build(spec.component_count, &accesses);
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
        mut diagnostics: QueryDiagnostics,
    ) -> Self {
        let accesses = build_concrete_query_accesses_mut(scene, &spec, &mut diagnostics);
        diagnostics.finish_concrete_build(spec.component_count, &accesses);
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
