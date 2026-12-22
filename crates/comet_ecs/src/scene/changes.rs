use super::*;

impl Scene {
    /// Returns the tick used to stamp component add/change/remove events.
    pub fn component_event_tick(&self) -> Tick {
        self.component_event_tick
    }

    /// Sets the current logical tick used to stamp component add/change/remove events.
    pub fn set_component_event_tick(&mut self, tick: Tick) {
        self.component_event_tick = tick;
    }

    /// Returns the default baseline used by temporal query filters like `Added<T>` and `Changed<T>`.
    pub fn default_query_since_tick(&self) -> Tick {
        self.default_query_since_tick
    }

    /// Sets the default baseline used by temporal query filters like `Added<T>` and `Changed<T>`.
    pub fn set_default_query_since_tick(&mut self, tick: Tick) {
        self.default_query_since_tick = tick;
    }

    /// Advances the component-event tick by one and returns it.
    pub fn advance_component_event_tick(&mut self) -> Tick {
        self.component_event_tick = self.component_event_tick.wrapping_add(1);
        self.component_event_tick
    }

    #[inline(always)]
    pub(super) fn mark_component_added_and_changed(&mut self, entity: Entity, type_id: TypeId) {
        let tick = self.component_event_tick;
        if let Some(location) = self.get_location(entity) {
            let archetype = self.archetypes.get_mut(location.archetype);
            if let Some(column) = archetype.column_id(type_id) {
                archetype.mark_component_added_and_changed(column, location.row, tick);
            }
        }
    }

    #[inline(always)]
    pub(super) fn mark_component_changed(&mut self, entity: Entity, type_id: TypeId) {
        let tick = self.component_event_tick;
        if let Some(location) = self.get_location(entity) {
            let archetype = self.archetypes.get_mut(location.archetype);
            if let Some(column) = archetype.column_id(type_id) {
                archetype.mark_component_changed(column, location.row, tick);
            }
        }
    }

    #[inline(always)]
    pub(super) fn mark_component_removed(&mut self, entity: Entity, type_id: TypeId) {
        self.removed_component_events
            .entry(type_id)
            .or_default()
            .push((entity, self.component_event_tick));
    }

    #[inline(always)]
    fn tick_is_newer_than(tick: Tick, last_seen_tick: Tick) -> bool {
        tick != last_seen_tick && tick.wrapping_sub(last_seen_tick) <= (u32::MAX / 2)
    }

    /// Returns whether a specific component has been added to the entity since the given tick
    pub fn component_added_since<C: Component + 'static>(
        &self,
        entity: Entity,
        last_seen_tick: Tick,
    ) -> bool {
        self.component_added_since_type(entity, TypeId::of::<C>(), last_seen_tick)
    }

    pub(crate) fn component_added_since_type(
        &self,
        entity: Entity,
        type_id: TypeId,
        last_seen_tick: Tick,
    ) -> bool {
        let Some(location) = self.get_location(entity) else {
            return false;
        };
        let archetype = self.archetypes.get(location.archetype);
        let Some(column) = archetype.column_id(type_id) else {
            return false;
        };
        archetype
            .component_change_state(column)
            .get(location.row)
            .is_some_and(|state| Self::tick_is_newer_than(state.added_tick, last_seen_tick))
    }

    /// Returns whether a specific component of an entity has been changed since the given tick
    pub fn component_changed_since<C: Component + 'static>(
        &self,
        entity: Entity,
        last_seen_tick: Tick,
    ) -> bool {
        self.component_changed_since_type(entity, TypeId::of::<C>(), last_seen_tick)
    }

    pub(crate) fn component_changed_since_type(
        &self,
        entity: Entity,
        type_id: TypeId,
        last_seen_tick: Tick,
    ) -> bool {
        let Some(location) = self.get_location(entity) else {
            return false;
        };
        let archetype = self.archetypes.get(location.archetype);
        let Some(column) = archetype.column_id(type_id) else {
            return false;
        };
        archetype
            .component_change_state(column)
            .get(location.row)
            .is_some_and(|state| Self::tick_is_newer_than(state.changed_tick, last_seen_tick))
    }

    fn component_changes_since<C: ?Sized + Component>(
        &self,
        last_seen_tick: Tick,
        tick: impl Fn(&ComponentChangeState) -> Tick,
    ) -> Vec<ComponentChange> {
        let component_types = self
            .query_targets(TypeId::of::<C>())
            .iter()
            .map(|target| target.component_type)
            .collect::<HashSet<_>>();
        let mut changes = Vec::new();
        for archetype in self.archetypes.iter() {
            for (column_index, component_type) in archetype.types().iter().enumerate() {
                if !component_types.contains(component_type) {
                    continue;
                }
                let states = archetype.component_change_state(ColumnId::new(column_index));
                for (row, state) in states.iter().enumerate() {
                    if Self::tick_is_newer_than(tick(state), last_seen_tick) {
                        changes.push(ComponentChange {
                            entity: archetype.entities()[row],
                            component_type: *component_type,
                        });
                    }
                }
            }
        }
        changes
    }

    pub fn added_since<C: ?Sized + Component>(&self, last_seen_tick: Tick) -> Vec<ComponentChange> {
        self.component_changes_since::<C>(last_seen_tick, |state| state.added_tick)
    }

    pub fn changed_since<C: ?Sized + Component>(
        &self,
        last_seen_tick: Tick,
    ) -> Vec<ComponentChange> {
        self.component_changes_since::<C>(last_seen_tick, |state| state.changed_tick)
    }

    pub fn removed_since<C: ?Sized + Component>(
        &self,
        last_seen_tick: Tick,
    ) -> Vec<ComponentChange> {
        self.query_targets(TypeId::of::<C>())
            .iter()
            .flat_map(|target| {
                self.removed_component_events
                    .get(&target.component_type)
                    .into_iter()
                    .flatten()
                    .filter_map(move |(entity, tick)| {
                        Self::tick_is_newer_than(*tick, last_seen_tick).then_some(ComponentChange {
                            entity: *entity,
                            component_type: target.component_type,
                        })
                    })
            })
            .collect()
    }
}
