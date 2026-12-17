use crate::component::{QueryTarget, RegisteredCaster};
use crate::structural_id::ComponentId;
use std::any::TypeId;
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct QueryTargetRegistry {
    by_target_type: HashMap<TypeId, Vec<QueryTarget>>,
}

impl QueryTargetRegistry {
    pub(crate) fn targets(&self, target_type: TypeId) -> &[QueryTarget] {
        self.by_target_type
            .get(&target_type)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub(crate) fn register_component_targets(
        &mut self,
        component: ComponentId,
        component_type: TypeId,
        targets: Vec<(TypeId, RegisteredCaster)>,
    ) {
        for (target_type, caster) in targets {
            self.by_target_type
                .entry(target_type)
                .or_default()
                .push(QueryTarget {
                    component_type,
                    component,
                    caster,
                });
        }
    }

    pub(crate) fn deregister_component(&mut self, component: ComponentId) {
        self.by_target_type.retain(|_, targets| {
            targets.retain(|target| target.component != component);
            !targets.is_empty()
        });
    }
}
