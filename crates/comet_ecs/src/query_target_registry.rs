use crate::Component;
use crate::structural_id::ComponentId;
use std::any::TypeId;
use std::collections::HashMap;
use std::mem::MaybeUninit;
use std::num::NonZeroUsize;

#[doc(hidden)]
#[derive(Clone, Copy)]
pub(crate) struct QueryCaster {
    cast_ref: unsafe fn(*const u8, *mut ()),
    cast_mut: unsafe fn(*mut u8, *mut ()),
}

impl QueryCaster {
    pub fn new(
        cast_ref: unsafe fn(*const u8, *mut ()),
        cast_mut: unsafe fn(*mut u8, *mut ()),
    ) -> Self {
        Self { cast_ref, cast_mut }
    }

    pub(crate) unsafe fn cast_ref<T: ?Sized>(&self, value: *const u8) -> *const T {
        let mut output = MaybeUninit::<*const T>::uninit();
        unsafe { (self.cast_ref)(value, output.as_mut_ptr().cast()) };
        unsafe { output.assume_init() }
    }

    pub(crate) unsafe fn cast_mut<T: ?Sized>(&self, value: *mut u8) -> *mut T {
        let mut output = MaybeUninit::<*mut T>::uninit();
        unsafe { (self.cast_mut)(value, output.as_mut_ptr().cast()) };
        unsafe { output.assume_init() }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct RegisteredCaster {
    pub(crate) caster: QueryCaster,
    pub(crate) contiguous: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct QueryTarget {
    pub(crate) component_type: TypeId,
    pub(crate) component: ComponentId,
    pub(crate) caster: Option<NonZeroUsize>,
}

#[doc(hidden)]
pub struct QueryTargets {
    targets: Vec<(TypeId, RegisteredCaster)>,
}

impl QueryTargets {
    pub(crate) fn new() -> Self {
        Self { targets: Vec::new() }
    }

    pub fn register<T: ?Sized + Component>(
        &mut self,
        cast_ref: unsafe fn(*const u8, *mut ()),
        cast_mut: unsafe fn(*mut u8, *mut ()),
    ) {
        self.register_caster::<T>(RegisteredCaster {
            caster: QueryCaster::new(cast_ref, cast_mut),
            contiguous: false,
        });
    }

    pub unsafe fn register_contiguous<T: ?Sized + Component>(
        &mut self,
        cast_ref: unsafe fn(*const u8, *mut ()),
        cast_mut: unsafe fn(*mut u8, *mut ()),
    ) {
        self.register_caster::<T>(RegisteredCaster {
            caster: QueryCaster::new(cast_ref, cast_mut),
            contiguous: true,
        });
    }

    fn register_caster<T: ?Sized + Component>(&mut self, caster: RegisteredCaster) {
        assert!(
            self.targets
                .iter()
                .all(|(target, _)| *target != TypeId::of::<T>()),
            "component registered the same query target more than once"
        );
        self.targets.push((TypeId::of::<T>(), caster));
    }

    pub(crate) fn register_component<C: Component>(&mut self) {
        unsafe fn cast_ref<C: Component>(value: *const u8, output: *mut ()) {
            unsafe { output.cast::<*const C>().write(value.cast::<C>()) };
        }

        unsafe fn cast_mut<C: Component>(value: *mut u8, output: *mut ()) {
            unsafe { output.cast::<*mut C>().write(value.cast::<C>()) };
        }

        unsafe { self.register_contiguous::<C>(cast_ref::<C>, cast_mut::<C>) };
    }

    pub(crate) fn into_targets(self) -> Vec<(TypeId, RegisteredCaster)> {
        self.targets
    }
}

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
