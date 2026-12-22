use super::*;

impl Scene {
    pub fn try_add_components<B: Bundle + 'static>(
        &mut self,
        entity_id: Entity,
        bundle: B,
    ) -> Result<(), EcsError> {
        if !self.is_alive(entity_id) {
            return Err(EcsError::EntityNotFound(entity_id));
        }
        bundle.ensure_registered(self);
        let mut components = bundle.into_components();
        let loc = self
            .get_location(entity_id)
            .ok_or(EcsError::EntityNotFound(entity_id))?;
        let existing_types = self.archetypes.get(loc.archetype).types().to_vec();
        self.expand_required_components(&mut components, existing_types);
        let component_types = components
            .iter()
            .map(|component| component.type_id)
            .collect::<Vec<_>>();
        self.validate_unique_components(&component_types)?;
        let mut component_set = self.archetypes.get(loc.archetype).set().clone();
        for component in &components {
            component_set.insert(self.component_index[&component.type_id]);
        }
        self.validate_needed_components(&component_set)?;
        self.add_with_components_immediate(entity_id, components);
        Ok(())
    }

    pub fn add_components<B: Bundle + 'static>(&mut self, entity_id: Entity, bundle: B) {
        if !self.is_alive(entity_id) {
            return;
        }
        let loc = match self.get_location(entity_id) {
            Some(loc) => loc,
            None => return,
        };
        bundle.ensure_registered(self);
        let explicit_types = bundle.type_ids();
        if self.report_invalid_bundle_components(&explicit_types) {
            return;
        }
        if self.__bundle_has_required_components(&explicit_types) {
            self.add_with_components_immediate(entity_id, bundle.into_components());
            return;
        }
        let old_arch_id = loc.archetype;
        let cache_key = (old_arch_id, TypeId::of::<B>());

        if !self.bundle_add_cache.contains_key(&cache_key) {
            let type_ids = bundle.type_ids();
            if type_ids.is_empty() {
                return;
            }
            if !self.validate_type_ids_registered(&type_ids) {
                return;
            }
            let all_new = type_ids
                .iter()
                .all(|t| self.archetypes.get(old_arch_id).column_id(*t).is_none());

            if !all_new {
                self.bundle_add_cache.insert(cache_key, None);
                self.add_with_components_immediate(entity_id, bundle.into_components());
                return;
            }

            let mut component_set = self.archetypes.get(old_arch_id).set().clone();
            for &type_id in &type_ids {
                let index = self.component_index[&type_id];
                component_set.insert(index);
            }
            if self.report_invalid_needed_components(&component_set) {
                return;
            }
            let target_arch = self.ensure_archetype(component_set);
            let col_indices: Arc<[usize]> = type_ids
                .iter()
                .map(|t| {
                    self.archetypes
                        .get(target_arch)
                        .column_id(*t)
                        .unwrap()
                        .index()
                })
                .collect();
            self.bundle_add_cache.insert(
                cache_key,
                Some(BundleAddPlan {
                    target_arch,
                    col_indices,
                    type_ids: type_ids.into(),
                }),
            );
        }

        let (target_arch, col_indices, type_ids) =
            match self.bundle_add_cache.get(&cache_key).unwrap() {
                None => {
                    self.add_with_components_immediate(entity_id, bundle.into_components());
                    return;
                }
                Some(plan) => (
                    plan.target_arch,
                    plan.col_indices.clone(),
                    plan.type_ids.clone(),
                ),
            };

        let old_len = self.archetypes.get(old_arch_id).len();
        if old_len == 0 {
            return;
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
        let new_row = {
            let (old_arch, new_arch) = self.get_two_archetypes_mut(old_arch_id, target_arch);
            let new_row = new_arch.push_entity(entity_id, component_event_tick);
            for new_idx in 0..new_arch.types().len() {
                let t = new_arch.types()[new_idx];
                if let Some(old_idx) = old_arch.column_id(t) {
                    let _ =
                        old_arch.move_last_component_to(old_idx, new_arch, ColumnId::new(new_idx));
                }
            }
            old_arch.pop_entity();
            bundle.write_components(new_arch.columns_mut(), &col_indices, new_row);
            new_row
        };

        self.set_location(entity_id, target_arch, new_row);
        for &type_id in type_ids.iter() {
            self.mark_component_added_and_changed(entity_id, type_id);
        }
    }

    pub fn try_remove_component<C: Component + 'static>(
        &mut self,
        entity_id: Entity,
    ) -> Result<(), EcsError> {
        self.validate_removal(entity_id, &[TypeId::of::<C>()])?;
        self.remove_component_immediate::<C>(entity_id);
        Ok(())
    }

    pub fn remove_component<C: Component + 'static>(&mut self, entity_id: Entity) {
        self.remove_component_immediate::<C>(entity_id);
    }

    pub fn try_remove_components<T: ComponentTuple>(
        &mut self,
        entity_id: Entity,
    ) -> Result<(), EcsError> {
        let component_types = T::type_ids();
        self.validate_removal(entity_id, &component_types)?;
        self.remove_with_components_immediate(entity_id, component_types);
        Ok(())
    }

    pub fn remove_components<T: ComponentTuple>(&mut self, entity_id: Entity) {
        self.remove_with_components_immediate(entity_id, T::type_ids());
    }

    fn validate_removal(
        &self,
        entity_id: Entity,
        component_types: &[TypeId],
    ) -> Result<(), EcsError> {
        let loc = self
            .get_location(entity_id)
            .ok_or(EcsError::EntityNotFound(entity_id))?;
        let mut component_set = self.archetypes.get(loc.archetype).set().clone();
        for component_type in component_types {
            if let Some(index) = self.component_index.get(component_type) {
                component_set.remove(*index);
            }
        }
        self.validate_needed_components(&component_set)
    }

    pub(crate) fn remove_with_components_immediate(
        &mut self,
        entity_id: Entity,
        component_types: Vec<TypeId>,
    ) {
        if !self.is_alive(entity_id) || component_types.is_empty() {
            return;
        }

        let loc = match self.get_location(entity_id) {
            Some(loc) => loc,
            None => return,
        };
        let old_arch_id = loc.archetype;
        let old_arch = self.archetypes.get(old_arch_id);

        let mut removed_types = Vec::new();
        let mut removed_indices = Vec::new();
        for type_id in component_types {
            if removed_types.contains(&type_id) {
                continue;
            }
            let Some(index) = self.component_index.get(&type_id).copied() else {
                continue;
            };
            if old_arch.column_id(type_id).is_none() {
                continue;
            }
            removed_types.push(type_id);
            removed_indices.push(index);
        }

        if removed_types.is_empty() {
            return;
        }

        let mut component_set = old_arch.set().clone();
        for index in removed_indices {
            component_set.remove(index);
        }

        if self.report_invalid_needed_components(&component_set) {
            return;
        }
        let new_arch_id = self.ensure_archetype(component_set);
        let old_len = self.archetypes.get(old_arch_id).len();
        if old_len == 0 {
            return;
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
            let type_id = new_arch.types()[new_idx];
            if let Some(old_idx) = old_arch.column_id(type_id) {
                let _ = old_arch.move_last_component_to(old_idx, new_arch, ColumnId::new(new_idx));
            }
        }

        for old_idx in 0..old_arch.types().len() {
            let type_id = old_arch.types()[old_idx];
            if new_arch.column_id(type_id).is_none() {
                let _ = old_arch.columns_mut()[old_idx].drop_last();
            }
        }

        old_arch.pop_entity();
        self.set_location(entity_id, new_arch_id, new_row);

        for type_id in removed_types {
            self.mark_component_removed(entity_id, type_id);
        }
    }

    pub(crate) fn remove_component_immediate<C: Component + 'static>(&mut self, entity_id: Entity) {
        if !self.is_alive(entity_id) {
            return;
        }
        let type_id = TypeId::of::<C>();
        let loc = match self.get_location(entity_id) {
            Some(loc) => loc,
            None => return,
        };
        let old_arch_id = loc.archetype;
        if self
            .archetypes
            .get(old_arch_id)
            .column_id(type_id)
            .is_none()
        {
            return;
        }

        let mut component_set = self.archetypes.get(old_arch_id).set().clone();
        component_set.remove(self.component_index[&type_id]);
        if self.report_invalid_needed_components(&component_set) {
            return;
        }

        let before = self.archetypes.len();
        let new_arch_id = self.archetypes.get_or_create_remove_edge(
            old_arch_id,
            type_id,
            &self.component_info,
            &self.component_index,
            &self.component_registry,
        );
        self.bump_archetype_generation_if_changed(before);
        let old_len = self.archetypes.get(old_arch_id).len();
        if old_len == 0 {
            return;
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
                let _ = old_arch.move_last_component_to(old_idx, new_arch, ColumnId::new(new_idx));
            }
        }

        for old_idx in 0..old_arch.types().len() {
            let t = old_arch.types()[old_idx];
            if new_arch.column_id(t).is_none() {
                let _ = old_arch.columns_mut()[old_idx].drop_last();
            }
        }

        old_arch.pop_entity();
        self.set_location(entity_id, new_arch_id, new_row);
        self.mark_component_removed(entity_id, type_id);

        info!(
            "Removed component {} from entity {}!",
            std::any::type_name::<C>(),
            entity_id.index
        );
    }

    /// Returns a reference to a component of an entity by its ID.
    pub fn get_component<C: Component + 'static>(&self, entity_id: Entity) -> Option<&C> {
        if !self.is_alive(entity_id) {
            return None;
        }
        let loc = self.get_location(entity_id)?;
        let arch = self.archetypes.get(loc.archetype);
        let col_idx = arch.column_id(TypeId::of::<C>())?;
        arch.column(col_idx).get::<C>(loc.row)
    }

    pub fn get_component_mut<C: Component + 'static>(
        &mut self,
        entity_id: Entity,
    ) -> Option<&mut C> {
        if !self.is_alive(entity_id) {
            return None;
        }
        self.mark_component_changed(entity_id, TypeId::of::<C>());
        let loc = self.get_location(entity_id)?;
        let arch = self.archetypes.get_mut(loc.archetype);
        let col_idx = arch.column_id(TypeId::of::<C>())?;
        arch.column_mut(col_idx).get_mut::<C>(loc.row)
    }

    /// Returns whether the entity currently has component `C`.
    pub fn has<C: Component + 'static>(&self, entity_id: Entity) -> bool {
        self.is_alive(entity_id) && self.get_component::<C>(entity_id).is_some()
    }
}
