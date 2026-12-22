use super::*;

impl Scene {
    #[inline(always)]
    fn get_next_id(&mut self) {
        self.next_id = self
            .id_queue
            .dequeue()
            .unwrap_or_else(|| self.entities.len() as u32);
    }

    pub(super) fn is_alive(&self, id: Entity) -> bool {
        self.generations
            .get(id.index as usize)
            .is_some_and(|g| *g == id.gen)
            && self
                .entities
                .get(id.index as usize)
                .is_some_and(|e| e.is_some())
    }

    /// Returns sparse entity storage indexed by entity index.
    pub fn entities(&self) -> &Vec<Option<Entity>> {
        &self.entities
    }

    #[inline(always)]
    pub(super) fn allocate_entity_slot(&mut self) -> Entity {
        let index = self.next_id;
        let gen = if (index as usize) >= self.generations.len() {
            self.generations.push(0);
            0
        } else {
            self.generations[index as usize]
        };
        let id = Entity { index, gen };

        if (index as usize) >= self.entities.len() {
            self.entities.push(Some(id));
        } else {
            self.entities[index as usize] = Some(id);
        }

        self.entity_spawn_ticks
            .insert(id, self.component_event_tick);
        self.active_entities += 1;
        self.get_next_id();
        id
    }

    #[inline(always)]
    pub(super) fn place_entity_in_archetype(&mut self, entity: Entity, archetype: ArchetypeId) -> usize {
        self.bump_population_generation();
        let row = self
            .archetypes
            .get_mut(archetype)
            .push_entity(entity, self.component_event_tick);
        self.set_location(entity, archetype, row);
        row
    }

    /// Creates a new entity and returns its ID.
    pub fn new_entity(&mut self) -> Entity {
        self.new_entity_immediate()
    }

    pub(crate) fn new_entity_immediate(&mut self) -> Entity {
        let id = self.allocate_entity_slot();
        let empty_set = ComponentSet::new();
        let empty_arch = self.archetypes.get_or_create(
            empty_set,
            &self.component_info,
            &self.component_registry,
        );
        let _ = self.place_entity_in_archetype(id, empty_arch);
        id
    }

    /// Gets an immutable reference to an entity by its ID.
    pub fn get_entity(&self, entity_id: Entity) -> Option<&Entity> {
        if !self.is_alive(entity_id) {
            return None;
        }
        self.entities
            .get(entity_id.index as usize)
            .and_then(|e| e.as_ref())
    }

    /// Deletes an entity by its ID.
    pub fn despawn(&mut self, entity_id: Entity) {
        self.despawn_immediate(entity_id);
    }

    pub(crate) fn despawn_immediate(&mut self, entity_id: Entity) {
        if !self.is_alive(entity_id) {
            return;
        }

        self.bump_population_generation();
        let idx = entity_id.index as usize;
        if let Some(loc) = self.entity_locations.get(idx).and_then(|l| *l) {
            let removed_types = self.archetypes.get(loc.archetype).types().to_vec();
            let last_row = self.archetypes.get(loc.archetype).len().saturating_sub(1);
            if loc.row != last_row {
                let swapped_entity = {
                    let arch = self.archetypes.get_mut(loc.archetype);
                    arch.swap_rows(loc.row, last_row);
                    arch.entities()[loc.row]
                };
                let swapped_idx = swapped_entity.index as usize;
                if let Some(entry) = self.entity_locations.get_mut(swapped_idx) {
                    *entry = Some(EntityLocation {
                        archetype: loc.archetype,
                        row: loc.row,
                        gen: swapped_entity.gen,
                    });
                }
            }

            let arch = self.archetypes.get_mut(loc.archetype);
            for col in arch.columns_mut() {
                let _ = col.drop_last();
            }
            arch.pop_entity();

            for type_id in removed_types {
                self.mark_component_removed(entity_id, type_id);
            }
        }

        self.entities[idx] = None;
        self.entity_spawn_ticks.remove(&entity_id);
        if idx < self.entity_locations.len() {
            self.entity_locations[idx] = None;
        }
        info!("Deleted entity! ID: {}", idx);
        if let Some(gen) = self.generations.get_mut(idx) {
            *gen = gen.wrapping_add(1);
        }
        self.id_queue.sorted_enqueue(entity_id.index);
        self.get_next_id();
        self.active_entities -= 1;
    }

    pub(super) fn get_location(&self, entity_id: Entity) -> Option<EntityLocation> {
        self.entity_locations
            .get(entity_id.index as usize)
            .and_then(|l| *l)
            .filter(|l| l.gen == entity_id.gen)
    }

    #[inline(always)]
    pub(super) fn set_location(&mut self, entity_id: Entity, archetype: ArchetypeId, row: usize) {
        let index = entity_id.index as usize;
        if index >= self.entity_locations.len() {
            self.entity_locations.resize(index + 1, None);
        }
        self.entity_locations[index] = Some(EntityLocation {
            archetype,
            row,
            gen: entity_id.gen,
        });
    }

    pub(super) fn get_two_archetypes_mut(
        &mut self,
        a: ArchetypeId,
        b: ArchetypeId,
    ) -> (
        &mut crate::archetypes::Archetype,
        &mut crate::archetypes::Archetype,
    ) {
        self.bump_population_generation();
        self.archetypes.get_two_mut(a, b)
    }

    pub(super) fn ensure_archetype(&mut self, set: ComponentSet) -> ArchetypeId {
        let before = self.archetypes.len();
        let id = self.archetypes.get_or_create(
            set,
            &self.component_info,
            &self.component_registry,
        );
        self.bump_archetype_generation_if_changed(before);
        id
    }

    pub(super) fn bump_archetype_generation_if_changed(&mut self, before: usize) {
        if self.archetypes.len() != before {
            self.query_generation = self.query_generation.wrapping_add(1);
        }
    }

    fn component_ids_from_type_ids(&self, components: &[TypeId]) -> Option<Vec<ComponentId>> {
        let mut ids = Vec::with_capacity(components.len());
        for type_id in components {
            let index = self.component_index.get(type_id).copied()?;
            ids.push(index);
        }
        Some(ids)
    }

    /// Returns a list of entities that have the given component indices.
    fn get_entities_with_ids(&self, components: &[ComponentId]) -> Vec<Entity> {
        let component_set = ComponentSet::from_ids(components.iter().copied());
        let mut result = Vec::new();

        for arch in self.archetypes.iter() {
            if arch.set().contains_all(&component_set) {
                for entity in arch.entities() {
                    if self.is_alive(*entity) {
                        result.push(*entity);
                    }
                }
            }
        }

        result
    }

    /// Deletes all entities that have the given component indices.
    fn despawn_with_ids(&mut self, components: &[ComponentId]) {
        let entities = self.get_entities_with_ids(components);
        for entity in entities {
            self.despawn_immediate(entity);
        }
    }

    /// Deletes all entities that have the given components.
    pub fn despawn_with(&mut self, components: Vec<TypeId>) {
        self.despawn_with_immediate(components);
    }

    pub(crate) fn despawn_with_immediate(&mut self, components: Vec<TypeId>) {
        let Some(component_ids) = self.component_ids_from_type_ids(&components) else {
            return;
        };
        self.despawn_with_ids(&component_ids);
    }
}
