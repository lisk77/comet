use super::*;

impl Scene {
    fn take_last_component_of_type(
        components: &mut Vec<ErasedComponent>,
        type_id: TypeId,
    ) -> Option<ErasedComponent> {
        let idx = components
            .iter()
            .rposition(|component| component.type_id == type_id)?;
        Some(components.swap_remove(idx))
    }

    pub(crate) fn add_with_components(
        &mut self,
        entity_id: Entity,
        components: Vec<ErasedComponent>,
    ) {
        self.add_with_components_immediate(entity_id, components);
    }

    pub(crate) fn add_with_components_immediate(
        &mut self,
        entity_id: Entity,
        mut components: Vec<ErasedComponent>,
    ) {
        if !self.is_alive(entity_id) || components.is_empty() {
            return;
        }
        for component in &components {
            (component.register_fn)(self);
        }
        let loc = match self.get_location(entity_id) {
            Some(loc) => loc,
            None => return,
        };
        let old_arch_id = loc.archetype;
        let existing_types = self.archetypes.get(old_arch_id).types().to_vec();
        self.expand_required_components(&mut components, existing_types);
        if !self.validate_components_registered(&components) {
            return;
        }
        let submitted_types: Vec<TypeId> = components
            .iter()
            .map(|component| component.type_id)
            .collect();
        if self.report_invalid_bundle_components(&submitted_types) {
            return;
        }
        let old_set = self.archetypes.get(old_arch_id).set().clone();
        let mut component_set = old_set.clone();
        for component in &components {
            let index = self
                .component_index
                .get(&component.type_id)
                .copied()
                .unwrap_or_else(|| panic!("Component {:?} missing index", component.type_id));
            component_set.insert(index);
        }
        if self.report_invalid_needed_components(&component_set) {
            return;
        }
        let new_arch_id = self.ensure_archetype(component_set);
        let old_len = self.archetypes.get(old_arch_id).len();
        if old_len == 0 {
            return;
        }

        if old_arch_id == new_arch_id {
            let arch = self.archetypes.get_mut(old_arch_id);
            for component in components.drain(..) {
                if let Some(col_idx) = arch.column_id(component.type_id) {
                    component.set(arch.column_mut(col_idx), loc.row);
                }
            }
            for type_id in submitted_types {
                self.mark_component_changed(entity_id, type_id);
            }
        } else {
            let mut existed_before_add = HashMap::with_capacity(submitted_types.len());
            for &type_id in &submitted_types {
                existed_before_add.entry(type_id).or_insert_with(|| {
                    self.archetypes
                        .get(old_arch_id)
                        .column_id(type_id)
                        .is_some()
                });
            }

            if loc.row != old_len - 1 {
                let swapped = {
                    let arch = self.archetypes.get_mut(old_arch_id);
                    arch.swap_rows(loc.row, old_len - 1);
                    arch.entities()[loc.row]
                };
                self.set_location(swapped, old_arch_id, loc.row);
            }

            let component_event_tick = self.component_event_tick;
            let (old_arch, new_arch) = self.get_two_archetypes_mut(old_arch_id, new_arch_id);
            let new_row = new_arch.push_entity(entity_id, component_event_tick);

            for new_idx in 0..new_arch.types().len() {
                let t = new_arch.types()[new_idx];
                if let Some(old_idx) = old_arch.column_id(t) {
                    let _ =
                        old_arch.move_last_component_to(old_idx, new_arch, ColumnId::new(new_idx));
                    if let Some(component) = Self::take_last_component_of_type(&mut components, t) {
                        component.set(&mut new_arch.columns_mut()[new_idx], new_row);
                    }
                    continue;
                }

                let component = Self::take_last_component_of_type(&mut components, t)
                    .unwrap_or_else(|| panic!("Bundle missing component {:?}", t));
                component.push(&mut new_arch.columns_mut()[new_idx]);
            }

            for old_idx in 0..old_arch.types().len() {
                let t = old_arch.types()[old_idx];
                if new_arch.column_id(t).is_none() {
                    let _ = old_arch.columns_mut()[old_idx].drop_last();
                }
            }

            old_arch.pop_entity();
            self.set_location(entity_id, new_arch_id, new_row);

            for type_id in submitted_types {
                if existed_before_add.get(&type_id).copied().unwrap_or(false) {
                    self.mark_component_changed(entity_id, type_id);
                } else {
                    self.mark_component_added_and_changed(entity_id, type_id);
                }
            }
        }
    }

    pub fn try_spawn_with_components(
        &mut self,
        mut components: Vec<ErasedComponent>,
    ) -> Result<Entity, EcsError> {
        if components.is_empty() {
            return Ok(self.new_entity_immediate());
        }
        for component in &components {
            (component.register_fn)(self);
        }
        self.expand_required_components(&mut components, std::iter::empty());
        let component_types = components
            .iter()
            .map(|component| component.type_id)
            .collect::<Vec<_>>();
        self.validate_unique_components(&component_types)?;
        let mut component_set = ComponentSet::new();
        for component in &components {
            component_set.insert(self.component_index[&component.type_id]);
        }
        self.validate_needed_components(&component_set)?;
        Ok(self.spawn_with_components_immediate(components))
    }

    /// Spawns an entity from erased components immediately.
    pub fn spawn_with_components(&mut self, components: Vec<ErasedComponent>) -> Entity {
        self.spawn_with_components_immediate(components)
    }

    pub(crate) fn spawn_with_components_immediate(
        &mut self,
        mut components: Vec<ErasedComponent>,
    ) -> Entity {
        if components.is_empty() {
            return self.new_entity_immediate();
        }
        for component in &components {
            (component.register_fn)(self);
        }
        self.expand_required_components(&mut components, std::iter::empty());
        let component_types = components
            .iter()
            .map(|component| component.type_id)
            .collect::<Vec<_>>();
        self.assert_valid_bundle_components(&component_types);
        if !self.validate_components_registered(&components) {
            return self.new_entity_immediate();
        }

        let mut component_set = ComponentSet::new();
        for component in &components {
            let index = self
                .component_index
                .get(&component.type_id)
                .copied()
                .unwrap_or_else(|| panic!("Component {:?} missing index", component.type_id));
            component_set.insert(index);
        }
        self.assert_valid_needed_components(&component_set);
        let archetype = self.ensure_archetype(component_set);
        let entity_id = self.allocate_entity_slot();
        let row = self.place_entity_in_archetype(entity_id, archetype);
        let mut inserted_types = Vec::new();
        let arch = self.archetypes.get_mut(archetype);
        for type_id in arch.types().to_vec() {
            let component = Self::take_last_component_of_type(&mut components, type_id)
                .unwrap_or_else(|| panic!("Bundle missing component {:?}", type_id));
            let col_idx = arch
                .column_id(type_id)
                .unwrap_or_else(|| panic!("Archetype missing column for {:?}", type_id));
            component.push(arch.column_mut(col_idx));
            inserted_types.push(type_id);
        }

        debug_assert!(
            arch.columns().iter().all(|col| col.len() == row + 1),
            "column length mismatch after spawn_with_components"
        );

        for type_id in inserted_types {
            self.mark_component_added_and_changed(entity_id, type_id);
        }

        entity_id
    }
}
