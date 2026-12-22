use super::binding::MutableBinding;
use super::fetch::{fetch_mut, fetch_ref, BoundRead, BoundWrite};
use super::planner::PlannedColumn;
use super::*;
use crate::archetypes::Archetype;
use crate::query_target_registry::QueryTargetRegistry;
use std::slice::Iter;

pub(crate) const MAX_QUERY_COMPONENTS: usize = 8;
pub(crate) const MAX_QUERY_PROJECTIONS: usize = 9;

pub(crate) struct Projection {
    pub(super) kind: ProjectionKind,
    pub(super) ranges: Vec<Selector>,
}

pub(crate) enum ProjectionKind {
    Entity,
    Component {
        target: TypeId,
        required: bool,
        writes: bool,
        wide: bool,
    },
    Amount {
        target: TypeId,
    },
}

#[doc(hidden)]
pub trait QueryItem<'a> {
    type Item;
    type Bound;
}

#[doc(hidden)]
pub trait QueryShape {
    type Rebind<'w>: QueryItem<'w> + 'w;
}

impl<C: ?Sized + Component> QueryShape for &C {
    type Rebind<'w> = &'w C;
}

impl<C: ?Sized + Component> QueryShape for &mut C {
    type Rebind<'w> = &'w mut C;
}

impl<T: QueryShape> QueryShape for Option<T> {
    type Rebind<'w> = Option<T::Rebind<'w>>;
}

impl QueryShape for Entity {
    type Rebind<'w> = Entity;
}

impl<'a, C: ?Sized + Component> QueryItem<'a> for &'a C {
    type Item = &'a C;
    type Bound = BoundRead<C>;
}

impl<'a, C: ?Sized + Component> QueryItem<'a> for &'a mut C {
    type Item = &'a mut C;
    type Bound = BoundWrite<C>;
}

impl<'a, T: QueryItem<'a>> QueryItem<'a> for Option<T> {
    type Item = Option<T::Item>;
    type Bound = Option<T::Bound>;
}

impl<'a> QueryItem<'a> for Entity {
    type Item = Entity;
    type Bound = *const Entity;
}

pub(crate) trait QueryElement<'a>: QueryItem<'a> + QueryShape {
    const WRITES: bool = false;
    const WIDE_FETCH: bool = false;

