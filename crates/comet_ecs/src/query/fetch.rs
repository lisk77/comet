use super::*;
use crate::component_changes::{ComponentChangeColumn, ComponentChangeSummary, CHANGE_CHUNK_LEN};
use std::mem::{size_of, size_of_val, MaybeUninit};
use std::ptr::NonNull;
use std::slice;

#[derive(Clone, Copy)]
pub(crate) struct DenseChangeState {
    columns: *mut ComponentChangeColumn,
    column_count: usize,
    writable: bool,
}

impl DenseChangeState {
    pub(crate) fn from_shared(columns: &[ComponentChangeColumn]) -> Self {
        Self {
            columns: columns.as_ptr() as *mut _,
            column_count: columns.len(),
            writable: false,
        }
    }

    pub(crate) fn from_mut(columns: &mut [ComponentChangeColumn]) -> Self {
        Self {
            columns: columns.as_mut_ptr(),
            column_count: columns.len(),
            writable: true,
        }
    }

    pub(crate) unsafe fn get(&self, column: ColumnId, row: usize) -> Option<&ComponentChangeState> {
        let columns = unsafe { slice::from_raw_parts(self.columns, self.column_count) };
        columns.get(column.index())?.states.get(row)
    }

    pub(crate) unsafe fn summary(
        &self,
        column: ColumnId,
    ) -> Option<&crate::component_changes::ComponentChangeSummary> {
        let columns = unsafe { slice::from_raw_parts(self.columns, self.column_count) };
        columns.get(column.index()).map(|column| &column.summary)
    }

    pub(crate) unsafe fn chunk_summary(
        &self,
        column: ColumnId,
        chunk: usize,
    ) -> Option<&crate::component_changes::ComponentChangeSummary> {
        let columns = unsafe { slice::from_raw_parts(self.columns, self.column_count) };
        columns.get(column.index())?.chunk_summary(chunk)
    }

    pub(super) fn writable_column(
        &self,
        column: ColumnId,
    ) -> Option<NonNull<ComponentChangeColumn>> {
        if !self.writable || column.index() >= self.column_count {
            return None;
        }
        NonNull::new(unsafe { self.columns.add(column.index()) })
    }

    pub(crate) unsafe fn mark_changed(&mut self, column: ColumnId, row: usize, tick: Tick) {
        if !self.writable {
            return;
        }
        let columns = unsafe { slice::from_raw_parts_mut(self.columns, self.column_count) };
        let Some(column) = columns.get_mut(column.index()) else {
            return;
        };
        let Some(state) = column.states.get_mut(row) else {
            return;
        };
        state.changed_tick = tick;
        column.record_changed(row, tick);
    }
}

pub(crate) struct QueryAccess {
    pub(crate) entities: *const Entity,
    pub(crate) columns: [*mut comet_structs::Column; MAX_QUERY_COMPONENTS],
    pub(crate) component_columns: [Option<ColumnId>; MAX_QUERY_COMPONENTS],

    pub(crate) casters: [Option<crate::QueryCaster>; MAX_QUERY_COMPONENTS],
    pub(super) has_casters: bool,
    pub(super) per_row: bool,
    pub(crate) amounts: [usize; MAX_QUERY_PROJECTIONS],
    pub(crate) amount_count: usize,
    pub(crate) dense_change_state: DenseChangeState,
    pub(crate) spawn_ticks: *const HashMap<Entity, Tick>,
    pub(crate) component_event_tick: Tick,
    pub(crate) filter: Option<Arc<ResolvedQueryFilter>>,
    pub(crate) len: usize,
    pub(crate) full_len: usize,
    pub(crate) row: usize,
}

impl QueryAccess {
    #[inline(always)]
    pub(super) unsafe fn entity(&self, row: usize) -> Option<Entity> {
        if row >= self.len {
            return None;
        }
        Some(unsafe { *self.entities.add(row) })
    }
}

pub struct BoundRead<C: ?Sized> {
    base: Option<NonNull<C>>,
    stride: usize,
}

impl<C: ?Sized> BoundRead<C> {
    pub(super) fn empty() -> Self {
        Self {
            base: None,
            stride: 0,
        }
    }

