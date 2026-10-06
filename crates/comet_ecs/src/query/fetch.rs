use super::*;
use std::mem::{size_of, MaybeUninit};
use std::slice;

#[derive(Clone, Copy)]
pub(crate) struct DenseChangeState {
    columns: *mut Vec<ComponentChangeState>,
    column_count: usize,
    writable: bool,
}

impl DenseChangeState {
    pub(crate) fn from_shared(columns: &[Vec<ComponentChangeState>]) -> Self {
        Self {
            columns: columns.as_ptr() as *mut _,
            column_count: columns.len(),
            writable: false,
        }
    }

    pub(crate) fn from_mut(columns: &mut [Vec<ComponentChangeState>]) -> Self {
        Self {
            columns: columns.as_mut_ptr(),
            column_count: columns.len(),
            writable: true,
        }
    }

    pub(crate) unsafe fn get(&self, column: ColumnId, row: usize) -> Option<&ComponentChangeState> {
        let columns = unsafe { slice::from_raw_parts(self.columns, self.column_count) };
        columns.get(column.index())?.get(row)
    }

    pub(crate) unsafe fn get_mut(
        &mut self,
        column: ColumnId,
        row: usize,
    ) -> Option<&mut ComponentChangeState> {
        if !self.writable {
            return None;
        }
        let columns = unsafe { slice::from_raw_parts_mut(self.columns, self.column_count) };
        columns.get_mut(column.index())?.get_mut(row)
    }
}

pub(crate) struct QueryAccess {
    pub(crate) entities: *const Entity,
    pub(crate) columns: [*mut comet_structs::Column; MAX_QUERY_COMPONENTS],
    pub(crate) component_columns: [Option<ColumnId>; MAX_QUERY_COMPONENTS],

    pub(crate) casters: [Option<crate::QueryCaster>; MAX_QUERY_COMPONENTS],
    pub(crate) amounts: [usize; MAX_QUERY_PROJECTIONS],
    pub(crate) amount_count: usize,
    pub(crate) dense_change_state: DenseChangeState,
    pub(crate) spawn_ticks: *const HashMap<Entity, Tick>,
    pub(crate) component_event_tick: Tick,
    pub(crate) filter: Option<Arc<ResolvedQueryFilter>>,
    pub(crate) len: usize,
    pub(crate) row: usize,
}

pub(crate) trait EntityFetch {
    type Item;

    unsafe fn get(entities: *const Entity, len: usize, row: usize) -> Option<Self::Item>;
}

impl EntityFetch for Entity {
    type Item = Entity;

    unsafe fn get(entities: *const Entity, len: usize, row: usize) -> Option<Self::Item> {
        if row >= len {
            return None;
        }

        Some(unsafe { *entities.add(row) })
    }
}

pub(crate) trait ReadFetch<'a> {}

impl<'a, C: ?Sized + Component> ReadFetch<'a> for &'a C {}
impl<'a, T: ReadFetch<'a>> ReadFetch<'a> for Option<T> {}

unsafe fn direct_ref<C: ?Sized>(value: *const u8) -> *const C {
    assert_eq!(
        size_of::<*const C>(),
        size_of::<*const u8>(),
        "direct query fetch requires a sized component"
    );
    let mut output = MaybeUninit::<*const C>::uninit();
    unsafe { output.as_mut_ptr().cast::<*const u8>().write(value) };
    unsafe { output.assume_init() }
}

unsafe fn direct_mut<C: ?Sized>(value: *mut u8) -> *mut C {
    assert_eq!(
        size_of::<*mut C>(),
        size_of::<*mut u8>(),
        "direct query fetch requires a sized component"
    );
    let mut output = MaybeUninit::<*mut C>::uninit();
    unsafe { output.as_mut_ptr().cast::<*mut u8>().write(value) };
    unsafe { output.assume_init() }
}

pub(crate) trait WriteFetch<'a>: QueryItem<'a> {
    type Target: ?Sized + Component;

    fn type_id() -> TypeId {
        TypeId::of::<Self::Target>()
    }

    unsafe fn get(
        col: *mut comet_structs::Column,
        caster: Option<&crate::QueryCaster>,
        row: usize,
    ) -> Option<Self::Item>;

    fn writes() -> bool;

    fn required() -> bool {
        true
    }

    fn ranges() -> Vec<QueryRange> {
        Vec::new()
    }
}

impl<'a, C: ?Sized + Component> WriteFetch<'a> for &'a mut C {
    type Target = C;

    unsafe fn get(
        col: *mut comet_structs::Column,
        caster: Option<&crate::QueryCaster>,
        row: usize,
    ) -> Option<Self::Item> {
        let value = unsafe { (&*col).get_raw(row) };
        let value = if let Some(caster) = caster {
            unsafe { caster.cast_mut::<C>(value) }
        } else {
            unsafe { direct_mut::<C>(value) }
        };
        Some(unsafe { &mut *value })
    }

    fn writes() -> bool {
        true
    }
}

impl<'a, C: ?Sized + Component> WriteFetch<'a> for &'a C {
    type Target = C;

    unsafe fn get(
        col: *mut comet_structs::Column,
        caster: Option<&crate::QueryCaster>,
        row: usize,
    ) -> Option<Self::Item> {
        let value = unsafe { (&*col).get_raw(row) };
        let value = if let Some(caster) = caster {
            unsafe { caster.cast_ref::<C>(value) }
        } else {
            unsafe { direct_ref::<C>(value) }
        };
        Some(unsafe { &*value })
    }

    fn writes() -> bool {
        false
    }
}

impl<'a, T> WriteFetch<'a> for Option<T>
where
    T: WriteFetch<'a>,
{
    type Target = T::Target;

    unsafe fn get(
        col: *mut comet_structs::Column,
        caster: Option<&crate::QueryCaster>,
        row: usize,
    ) -> Option<Self::Item> {
        if col.is_null() {
            return Some(None);
        }
        unsafe { T::get(col, caster, row).map(Some) }
    }

    fn writes() -> bool {
        T::writes()
    }

    fn required() -> bool {
        false
    }

    fn ranges() -> Vec<QueryRange> {
        T::ranges()
    }
}
