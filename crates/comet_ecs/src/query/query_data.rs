use super::declaration::data::{EntityIdentity, OptionalIdentity, ReadIdentity, WriteIdentity};
use super::fetch::{fetch_mut, fetch_ref, BoundRead, BoundWrite};
use super::*;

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
    },
    Amount {
        target: TypeId,
    },
}

#[doc(hidden)]
pub trait QueryItem<'a> {
    type Item;
}

impl<'a, C: ?Sized + Component> QueryItem<'a> for &'a C {
    type Item = &'a C;
}

impl<'a, C: ?Sized + Component> QueryItem<'a> for &'a mut C {
    type Item = &'a mut C;
}

impl<'a, T: QueryItem<'a>> QueryItem<'a> for Option<T> {
    type Item = Option<T::Item>;
}

impl<'a> QueryItem<'a> for Entity {
    type Item = Entity;
}

pub(crate) trait QueryElement<'a>: QueryItem<'a> {
    type Static: 'static;
    type Bound;
    const WRITES: bool = false;

    const COMPONENT_TYPE: Option<TypeId> = None;
    fn projection() -> Projection;
    unsafe fn fetch(row: &mut RowFetch<'_>) -> Option<Self::Item>;
    unsafe fn bind<const DIRECT: bool>(slots: &mut RowFetch<'_>) -> Self::Bound;
    unsafe fn fetch_bound(bound: &Self::Bound, access: &mut QueryAccess, row: usize) -> Self::Item;
}

pub(super) trait ComponentQueryElement<'a>: QueryElement<'a> {}

pub(crate) trait QueryData<'a>: QueryItem<'a> + Sized {
    type Static: 'static;
    type Bound;
    const WRITES: bool;

    const COMPONENT_TYPES: &'static [Option<TypeId>];
    fn projections() -> impl IntoIterator<Item = Projection>;
    unsafe fn fetch(row: &mut RowFetch<'_>) -> Option<Self::Item>;
    unsafe fn bind<const DIRECT: bool>(slots: &mut RowFetch<'_>) -> Self::Bound;
    unsafe fn fetch_bound(bound: &Self::Bound, access: &mut QueryAccess, row: usize) -> Self::Item;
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
    type Static = ReadIdentity<C>;
    type Bound = BoundRead<C>;

    const COMPONENT_TYPE: Option<TypeId> = Some(TypeId::of::<C>());

    fn projection() -> Projection {
        Projection {
            kind: ProjectionKind::Component {
                target: TypeId::of::<C>(),
                required: true,
                writes: false,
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
    type Static = WriteIdentity<C>;
    type Bound = (BoundWrite<C>, Option<ColumnId>);
    const WRITES: bool = true;

    const COMPONENT_TYPE: Option<TypeId> = Some(TypeId::of::<C>());

    fn projection() -> Projection {
        Projection {
            kind: ProjectionKind::Component {
                target: TypeId::of::<C>(),
                required: true,
                writes: true,
            },
            ranges: Vec::new(),
        }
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
        let bound = unsafe {
            BoundWrite::new::<DIRECT>(access.columns[slot], access.casters[slot].as_ref())
        };
        (bound, access.component_columns[slot])
    }

    #[inline(always)]
    unsafe fn fetch_bound(
        (bound, column): &Self::Bound,
        access: &mut QueryAccess,
        row: usize,
    ) -> Self::Item {
        unsafe {
            mark_component_changed(access, *column, row);
            bound.get(row)
        }
    }
}

impl<'a, T: ComponentQueryElement<'a>> QueryElement<'a> for Option<T> {
    type Static = OptionalIdentity<T::Static>;
    type Bound = Option<T::Bound>;
    const WRITES: bool = <T as QueryElement<'a>>::WRITES;

    const COMPONENT_TYPE: Option<TypeId> = T::COMPONENT_TYPE;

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
}

impl<'a, C: ?Sized + Component> ComponentQueryElement<'a> for &'a C {}
impl<'a, C: ?Sized + Component> ComponentQueryElement<'a> for &'a mut C {}
impl<'a, T: ComponentQueryElement<'a>> ComponentQueryElement<'a> for Option<T> {}

impl<'a> QueryElement<'a> for Entity {
    type Static = EntityIdentity;
    type Bound = ();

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
    unsafe fn bind<const DIRECT: bool>(_: &mut RowFetch<'_>) -> Self::Bound {}

    #[inline(always)]
    unsafe fn fetch_bound(_: &Self::Bound, access: &mut QueryAccess, row: usize) -> Self::Item {
        unsafe { *access.entities.add(row) }
    }
}

impl<'a, T: QueryElement<'a>> QueryData<'a> for T {
    type Static = T::Static;
    type Bound = T::Bound;
    const WRITES: bool = <T as QueryElement<'a>>::WRITES;

    const COMPONENT_TYPES: &'static [Option<TypeId>] = &[T::COMPONENT_TYPE];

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
        }

        impl<'a, $($ty),+> QueryData<'a> for ($($ty,)+)
        where
            $($ty: QueryElement<'a> + 'a),+
        {
            type Static = ($(<$ty as QueryElement<'a>>::Static,)+);
            type Bound = ($(<$ty as QueryElement<'a>>::Bound,)+);
            const WRITES: bool = false $(|| <$ty as QueryElement<'a>>::WRITES)+;

            const COMPONENT_TYPES: &'static [Option<TypeId>] = &[$(<$ty as QueryElement<'a>>::COMPONENT_TYPE),+];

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
        Query::from_plan(scene, plan, concrete, unfiltered, diagnostics)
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
        Query::from_plan_mut(scene, &plan, concrete, unfiltered, diagnostics)
    }
}
