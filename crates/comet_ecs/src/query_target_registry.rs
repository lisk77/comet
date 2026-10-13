use crate::component::{QueryCaster, QueryTarget};
use crate::structural_id::{ComponentId, TraitId, TraitImplId};
use std::any::TypeId;
use std::collections::HashMap;

#[derive(Clone, Copy)]
pub(crate) struct TraitImplementation {
    pub(crate) trait_id: TraitId,
    pub(crate) component: ComponentId,
    pub(crate) component_type: TypeId,
    pub(crate) caster: QueryCaster,
}

#[derive(Default)]
pub(crate) struct QueryTargetRegistry {
    by_target_type: HashMap<TypeId, Vec<QueryTarget>>,
    trait_by_type: HashMap<TypeId, TraitId>,
    traits: Vec<Vec<TraitImplId>>,
    implementations: Vec<Option<TraitImplementation>>,
    implementations_by_component: Vec<Vec<TraitImplId>>,
}

impl QueryTargetRegistry {
    pub(crate) fn targets(&self, target_type: TypeId) -> &[QueryTarget] {
        self.by_target_type
            .get(&target_type)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub(crate) fn trait_id(&self, target_type: TypeId) -> Option<TraitId> {
        self.trait_by_type.get(&target_type).copied()
    }

    pub(crate) fn implementation(
        &self,
        implementation: TraitImplId,
    ) -> Option<TraitImplementation> {
        self.implementations
            .get(implementation.index())
            .copied()
            .flatten()
    }

    pub(crate) fn implementations_for_component(&self, component: ComponentId) -> &[TraitImplId] {
        self.implementations_by_component
            .get(component.index())
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub(crate) fn register_component_targets(
        &mut self,
        component: ComponentId,
        targets: Vec<QueryTarget>,
    ) {
        if self.implementations_by_component.len() <= component.index() {
            self.implementations_by_component
                .resize_with(component.index() + 1, Vec::new);
        }

        for target in targets {
            self.by_target_type
                .entry(target.target_type)
                .or_default()
                .push(target);
            if target.target_type == target.component_type {
                continue;
            }

            let trait_id = if let Some(trait_id) = self.trait_by_type.get(&target.target_type) {
                *trait_id
            } else {
                let trait_id = TraitId::new(self.traits.len());
                self.trait_by_type.insert(target.target_type, trait_id);
                self.traits.push(Vec::new());
                trait_id
            };
            let implementation_id = TraitImplId::new(self.implementations.len());
            self.implementations.push(Some(TraitImplementation {
                trait_id,
                component,
                component_type: target.component_type,
                caster: target.caster,
            }));
            self.traits[trait_id.index()].push(implementation_id);
            self.implementations_by_component[component.index()].push(implementation_id);
        }
    }

    pub(crate) fn deregister_component(&mut self, component: ComponentId, component_type: TypeId) {
        self.by_target_type.retain(|_, targets| {
            targets.retain(|target| target.component_type != component_type);
            !targets.is_empty()
        });

        let implementations = self
            .implementations_by_component
            .get_mut(component.index())
            .map(std::mem::take)
            .unwrap_or_default();
        for implementation_id in implementations {
            let Some(implementation) = self
                .implementations
                .get_mut(implementation_id.index())
                .and_then(Option::take)
            else {
                continue;
            };
            self.traits[implementation.trait_id.index()]
                .retain(|candidate| *candidate != implementation_id);
        }
    }
}
