use super::*;

impl Scene {
    fn has_live_component_instances(&self, type_id: TypeId) -> bool {
        self.archetypes
            .iter()
            .any(|arch| arch.column_id(type_id).is_some() && !arch.is_empty())
    }

    /// Ensures that a component type is registered in the scene.
    pub fn ensure_component<C: Component>(&mut self) {
        if !self.component_info.contains_key(&TypeId::of::<C>()) {
            self.register_component_immediate::<C>();
        }
    }

    /// Ensures that a tuple of component types is registered in the scene.
    pub fn ensure_components<T: ComponentTuple>(&mut self) {
        T::ensure_all(self);
    }

    pub(crate) fn register_component_immediate<C: Component + 'static>(&mut self) {
        let type_id = TypeId::of::<C>();
        if self.component_info.contains_key(&type_id) {
            warn!(
                "Component {} is already registered!",
                std::any::type_name::<C>()
            );
            return;
        }

        let drop_fn: unsafe fn(*mut u8) = |ptr| unsafe { ptr::drop_in_place(ptr as *mut C) };
        let info = ComponentInfo {
            type_id,
            type_name: std::any::type_name::<C>(),
            layout: Layout::new::<C>(),
            drop_fn,
        };
        self.component_info.insert(type_id, info);

        let mut requirements = RequiredComponents::new();
        C::register_required_components(&mut requirements);
        self.required_components
            .insert(type_id, requirements.into_bundles());

        let mut needs = NeededComponents::new();
        C::register_needed_components(&mut needs);
        let needs = needs.into_components();
        for needed in &needs {
            if needed.type_id != type_id {
                self.needed_by
                    .entry(needed.type_id)
                    .or_default()
                    .insert(type_id);
            }
        }
        self.needed_components.insert(type_id, needs);

        let mut query_targets = QueryTargets::new();
        query_targets.register_component::<C>();
        C::register_query_targets(&mut query_targets);

        let component_id = if let Some((index, _)) = self
            .component_registry
            .iter()
            .enumerate()
            .find(|(_, value)| value.is_none())
        {
            let component_id = ComponentId::new(index);
            debug_assert!(self
                .archetypes
                .iter()
                .all(|archetype| !archetype.set().contains(component_id)));
            self.component_registry[index] = Some(type_id);
            component_id
        } else {
            self.component_registry.push(Some(type_id));
            ComponentId::new(self.component_registry.len() - 1)
        };
        self.component_index.insert(type_id, component_id);
        self.query_target_registry
            .register_component_targets(component_id, type_id, query_targets.into_targets());
        self.component_registry_generation = self.component_registry_generation.wrapping_add(1);
        self.query_generation = self.query_generation.wrapping_add(1);
        self.bundle_spawn_cache.clear();
        self.bundle_add_cache.clear();

        info!("Registered component: {}", std::any::type_name::<C>());
    }

    /// Deregisters a component from the scene.
    pub fn deregister_component<C: Component + 'static>(&mut self) {
        self.deregister_component_immediate::<C>();
    }

    pub(crate) fn deregister_component_immediate<C: Component + 'static>(&mut self) {
        let type_id = TypeId::of::<C>();
        if !self.component_info.contains_key(&type_id) {
            warn!(
                "Component {} was not registered!",
                std::any::type_name::<C>()
            );
            return;
        }

        if let Some(dependents) = self.needed_by.get(&type_id) {
            if !dependents.is_empty() {
                let dependent_names = dependents
                    .iter()
                    .filter_map(|dependent| self.component_info.get(dependent))
                    .map(|info| info.type_name)
                    .collect::<Vec<_>>()
                    .join(", ");
                error!(
                    "Cannot deregister component {} because it is needed by {}",
                    std::any::type_name::<C>(),
                    dependent_names
                );
                return;
            }
        }

        if self.has_live_component_instances(type_id) {
            error!(
                "Cannot deregister component {} while live entities still contain it",
                std::any::type_name::<C>()
            );
            return;
        }

        if let Some(component_id) = self.component_index.remove(&type_id) {
            self.query_target_registry
                .deregister_component(component_id);
            let before = self.archetypes.len();
            let remap = self.archetypes.remove_empty_with_component(component_id);
            for location in self.entity_locations.iter_mut().flatten() {
                location.archetype = remap[location.archetype.index()]
                    .unwrap_or_else(|| panic!("live entity occupied a removed archetype"));
            }
            if let Some(slot) = self.component_registry.get_mut(component_id.index()) {
                *slot = None;
            }
            if self.archetypes.len() != before {
                self.archetype_rebuild_generation =
                    self.archetype_rebuild_generation.wrapping_add(1);
            }
            self.bump_archetype_generation_if_changed(before);
            self.component_registry_generation = self.component_registry_generation.wrapping_add(1);
            self.query_generation = self.query_generation.wrapping_add(1);
        }
        self.bundle_spawn_cache.clear();
        self.bundle_add_cache.clear();
        self.removed_component_events.remove(&type_id);

        self.required_components.remove(&type_id);
        if let Some(needs) = self.needed_components.remove(&type_id) {
            for needed in needs {
                let remove_entry =
                    self.needed_by
                        .get_mut(&needed.type_id)
                        .is_some_and(|dependents| {
                            dependents.remove(&type_id);
                            dependents.is_empty()
                        });
                if remove_entry {
                    self.needed_by.remove(&needed.type_id);
                }
            }
        }
        self.needed_by.remove(&type_id);

        if self.component_info.remove(&type_id).is_some() {
            info!("Deregistered component: {}", std::any::type_name::<C>());
        } else {
            warn!(
                "Component {} was not registered!",
                std::any::type_name::<C>()
            );
        }
    }
}
