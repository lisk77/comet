use super::*;

impl Scene {
    pub(crate) fn component_id(&self, type_id: TypeId) -> Option<ComponentId> {
        self.component_index.get(&type_id).copied()
    }

    pub(crate) fn query_identity(&self) -> u64 {
        self.query_identity
    }

    #[inline(always)]
    pub(super) fn bump_population_generation(&mut self) {
        self.population_generation = self
            .population_generation
            .checked_add(1)
            .expect("population generation exhausted");
    }

    #[inline(always)]
    pub(crate) fn population_generation(&self) -> u64 {
        self.population_generation
    }

    #[inline(always)]
    pub(crate) fn query_generation(&self) -> usize {
        self.query_generation
    }

    pub(crate) fn query_structure_state(&self) -> (usize, usize, usize, usize) {
        (
            self.component_registry_generation,
            self.query_generation,
            self.archetype_rebuild_generation,
            self.archetypes.len(),
        )
    }

    /// Sets the estimated query plan cache budget in bytes.
    /// The default is 16 MiB. Zero disables caching.
    pub fn set_query_cache_budget(&mut self, bytes: usize) {
        self.query_plan_cache.get_mut().set_budget(bytes);
    }

    /// Returns the configured query plan cache budget in bytes.
    pub fn query_cache_budget(&self) -> usize {
        self.query_plan_cache.borrow().budget()
    }

    /// Returns the estimated retained plan memory, excluding allocator and hash table overhead.
    pub fn query_cache_usage(&self) -> usize {
        self.query_plan_cache.borrow().retained_bytes()
    }

    pub(crate) fn cached_query(&self, id: QueryId) -> Option<CachedPlan> {
        self.query_plan_cache.borrow_mut().get(id)
    }

    pub(crate) fn cache_query(&self, id: QueryId, plan: CachedPlan) -> bool {
        self.query_plan_cache.borrow_mut().insert(id, plan)
    }

    pub(crate) fn remove_cached_query(&self, id: QueryId) {
        self.query_plan_cache.borrow_mut().remove(id);
    }

    pub(crate) fn archetypes(&self) -> &crate::archetypes::Archetypes {
        &self.archetypes
    }

    pub(crate) fn query_target_registry(&self) -> &QueryTargetRegistry {
        &self.query_target_registry
    }

    pub(crate) fn query_targets(&self, target_type: TypeId) -> &[QueryTarget] {
        self.query_target_registry.targets(target_type)
    }

    pub(crate) fn query_spawn_ticks(&self) -> &HashMap<Entity, Tick> {
        &self.entity_spawn_ticks
    }

    pub(crate) fn query_parts_mut(
        &mut self,
    ) -> (
        &mut crate::archetypes::Archetypes,
        &HashMap<Entity, Tick>,
        Tick,
        &QueryTargetRegistry,
    ) {
        (
            &mut self.archetypes,
            &self.entity_spawn_ticks,
            self.component_event_tick,
            &self.query_target_registry,
        )
    }
}
