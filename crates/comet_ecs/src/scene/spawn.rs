use super::*;

impl Scene {
    pub fn try_spawn<B: Bundle>(&mut self, bundle: B) -> Result<Entity, EcsError> {
        bundle.try_spawn(self)
    }

    pub fn spawn<B: Bundle>(&mut self, bundle: B) -> Entity {
        bundle.spawn(self)
    }

    pub fn try_spawn_batch<B: Bundle + 'static>(
        &mut self,
        bundles: Vec<B>,
    ) -> Result<Vec<Entity>, EcsError> {
        let mut prepared = Vec::with_capacity(bundles.len());
        for bundle in bundles {
            bundle.ensure_registered(self);
            let mut components = bundle.into_components();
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
            prepared.push(components);
        }
        Ok(prepared
            .into_iter()
            .map(|components| self.spawn_with_components_immediate(components))
            .collect())
    }

    pub fn spawn_batch<B: Bundle + 'static>(&mut self, bundles: Vec<B>) -> Vec<Entity> {
        if bundles.is_empty() {
            return Vec::new();
        }

        bundles[0].ensure_registered(self);
        let component_types = bundles[0].type_ids();
        self.assert_valid_bundle_components(&component_types);
        if self.__bundle_has_required_components(&component_types) {
            return bundles
                .into_iter()
                .map(|bundle| self.spawn_with_components_immediate(bundle.into_components()))
                .collect();
        }
        self.__spawn_bundle_typed_batch(
            TypeId::of::<B>(),
            &component_types,
            bundles,
            |columns, column_indices, row, components| {
                components.write_components_reserved(columns, column_indices, row);
            },
        )
    }

    #[doc(hidden)]
    pub fn __try_spawn_bundle_typed<F>(
        &mut self,
        bundle_type: TypeId,
        component_types: &[TypeId],
        writer: F,
    ) -> Result<Entity, EcsError>
    where
        F: FnOnce(&mut [Column], &[usize], usize),
    {
        if component_types.is_empty() {
            return Ok(self.new_entity_immediate());
        }
        self.validate_unique_components(component_types)?;

        if !self.bundle_spawn_cache.contains_key(&bundle_type) {
            if !self.validate_type_ids_registered(component_types) {
                return Ok(self.new_entity_immediate());
            }

            let mut component_set = ComponentSet::new();
            for component_type in component_types {
                let index = self
                    .component_index
                    .get(component_type)
                    .copied()
                    .unwrap_or_else(|| panic!("Component {:?} missing index", component_type));
                component_set.insert(index);
            }

            self.validate_needed_components(&component_set)?;
            let archetype = self.ensure_archetype(component_set);
            let arch = self.archetypes.get(archetype);
            let mut column_indices = Vec::with_capacity(component_types.len());
            for component_type in component_types {
                let col_idx = arch
                    .column_id(*component_type)
                    .unwrap_or_else(|| panic!("Archetype missing column for {:?}", component_type));
                column_indices.push(col_idx.index());
            }

            self.bundle_spawn_cache.insert(
                bundle_type,
                BundleSpawnPlan {
                    archetype,
                    column_indices: Arc::from(column_indices),
                },
            );
        }

        let (archetype, column_indices_ptr, column_indices_len) = {
            let plan = self
                .bundle_spawn_cache
                .get(&bundle_type)
                .unwrap_or_else(|| panic!("bundle spawn plan unexpectedly missing"));
            (
                plan.archetype,
                plan.column_indices.as_ptr(),
                plan.column_indices.len(),
            )
        };

        let entity_id = self.allocate_entity_slot();
        let row = self.place_entity_in_archetype(entity_id, archetype);
        let arch = self.archetypes.get_mut(archetype);
        // SAFETY: bundle_spawn_cache is not mutated between pointer capture and use.
        let column_indices =
            unsafe { slice::from_raw_parts(column_indices_ptr, column_indices_len) };
        writer(arch.columns_mut(), column_indices, row);

        debug_assert!(
            arch.columns().iter().all(|col| col.len() == row + 1),
            "column length mismatch after __spawn_bundle_typed"
        );
        for type_id in component_types {
            self.mark_component_added_and_changed(entity_id, *type_id);
        }

        Ok(entity_id)
    }

    #[doc(hidden)]
    pub fn __spawn_bundle_typed_batch<T, F>(
        &mut self,
        bundle_type: TypeId,
        component_types: &[TypeId],
        bundles: Vec<T>,
        mut writer: F,
    ) -> Vec<Entity>
    where
        F: FnMut(&mut [Column], &[usize], usize, T),
    {
        if bundles.is_empty() {
            return Vec::new();
        }
        if component_types.is_empty() {
            return bundles
                .into_iter()
                .map(|_| self.new_entity_immediate())
                .collect();
        }
        self.assert_valid_bundle_components(component_types);

        if !self.bundle_spawn_cache.contains_key(&bundle_type) {
            if !self.validate_type_ids_registered(component_types) {
                return bundles
                    .into_iter()
                    .map(|_| self.new_entity_immediate())
                    .collect();
            }

            let mut component_set = ComponentSet::new();
            for component_type in component_types {
                let index = self
                    .component_index
                    .get(component_type)
                    .copied()
                    .unwrap_or_else(|| panic!("Component {:?} missing index", component_type));
                component_set.insert(index);
            }

            self.assert_valid_needed_components(&component_set);
            let archetype = self.ensure_archetype(component_set);
            let arch = self.archetypes.get(archetype);
            let mut column_indices = Vec::with_capacity(component_types.len());
            for component_type in component_types {
                let col_idx = arch
                    .column_id(*component_type)
                    .unwrap_or_else(|| panic!("Archetype missing column for {:?}", component_type));
                column_indices.push(col_idx.index());
            }

            self.bundle_spawn_cache.insert(
                bundle_type,
                BundleSpawnPlan {
                    archetype,
                    column_indices: Arc::from(column_indices),
                },
            );
        }

        let (archetype, column_indices_ptr, column_indices_len) = {
            let plan = self
                .bundle_spawn_cache
                .get(&bundle_type)
                .unwrap_or_else(|| panic!("bundle spawn plan unexpectedly missing"));
            (
                plan.archetype,
                plan.column_indices.as_ptr(),
                plan.column_indices.len(),
            )
        };

        let count = bundles.len();
        self.bump_population_generation();
        self.entities.reserve(count);
        self.generations.reserve(count);
        self.entity_locations.reserve(count);
        self.archetypes.get_mut(archetype).reserve_rows(count);

        let current_next_is_reusable = (self.next_id as usize) < self.entities.len()
            && self.entities[self.next_id as usize].is_none();
        let reusable_available =
            self.id_queue.size() as usize + usize::from(current_next_is_reusable);
        let reuse_count = reusable_available.min(count);

        let fresh_count = count - reuse_count;
        let fresh_start = self.entities.len() as u32;

        self.active_entities = self
            .active_entities
            .checked_add(count as u32)
            .expect("active_entities overflow");

        let fresh_end = fresh_start as usize + fresh_count;
        if fresh_end > self.generations.len() {
            self.generations.resize(fresh_end, 0);
        }
        if fresh_end > self.entity_locations.len() {
            self.entity_locations.resize(fresh_end, None);
        }

        let mut entities = Vec::with_capacity(count);
        let mut bundles = bundles.into_iter();
        // SAFETY: bundle_spawn_cache is not mutated between pointer capture and use.
        let column_indices =
            unsafe { slice::from_raw_parts(column_indices_ptr, column_indices_len) };
        let component_event_tick = self.component_event_tick;
        let arch = self.archetypes.get_mut(archetype);

        for _ in 0..reuse_count {
            let bundle = bundles
                .next()
                .unwrap_or_else(|| panic!("bundle iteration unexpectedly short"));
            let index = self.next_id;
            let slot = index as usize;
            let gen = self.generations[slot];
            let entity_id = Entity { index, gen };

            self.entities[slot] = Some(entity_id);
            let row = arch.push_entity(entity_id, component_event_tick);
            self.entity_locations[slot] = Some(EntityLocation {
                archetype,
                row,
                gen,
            });
            writer(arch.columns_mut(), column_indices, row, bundle);
            entities.push(entity_id);
            self.next_id = self
                .id_queue
                .dequeue()
                .unwrap_or_else(|| self.entities.len() as u32);
        }

        for i in 0..fresh_count {
            let bundle = bundles
                .next()
                .unwrap_or_else(|| panic!("bundle iteration unexpectedly short"));
            let index = fresh_start + i as u32;
            let slot = index as usize;
            let gen = self.generations[slot];
            let entity_id = Entity { index, gen };

            self.entities.push(Some(entity_id));
            let row = arch.push_entity(entity_id, component_event_tick);
            self.entity_locations[slot] = Some(EntityLocation {
                archetype,
                row,
                gen,
            });
            writer(arch.columns_mut(), column_indices, row, bundle);
            entities.push(entity_id);
        }

        if self.id_queue.is_empty() {
            self.next_id = self.entities.len() as u32;
        }

        for &entity in &entities {
            for type_id in component_types {
                self.mark_component_added_and_changed(entity, *type_id);
            }
        }

        entities
    }
}
