use super::*;

#[derive(Clone)]
pub(in crate::query) struct QueryPlanEntry {
    pub(in crate::query) archetype: ArchetypeId,
    pub(in crate::query) columns: Columns,
    pub(in crate::query) amounts: Box<[usize]>,
    pub(in crate::query) filter: Option<Arc<ResolvedQueryFilter>>,
}

pub(in crate::query) struct QueryPlan {
    pub(in crate::query) entries: Vec<QueryPlanEntry>,
    pub(in crate::query) selectors: Selectors,
    pub(in crate::query) contiguous: bool,
    pub(in crate::query) static_strides: bool,
    pub(super) count_generation: AtomicU64,
    pub(super) count: AtomicUsize,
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
    pub(in crate::query) fn row_count(&self, scene: &Scene) -> usize {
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

pub(in crate::query) enum PlanRef<'a> {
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
    pub(super) plan: Arc<QueryPlan>,
    pub(super) concrete: Option<Arc<ConcreteRefresh>>,
    pub(super) structure: PlanVersion,
    pub(super) unfiltered: bool,
    #[cfg(feature = "diagnostics")]
    pub(super) fallback_reason: Option<&'static str>,
    #[cfg(feature = "diagnostics")]
    pub(super) combinations: usize,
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

impl CachedPlan {
    #[inline]
    pub(in crate::query) fn execution(&self) -> (&Arc<QueryPlan>, bool, bool) {
        (&self.plan, self.is_concrete(), self.unfiltered)
    }

    #[inline(always)]
    pub(in crate::query) fn update<'a, Data: QueryData<'a>, Filters: QueryFilterSet>(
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
    pub(super) fn refresh(&mut self, scene: &Scene, structure: PlanVersion, diagnostics: &mut QueryDiagnostics) {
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