    fn projection() -> Projection;
    unsafe fn fetch(row: &mut RowFetch<'_>) -> Option<Self::Item>;
    unsafe fn bind<const DIRECT: bool>(slots: &mut RowFetch<'_>) -> Self::Bound;
    unsafe fn fetch_bound(bound: &Self::Bound, access: &mut QueryAccess, row: usize) -> Self::Item;
    fn empty_cursor() -> Self::Bound {
        unreachable!("shared cursor cannot bind a write fetch")
    }

    unsafe fn bind_cursor<const DIRECT: bool>(
        _: &Archetype,
        _: &mut Iter<'_, Option<PlannedColumn>>,
        _: &mut Iter<'_, usize>,
        _: &QueryTargetRegistry,
    ) -> Option<Self::Bound> {
        unreachable!("shared cursor cannot bind a write fetch")
    }

    unsafe fn bind_cursor_mut(
        binding: &MutableBinding,
        columns: &mut Iter<'_, Option<PlannedColumn>>,
        amounts: &mut Iter<'_, usize>,
        tick: Tick,
    ) -> Self::Bound;

    unsafe fn fetch_cursor<const DIRECT: bool>(_: &Self::Bound, _: usize) -> Self::Item {
        unreachable!("shared cursor cannot read a write fetch")
    }

    unsafe fn fetch_in_chunk(bound: &Self::Bound, row: usize) -> Self::Item {
        unsafe { Self::fetch_cursor::<true>(bound, row) }
    }
}

pub(super) trait ComponentQueryElement<'a>: QueryElement<'a> {}

pub(crate) trait QueryData<'a>: QueryItem<'a> + QueryShape + Sized {
    const WRITES: bool;
    const WIDE_FETCH: bool;
    const ALL_WIDE_FETCH: bool;

    fn projections() -> impl IntoIterator<Item = Projection>;
    unsafe fn fetch(row: &mut RowFetch<'_>) -> Option<Self::Item>;
    unsafe fn bind<const DIRECT: bool>(slots: &mut RowFetch<'_>) -> Self::Bound;
    unsafe fn fetch_bound(bound: &Self::Bound, access: &mut QueryAccess, row: usize) -> Self::Item;
    fn empty_cursor() -> Self::Bound;
    unsafe fn set_cursor<const DIRECT: bool>(
        bound: &mut Self::Bound,
        archetype: &Archetype,
        column_ids: &[Option<PlannedColumn>],
        amount_values: &[usize],
        registry: &QueryTargetRegistry,
    ) -> Option<()>;
    unsafe fn bind_mut(
        binding: &MutableBinding,
        column_ids: &[Option<PlannedColumn>],
        amount_values: &[usize],
        tick: Tick,
    ) -> Self::Bound;
    unsafe fn fetch_cursor<const STATIC_STRIDES: bool>(
        bound: &Self::Bound,
        row: usize,
    ) -> Self::Item;
    unsafe fn fetch_in_chunk(bound: &Self::Bound, row: usize) -> Self::Item;
}

pub(crate) trait ReadQueryData<'a>: QueryData<'a> {}

pub(crate) struct RowFetch<'s> {
    access: &'s mut QueryAccess,
    row: usize,
    component_slot: usize,
    amount_slot: usize,
}

impl<'s> RowFetch<'s> {
    #[inline(always)]
    pub(super) fn new(access: &'s mut QueryAccess, row: usize) -> Self {
        Self {
            access,
            row,
            component_slot: 0,
            amount_slot: 0,
        }
    }

    #[inline(always)]
    pub(super) fn amount(&mut self) -> Option<usize> {
        let slot = self.amount_slot;
        self.amount_slot += 1;
        self.access.amounts[..self.access.amount_count]
            .get(slot)
            .copied()
    }

    #[inline(always)]
    fn component(&mut self) -> usize {
        let slot = self.component_slot;
        self.component_slot += 1;
        slot
    }
}

impl<'a, C: ?Sized + Component> QueryElement<'a> for &'a C {
    const WIDE_FETCH: bool = std::mem::size_of::<*const C>() > std::mem::size_of::<usize>();

    fn projection() -> Projection {
        Projection {
            kind: ProjectionKind::Component {
                target: TypeId::of::<C>(),
                required: true,
                writes: false,
                wide: <Self as QueryElement<'a>>::WIDE_FETCH,
            },
            ranges: Vec::new(),
        }
    }

    #[inline(always)]
    unsafe fn fetch(row: &mut RowFetch<'_>) -> Option<Self::Item> {
        let slot = row.component();
        let access = &row.access;
        Some(unsafe {
            fetch_ref::<C>(access.columns[slot], access.casters[slot].as_ref(), row.row)
        })
    }

    #[inline(always)]
    unsafe fn bind<const DIRECT: bool>(slots: &mut RowFetch<'_>) -> Self::Bound {
        let slot = slots.component();
        let access = &slots.access;
        unsafe { BoundRead::new::<DIRECT>(access.columns[slot], access.casters[slot].as_ref()) }
    }

    #[inline(always)]
    unsafe fn fetch_bound(bound: &Self::Bound, _: &mut QueryAccess, row: usize) -> Self::Item {
        unsafe { bound.get(row) }
    }

    fn empty_cursor() -> Self::Bound {
        BoundRead::empty()
    }

    #[inline(always)]
    unsafe fn bind_cursor<const DIRECT: bool>(
        archetype: &Archetype,
        columns: &mut Iter<'_, Option<PlannedColumn>>,
        _: &mut Iter<'_, usize>,
        registry: &QueryTargetRegistry,
    ) -> Option<Self::Bound> {
        let column = columns
            .next()
            .copied()
            .flatten()
            .expect("required query column");
        let pointer = std::ptr::from_ref(archetype.column(column.column())).cast_mut();
        if DIRECT {
            return Some(unsafe { BoundRead::new::<true>(pointer, None) });
        }
        let Some(caster) = column.caster else {
            return Some(unsafe { BoundRead::new::<true>(pointer, None) });
        };
        let caster = registry.caster(caster);
        if !caster.contiguous {
            return None;
        }
        Some(unsafe { BoundRead::new::<false>(pointer, Some(&caster.caster)) })
    }

    #[inline(always)]
    unsafe fn bind_cursor_mut(
        binding: &MutableBinding,
        columns: &mut Iter<'_, Option<PlannedColumn>>,
        _: &mut Iter<'_, usize>,
        _: Tick,
    ) -> Self::Bound {
        let column = columns
            .next()
            .copied()
            .flatten()
            .expect("required query column");
        unsafe { BoundRead::new::<true>(binding.columns.add(column.column().index()), None) }
    }

    #[inline(always)]
    unsafe fn fetch_cursor<const DIRECT: bool>(bound: &Self::Bound, row: usize) -> Self::Item {
        unsafe { bound.get_cursor::<DIRECT>(row) }
    }
}

#[inline(always)]
unsafe fn mark_component_changed(access: &mut QueryAccess, column: Option<ColumnId>, row: usize) {
    if let Some(column) = column {
        unsafe {
            access
                .dense_change_state
                .mark_changed(column, row, access.component_event_tick);
        }
    }
}

impl<'a, C: ?Sized + Component> QueryElement<'a> for &'a mut C {
    const WRITES: bool = true;

    const WIDE_FETCH: bool = std::mem::size_of::<*const C>() > std::mem::size_of::<usize>();

    fn projection() -> Projection {
        Projection {
            kind: ProjectionKind::Component {
                target: TypeId::of::<C>(),
                required: true,
                writes: true,
                wide: <Self as QueryElement<'a>>::WIDE_FETCH,
            },
            ranges: Vec::new(),
        }
    }

    fn empty_cursor() -> Self::Bound {
        BoundWrite::empty()
    }

    #[inline(always)]
    unsafe fn fetch(row: &mut RowFetch<'_>) -> Option<Self::Item> {
        let slot = row.component();
        let access = &mut row.access;
        let column = access.component_columns[slot];
        Some(unsafe {
            mark_component_changed(access, column, row.row);
            fetch_mut::<C>(access.columns[slot], access.casters[slot].as_ref(), row.row)
        })
    }

    #[inline(always)]
    unsafe fn bind<const DIRECT: bool>(slots: &mut RowFetch<'_>) -> Self::Bound {
        let slot = slots.component();
        let access = &slots.access;
        let changes = access.component_columns[slot]
            .and_then(|column| access.dense_change_state.writable_column(column))
            .expect("mutable query change column");
        unsafe {
            BoundWrite::new::<DIRECT>(
                access.columns[slot],
                access.casters[slot].as_ref(),
                changes,
                access.component_event_tick,
                access.row,
            )
        }
    }

    #[inline(always)]
    unsafe fn bind_cursor_mut(
        binding: &MutableBinding,
        columns: &mut Iter<'_, Option<PlannedColumn>>,
        _: &mut Iter<'_, usize>,
        tick: Tick,
    ) -> Self::Bound {
        let column = columns
            .next()
            .copied()
            .flatten()
            .expect("required query column")
            .column();
        let changes = binding
            .changes
            .writable_column(column)
            .expect("mutable query change column");
        unsafe {
            BoundWrite::new::<true>(
                binding.columns.add(column.index()),
                None,
                changes,
                tick,
                0,
            )
        }
    }

    #[inline(always)]
    unsafe fn fetch_bound(bound: &Self::Bound, _: &mut QueryAccess, row: usize) -> Self::Item {
        unsafe { bound.get::<false, true>(row) }
    }

    #[inline(always)]
    unsafe fn fetch_cursor<const DIRECT: bool>(bound: &Self::Bound, row: usize) -> Self::Item {
        unsafe { bound.get::<DIRECT, true>(row) }
    }

    #[inline(always)]
    unsafe fn fetch_in_chunk(bound: &Self::Bound, row: usize) -> Self::Item {
        unsafe { bound.get::<true, false>(row) }
    }
}

impl<'a, T: ComponentQueryElement<'a>> QueryElement<'a> for Option<T> {
    const WRITES: bool = <T as QueryElement<'a>>::WRITES;
    const WIDE_FETCH: bool = T::WIDE_FETCH;

