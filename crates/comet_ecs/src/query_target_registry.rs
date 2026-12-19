use crate::component::{QueryTarget, RegisteredCaster};
use crate::structural_id::ComponentId;
use std::any::TypeId;
use std::collections::HashMap;
use std::num::NonZeroUsize;

#[derive(Default)]
pub(crate) struct QueryTargetRegistry {
    by_target_type: HashMap<TypeId, Vec<QueryTarget>>,
    casters: Vec<RegisteredCaster>,
}

impl QueryTargetRegistry {
    pub(crate) fn targets(&self, target_type: TypeId) -> &[QueryTarget] {
        self.by_target_type
            .get(&target_type)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    #[inline(always)]
    pub(crate) fn caster(&self, id: NonZeroUsize) -> &RegisteredCaster {
        &self.casters[id.get() - 1]
    }

    pub(crate) fn register_component_targets(
        &mut self,
        component: ComponentId,
        component_type: TypeId,
        targets: Vec<(TypeId, RegisteredCaster)>,
    ) {
        for (target_type, caster) in targets {
            let caster = (target_type != component_type).then(|| {
                self.casters.push(caster);
                NonZeroUsize::new(self.casters.len()).expect("registered caster index")
            });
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
        let previous = std::mem::take(&mut self.casters);
        for targets in self.by_target_type.values_mut() {
            for target in targets {
                if let Some(id) = target.caster {
                    self.casters.push(previous[id.get() - 1]);
                    target.caster = NonZeroUsize::new(self.casters.len());
                }
            }
        }
    }
}