    #[inline(always)]
    pub(super) unsafe fn new<const DIRECT: bool>(
        column: *mut comet_structs::Column,
        caster: Option<&crate::QueryCaster>,
    ) -> Self {
        let column = unsafe { &*column };
        let base = unsafe { column.get_raw(0) };
        if DIRECT {
            let base = unsafe { direct_ref::<C>(base) };
            Self {
                base: Some(NonNull::new(base.cast_mut()).expect("bound column pointer")),
                stride: size_of_val(unsafe { &*base }),
            }
        } else {
            Self {
                base: Some(
                    NonNull::new(
                        match caster {
                            Some(caster) => unsafe { caster.cast_ref::<C>(base) },
                            None => unsafe { direct_ref::<C>(base) },
                        }
                        .cast_mut(),
                    )
                    .expect("bound column pointer"),
                ),
                stride: column.stride(),
            }
        }
    }

    #[inline(always)]
    pub(super) unsafe fn get_cursor<'a, const DIRECT: bool>(&self, row: usize) -> &'a C {
        let base = unsafe { self.base.unwrap_unchecked() }.as_ptr();
        let stride = if DIRECT {
            size_of_val(unsafe { &*base })
        } else {
            self.stride
        };
        unsafe { &*base.byte_add(row * stride) }
    }

    #[inline(always)]
    pub(super) unsafe fn get<'a>(&self, row: usize) -> &'a C {
        unsafe {
            &*self
                .base
                .unwrap_unchecked()
                .as_ptr()
                .byte_add(row * self.stride)
        }
    }
}

pub struct BoundWrite<C: ?Sized> {
    base: Option<NonNull<C>>,
    stride: usize,
    changes: *mut ComponentChangeState,
    chunks: *mut ComponentChangeSummary,
    tick: Tick,
}

impl<C: ?Sized> BoundWrite<C> {
    pub(super) fn empty() -> Self {
        Self {
            base: None,
            stride: 0,
            changes: std::ptr::null_mut(),
            chunks: std::ptr::null_mut(),
            tick: 0,
        }
    }

    #[inline(always)]
    pub(super) unsafe fn new<const DIRECT: bool>(
        column: *mut comet_structs::Column,
        caster: Option<&crate::QueryCaster>,
        changes: NonNull<ComponentChangeColumn>,
        tick: Tick,
        first_row: usize,
    ) -> Self {
        let column = unsafe { &*column };
        let base = unsafe { column.get_raw(0) };
        let changes = unsafe { &mut *changes.as_ptr() };
        changes.record_changed(first_row, tick);
        Self {
            base: Some(
                NonNull::new(match caster {
                    Some(caster) if !DIRECT => unsafe { caster.cast_mut::<C>(base) },
                    _ => unsafe { direct_mut::<C>(base) },
                })
                .expect("bound column pointer"),
            ),
            stride: column.stride(),
            changes: changes.states.as_mut_ptr(),
            chunks: changes.chunk_summaries.as_mut_ptr(),
            tick,
        }
    }

    #[inline(always)]
    pub(super) unsafe fn get<'a, const DIRECT: bool, const CHECK_CHUNK: bool>(
        &self,
        row: usize,
    ) -> &'a mut C {
        unsafe {
            // Bound writes traverse a validated contiguous row range while the
            // scene is exclusively borrowed, so both change arrays remain stable.
            (*self.changes.add(row)).changed_tick = self.tick;
            if CHECK_CHUNK && row % CHANGE_CHUNK_LEN == 0 {
                (*self.chunks.add(row / CHANGE_CHUNK_LEN)).record_changed(self.tick);
            }
            let base = self.base.unwrap_unchecked().as_ptr();
            let stride = if DIRECT {
                std::mem::size_of_val_raw(base)
            } else {
                self.stride
            };
            &mut *base.byte_add(row * stride)
        }
    }
}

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

pub(super) unsafe fn fetch_ref<'a, C: ?Sized + Component>(
    column: *mut comet_structs::Column,
    caster: Option<&crate::QueryCaster>,
    row: usize,
) -> &'a C {
    let value = unsafe { (&*column).get_raw(row) };
    let value = if let Some(caster) = caster {
        unsafe { caster.cast_ref::<C>(value) }
    } else {
        unsafe { direct_ref::<C>(value) }
    };
    unsafe { &*value }
}

pub(super) unsafe fn fetch_mut<'a, C: ?Sized + Component>(
    column: *mut comet_structs::Column,
    caster: Option<&crate::QueryCaster>,
    row: usize,
) -> &'a mut C {
    let value = unsafe { (&*column).get_raw(row) };
    let value = if let Some(caster) = caster {
        unsafe { caster.cast_mut::<C>(value) }
    } else {
        unsafe { direct_mut::<C>(value) }
    };
    unsafe { &mut *value }
}