    fn projection() -> Projection {
        let mut projection = T::projection();
        let ProjectionKind::Component { required, .. } = &mut projection.kind else {
            unreachable!()
        };
        *required = false;
        projection
    }

    #[inline(always)]
    unsafe fn fetch(row: &mut RowFetch<'_>) -> Option<Self::Item> {
        if row.access.columns[row.component_slot].is_null() {
            row.component();
            return Some(None);
        }
        unsafe { T::fetch(row).map(Some) }
    }

    #[inline(always)]
    unsafe fn bind<const DIRECT: bool>(slots: &mut RowFetch<'_>) -> Self::Bound {
        if slots.access.columns[slots.component_slot].is_null() {
            slots.component();
            return None;
        }
        Some(unsafe { T::bind::<DIRECT>(slots) })
    }

    #[inline(always)]
    unsafe fn fetch_bound(bound: &Self::Bound, access: &mut QueryAccess, row: usize) -> Self::Item {
        bound
            .as_ref()
            .map(|bound| unsafe { T::fetch_bound(bound, access, row) })
    }

    fn empty_cursor() -> Self::Bound {
        None
    }

    #[inline(always)]
    unsafe fn bind_cursor<const DIRECT: bool>(
        archetype: &Archetype,
        columns: &mut Iter<'_, Option<PlannedColumn>>,
        amounts: &mut Iter<'_, usize>,
        registry: &QueryTargetRegistry,
    ) -> Option<Self::Bound> {
        if matches!(columns.as_slice().first(), Some(None)) {
            columns.next();
            return Some(None);
        }
        unsafe { T::bind_cursor::<DIRECT>(archetype, columns, amounts, registry).map(Some) }
    }

