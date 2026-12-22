use super::*;

impl Scene {
    #[doc(hidden)]
    pub fn __bundle_has_required_components(&self, component_types: &[TypeId]) -> bool {
        component_types.iter().any(|type_id| {
            self.required_components
                .get(type_id)
                .is_some_and(|requirements| !requirements.is_empty())
        })
    }

    pub(super) fn expand_required_components(
        &mut self,
        components: &mut Vec<ErasedComponent>,
        existing_types: impl IntoIterator<Item = TypeId>,
    ) {
        let explicit_types: Vec<TypeId> = components
            .iter()
            .map(|component| component.type_id)
            .collect();
        let mut present: HashSet<TypeId> = existing_types.into_iter().collect();
        present.extend(explicit_types.iter().copied());
        let mut states = HashMap::new();
        let mut stack = Vec::new();

        for type_id in explicit_types {
            self.expand_requirements_from(
                type_id,
                components,
                &mut present,
                &mut states,
                &mut stack,
            );
        }
    }

    fn expand_requirements_from(
        &mut self,
        type_id: TypeId,
        components: &mut Vec<ErasedComponent>,
        present: &mut HashSet<TypeId>,
        states: &mut HashMap<TypeId, u8>,
        stack: &mut Vec<TypeId>,
    ) {
        match states.get(&type_id).copied() {
            Some(2) => return,
            Some(1) => {
                let cycle_start = stack
                    .iter()
                    .position(|entry| *entry == type_id)
                    .unwrap_or(0);
                let mut cycle = stack[cycle_start..]
                    .iter()
                    .map(|entry| {
                        self.component_info
                            .get(entry)
                            .map_or("<unregistered>", |info| info.type_name)
                    })
                    .collect::<Vec<_>>();
                cycle.push(
                    self.component_info
                        .get(&type_id)
                        .map_or("<unregistered>", |info| info.type_name),
                );
                panic!("required component cycle: {}", cycle.join(" -> "));
            }
            _ => {}
        }

        states.insert(type_id, 1);
        stack.push(type_id);
        let requirements = self
            .required_components
            .get(&type_id)
            .cloned()
            .unwrap_or_default();

        for required in requirements {
            if required
                .component_types
                .iter()
                .any(|component_type| !present.contains(component_type))
            {
                let required_components = (required.factory)();
                for component in &required_components {
                    (component.register_fn)(self);
                }
                for component in required_components {
                    if present.insert(component.type_id) {
                        components.push(component);
                    }
                }
            }
            for component_type in required.component_types {
                self.expand_requirements_from(component_type, components, present, states, stack);
            }
        }

        let popped = stack.pop();
        debug_assert_eq!(popped, Some(type_id));
        states.insert(type_id, 2);
    }

    pub(super) fn validate_unique_components(&self, component_types: &[TypeId]) -> Result<(), EcsError> {
        let mut seen = HashSet::with_capacity(component_types.len());
        for component_type in component_types {
            if !seen.insert(*component_type) {
                let component = self
                    .component_info
                    .get(component_type)
                    .map_or("<unregistered>", |info| info.type_name);
                return Err(EcsError::DuplicateComponent { component });
            }
        }
        Ok(())
    }

    pub(super) fn validate_needed_components(&self, component_set: &ComponentSet) -> Result<(), EcsError> {
        for (dependent, needs) in &self.needed_components {
            let Some(dependent_index) = self.component_index.get(dependent) else {
                continue;
            };
            if !component_set.contains(*dependent_index) {
                continue;
            }
            for needed in needs {
                let present = self
                    .component_index
                    .get(&needed.type_id)
                    .is_some_and(|index| component_set.contains(*index));
                if !present {
                    let dependent = self
                        .component_info
                        .get(dependent)
                        .map_or("<unregistered>", |info| info.type_name);
                    return Err(EcsError::MissingNeededComponent {
                        dependent,
                        missing: needed.type_name,
                    });
                }
            }
        }
        Ok(())
    }

    pub(super) fn assert_valid_needed_components(&self, component_set: &ComponentSet) {
        if let Err(error) = self.validate_needed_components(component_set) {
            fatal!("{}", error);
        }
    }

    pub(super) fn assert_valid_bundle_components(&self, component_types: &[TypeId]) {
        if let Err(error) = self.validate_unique_components(component_types) {
            fatal!("{}", error);
        }
    }

    pub(super) fn report_invalid_bundle_components(&self, component_types: &[TypeId]) -> bool {
        if let Err(error) = self.validate_unique_components(component_types) {
            error!("{}", error);
            return true;
        }
        false
    }

    pub(super) fn report_invalid_needed_components(&self, component_set: &ComponentSet) -> bool {
        if let Err(error) = self.validate_needed_components(component_set) {
            error!("{}", error);
            return true;
        }
        false
    }

    pub(super) fn validate_components_registered(&self, components: &[ErasedComponent]) -> bool {
        for component in components {
            if !self.component_info.contains_key(&component.type_id) {
                error!(
                    "Component TypeId {:?} not registered, cannot add bundle/components",
                    component.type_id
                );
                return false;
            }
        }
        true
    }

    pub(super) fn validate_type_ids_registered(&self, component_types: &[TypeId]) -> bool {
        for component_type in component_types {
            if !self.component_info.contains_key(component_type) {
                error!(
                    "Component TypeId {:?} not registered, cannot add bundle/components",
                    component_type
                );
                return false;
            }
        }
        true
    }
}
