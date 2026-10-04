use super::Scene;
use crate::structural_id::ComponentId;

impl Scene {
    pub(super) fn debug_validate_structure(&self) {
        let registered = self
            .component_registry
            .iter()
            .filter(|entry| entry.is_some())
            .count();
        debug_assert_eq!(registered, self.component_index.len());

        for (index, type_id) in self.component_registry.iter().enumerate() {
            let Some(type_id) = type_id else {
                continue;
            };
            debug_assert_eq!(
                self.component_index.get(type_id),
                Some(&ComponentId::new(index))
            );
            debug_assert!(self.component_info.contains_key(type_id));
        }

        for (type_id, component_id) in &self.component_index {
            debug_assert_eq!(
                self.component_registry.get(component_id.index()),
                Some(&Some(*type_id))
            );
        }

        self.archetypes.debug_validate(&self.component_registry);

        let mut entity_count = 0;
        for (archetype_id, archetype) in self.archetypes.iter_with_ids() {
            entity_count += archetype.len();
            for (row, entity) in archetype.entities().iter().copied().enumerate() {
                debug_assert_eq!(
                    self.entities
                        .get(entity.index as usize)
                        .and_then(|entry| *entry),
                    Some(entity)
                );
                let location = self
                    .entity_locations
                    .get(entity.index as usize)
                    .and_then(|entry| *entry)
                    .unwrap_or_else(|| panic!("archetype entity has no location"));
                debug_assert_eq!(location.archetype, archetype_id);
                debug_assert_eq!(location.row, row);
                debug_assert_eq!(location.gen, entity.gen);
            }
        }
        debug_assert_eq!(entity_count, self.active_entities as usize);

        for (index, location) in self.entity_locations.iter().enumerate() {
            let Some(location) = location else {
                continue;
            };
            let entity = self
                .entities
                .get(index)
                .and_then(|entry| *entry)
                .unwrap_or_else(|| panic!("entity location has no live entity"));
            debug_assert_eq!(location.gen, entity.gen);
            debug_assert_eq!(
                self.archetypes
                    .get(location.archetype)
                    .entities()
                    .get(location.row),
                Some(&entity)
            );
        }
    }
}