    #[inline(always)]
    unsafe fn bind_cursor_mut(
        binding: &MutableBinding,
        columns: &mut Iter<'_, Option<PlannedColumn>>,
        amounts: &mut Iter<'_, usize>,
        tick: Tick,
    ) -> Self::Bound {
        if matches!(columns.as_slice().first(), Some(None)) {
            columns.next();
            return None;
        }
        Some(unsafe { T::bind_cursor_mut(binding, columns, amounts, tick) })
    }

    #[inline(always)]
    unsafe fn fetch_cursor<const DIRECT: bool>(bound: &Self::Bound, row: usize) -> Self::Item {
        bound
            .as_ref()
            .map(|bound| unsafe { T::fetch_cursor::<DIRECT>(bound, row) })
    }

    #[inline(always)]
    unsafe fn fetch_in_chunk(bound: &Self::Bound, row: usize) -> Self::Item {
        bound.as_ref().map(|bound| unsafe { T::fetch_in_chunk(bound, row) })
    }
}

impl<'a, C: ?Sized + Component> ComponentQueryElement<'a> for &'a C {}
impl<'a, C: ?Sized + Component> ComponentQueryElement<'a> for &'a mut C {}
impl<'a, T: ComponentQueryElement<'a>> ComponentQueryElement<'a> for Option<T> {}

impl<'a> QueryElement<'a> for Entity {
    fn projection() -> Projection {
        Projection {
            kind: ProjectionKind::Entity,
            ranges: Vec::new(),
        }
    }

    #[inline(always)]
    unsafe fn fetch(row: &mut RowFetch<'_>) -> Option<Self::Item> {
        unsafe { row.access.entity(row.row) }
    }

    #[inline(always)]
    unsafe fn bind<const DIRECT: bool>(slots: &mut RowFetch<'_>) -> Self::Bound {
        slots.access.entities
    }

    #[inline(always)]
    unsafe fn fetch_bound(entities: &Self::Bound, _: &mut QueryAccess, row: usize) -> Self::Item {
        unsafe { *entities.add(row) }
    }

    fn empty_cursor() -> Self::Bound {
        std::ptr::null()
    }

    #[inline(always)]
    unsafe fn bind_cursor<const DIRECT: bool>(
        archetype: &Archetype,
        _: &mut Iter<'_, Option<PlannedColumn>>,
        _: &mut Iter<'_, usize>,
        _: &QueryTargetRegistry,
    ) -> Option<Self::Bound> {
        Some(archetype.entities().as_ptr())
    }

    #[inline(always)]
    unsafe fn bind_cursor_mut(
        binding: &MutableBinding,
        _: &mut Iter<'_, Option<PlannedColumn>>,
        _: &mut Iter<'_, usize>,
        _: Tick,
    ) -> Self::Bound {
        binding.entities
    }

    #[inline(always)]
    unsafe fn fetch_cursor<const DIRECT: bool>(entities: &Self::Bound, row: usize) -> Self::Item {
        unsafe { *entities.add(row) }
    }
}

impl<'a, T: QueryElement<'a>> QueryData<'a> for T {
    const WRITES: bool = <T as QueryElement<'a>>::WRITES;
    const WIDE_FETCH: bool = T::WIDE_FETCH;
    const ALL_WIDE_FETCH: bool = T::WIDE_FETCH;

    fn projections() -> impl IntoIterator<Item = Projection> {
        [T::projection()]
    }

    #[inline(always)]
    unsafe fn fetch(row: &mut RowFetch<'_>) -> Option<Self::Item> {
        unsafe { T::fetch(row) }
    }

    #[inline(always)]
    unsafe fn bind<const DIRECT: bool>(slots: &mut RowFetch<'_>) -> Self::Bound {
        unsafe { T::bind::<DIRECT>(slots) }
    }

    #[inline(always)]
    unsafe fn fetch_bound(bound: &Self::Bound, access: &mut QueryAccess, row: usize) -> Self::Item {
        unsafe { T::fetch_bound(bound, access, row) }
    }

    fn empty_cursor() -> Self::Bound {
        T::empty_cursor()
    }

    #[inline(always)]
    unsafe fn set_cursor<const DIRECT: bool>(
        bound: &mut Self::Bound,
        archetype: &Archetype,
        column_ids: &[Option<PlannedColumn>],
        amount_values: &[usize],
        registry: &QueryTargetRegistry,
    ) -> Option<()> {
        *bound = unsafe {
            T::bind_cursor::<DIRECT>(
                archetype,
                &mut column_ids.iter(),
                &mut amount_values.iter(),
                registry,
            )?
        };
        Some(())
    }

    #[inline(always)]
    unsafe fn bind_mut(
        binding: &MutableBinding,
        column_ids: &[Option<PlannedColumn>],
        amount_values: &[usize],
        tick: Tick,
    ) -> Self::Bound {
        unsafe {
            T::bind_cursor_mut(
                binding,
                &mut column_ids.iter(),
                &mut amount_values.iter(),
                tick,
            )
        }
    }

    #[inline(always)]
    unsafe fn fetch_cursor<const STATIC_STRIDES: bool>(
        bound: &Self::Bound,
        row: usize,
    ) -> Self::Item {
        unsafe {
            if T::WIDE_FETCH || !STATIC_STRIDES {
                T::fetch_cursor::<false>(bound, row)
            } else {
                T::fetch_cursor::<true>(bound, row)
            }
        }
    }

    #[inline(always)]
    unsafe fn fetch_in_chunk(bound: &Self::Bound, row: usize) -> Self::Item {
        unsafe { T::fetch_in_chunk(bound, row) }
    }
}

impl<'a, C: ?Sized + Component> ReadQueryData<'a> for &'a C {}
impl<'a, T: ComponentQueryElement<'a> + ReadQueryData<'a>> ReadQueryData<'a> for Option<T> {}
impl<'a> ReadQueryData<'a> for Entity {}

macro_rules! impl_tuple_query_data {
    ($($ty:ident: $slot:tt),+) => {
        impl<'a, $($ty),+> QueryItem<'a> for ($($ty,)+)
        where
            $($ty: QueryItem<'a> + 'a),+
        {
            type Item = ($(<$ty as QueryItem<'a>>::Item,)+);
            type Bound = ($(<$ty as QueryItem<'a>>::Bound,)+);
        }

        impl<$($ty: QueryShape),+> QueryShape for ($($ty,)+) {
            type Rebind<'w> = ($($ty::Rebind<'w>,)+);
        }

        impl<'a, $($ty),+> QueryData<'a> for ($($ty,)+)
        where
            $($ty: QueryElement<'a> + 'a),+
        {
            const WRITES: bool = false $(|| <$ty as QueryElement<'a>>::WRITES)+;
            const WIDE_FETCH: bool = false $(|| <$ty as QueryElement<'a>>::WIDE_FETCH)+;
            const ALL_WIDE_FETCH: bool = true $(&& <$ty as QueryElement<'a>>::WIDE_FETCH)+;


            fn projections() -> impl IntoIterator<Item = Projection> {
                [$(<$ty as QueryElement<'a>>::projection()),+]
            }

            #[inline(always)]
            unsafe fn fetch(row: &mut RowFetch<'_>) -> Option<Self::Item> {
                unsafe { Some(($(<$ty as QueryElement<'a>>::fetch(row)?,)+)) }
            }

            #[inline(always)]
            unsafe fn bind<const DIRECT: bool>(slots: &mut RowFetch<'_>) -> Self::Bound {
                unsafe { ($(<$ty as QueryElement<'a>>::bind::<DIRECT>(slots),)+) }
            }

            #[inline(always)]
            unsafe fn fetch_bound(
                bound: &Self::Bound,
                access: &mut QueryAccess,
                row: usize,
            ) -> Self::Item {
                unsafe { ($(<$ty as QueryElement<'a>>::fetch_bound(&bound.$slot, access, row),)+) }
            }


            fn empty_cursor() -> Self::Bound {
                ($(<$ty as QueryElement<'a>>::empty_cursor(),)+)
            }

            #[inline(always)]
            unsafe fn set_cursor<const DIRECT: bool>(
                bound: &mut Self::Bound,
                archetype: &Archetype,
                column_ids: &[Option<PlannedColumn>],
                amount_values: &[usize],
                registry: &QueryTargetRegistry,
            ) -> Option<()> {
                let mut columns = column_ids.iter();
                let mut amounts = amount_values.iter();
                $(bound.$slot = unsafe {
                    <$ty as QueryElement<'a>>::bind_cursor::<DIRECT>(archetype, &mut columns, &mut amounts, registry)?
                };)+
                Some(())
            }

            #[inline(always)]
            unsafe fn bind_mut(
                binding: &MutableBinding,
                column_ids: &[Option<PlannedColumn>],
                amount_values: &[usize],
                tick: Tick,
            ) -> Self::Bound {
                let mut columns = column_ids.iter();
                let mut amounts = amount_values.iter();
                unsafe { ($(<$ty as QueryElement<'a>>::bind_cursor_mut(binding, &mut columns, &mut amounts, tick),)+) }
            }

            #[inline(always)]
            unsafe fn fetch_cursor<const STATIC_STRIDES: bool>(bound: &Self::Bound, row: usize) -> Self::Item {
                unsafe {
                    ($(if STATIC_STRIDES && !<$ty as QueryElement<'a>>::WIDE_FETCH {
                        <$ty as QueryElement<'a>>::fetch_cursor::<true>(&bound.$slot, row)
                    } else {
                        <$ty as QueryElement<'a>>::fetch_cursor::<false>(&bound.$slot, row)
                    },)+)
                }
            }

            #[inline(always)]
            unsafe fn fetch_in_chunk(bound: &Self::Bound, row: usize) -> Self::Item {
                unsafe { ($(<$ty as QueryElement<'a>>::fetch_in_chunk(&bound.$slot, row),)+) }
            }
        }

        impl<'a, $($ty),+> ReadQueryData<'a> for ($($ty,)+)
        where
            $($ty: QueryElement<'a> + ReadQueryData<'a> + 'a),+
        {
        }
    };
}

impl_tuple_query_data!(A: 0);
impl_tuple_query_data!(A: 0, B: 1);
impl_tuple_query_data!(A: 0, B: 1, C: 2);
impl_tuple_query_data!(A: 0, B: 1, C: 2, D: 3);
impl_tuple_query_data!(A: 0, B: 1, C: 2, D: 3, E: 4);
impl_tuple_query_data!(A: 0, B: 1, C: 2, D: 3, E: 4, F: 5);
impl_tuple_query_data!(A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6);
impl_tuple_query_data!(A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6, H: 7);
impl_tuple_query_data!(A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6, H: 7, I: 8);

impl<'a, Data, Filters> QuerySpec<'a> for QueryParam<Data, Filters>
where
    Data: ReadQueryData<'a> + 'a,
    Filters: QueryFilterSet,
{
    type Data = Data;
    type Filters = Filters;

    fn build(scene: &'a Scene) -> Query<'a, Data, Filters> {
        let id = QueryId::of::<Data, Filters>();
        let mut diagnostics =
            QueryDiagnostics::new::<Data, Filters>(false, scene.archetypes().len(), id);
        let (plan, concrete, unfiltered) =
            super::planner::query_plan::<Data, Filters>(scene, id, &mut diagnostics);
        Query::from_plan(
            scene,
            super::planner::PlanRef::Shared(plan),
            concrete,
            unfiltered,
            diagnostics,
        )
    }
}

impl<'a, Data, Filters> QuerySpecMut<'a> for QueryParam<Data, Filters>
where
    Data: QueryData<'a> + 'a,
    Filters: QueryFilterSet,
{
    type Data = Data;
    type Filters = Filters;

    fn build(scene: &'a mut Scene) -> Query<'a, Data, Filters> {
        let id = QueryId::of::<Data, Filters>();
        let mut diagnostics =
            QueryDiagnostics::new::<Data, Filters>(true, scene.archetypes().len(), id);
        let (plan, concrete, unfiltered) =
            super::planner::query_plan::<Data, Filters>(scene, id, &mut diagnostics);
        if Data::WRITES {
            Query::from_plan_mut(
                scene,
                super::planner::PlanRef::Shared(plan),
                concrete,
                unfiltered,
                diagnostics,
            )
        } else {
            Query::from_plan(
                scene,
                super::planner::PlanRef::Shared(plan),
                concrete,
                unfiltered,
                diagnostics,
            )
        }
    }
}
