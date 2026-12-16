use super::declaration::data::{EntityIdentity, OptionalIdentity, ReadIdentity, WriteIdentity};
use super::fetch::{fetch_mut, fetch_ref};
use super::*;

pub(crate) const MAX_QUERY_COMPONENTS: usize = 8;
pub(crate) const MAX_QUERY_PROJECTIONS: usize = 9;

pub(crate) struct Projection {
    pub(super) kind: ProjectionKind,
    pub(super) ranges: Vec<QueryRange>,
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

    fn projection() -> Projection;
    unsafe fn fetch(row: &mut RowFetch<'_>) -> Option<Self::Item>;
}

pub(super) trait ComponentQueryElement<'a>: QueryElement<'a> {}

pub(crate) trait QueryData<'a>: QueryItem<'a> + Sized {
    type Static: 'static;

    fn projections() -> impl IntoIterator<Item = Projection>;
    unsafe fn fetch(row: &mut RowFetch<'_>) -> Option<Self::Item>;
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
}

impl<'a, C: ?Sized + Component> QueryElement<'a> for &'a mut C {
    type Static = WriteIdentity<C>;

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
        if let Some(column) = access.component_columns[slot] {
            unsafe {
                access.dense_change_state.mark_changed(
                    column,
                    row.row,
                    access.component_event_tick,
                );
            }
        }
        Some(unsafe {
            fetch_mut::<C>(access.columns[slot], access.casters[slot].as_ref(), row.row)
        })
    }
}

impl<'a, T: ComponentQueryElement<'a>> QueryElement<'a> for Option<T> {
    type Static = OptionalIdentity<T::Static>;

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
}

impl<'a, C: ?Sized + Component> ComponentQueryElement<'a> for &'a C {}
impl<'a, C: ?Sized + Component> ComponentQueryElement<'a> for &'a mut C {}
impl<'a, T: ComponentQueryElement<'a>> ComponentQueryElement<'a> for Option<T> {}

impl<'a> QueryElement<'a> for Entity {
    type Static = EntityIdentity;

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
}

impl<'a, T: QueryElement<'a>> QueryData<'a> for T {
    type Static = T::Static;

    fn projections() -> impl IntoIterator<Item = Projection> {
        [T::projection()]
    }

    #[inline(always)]
    unsafe fn fetch(row: &mut RowFetch<'_>) -> Option<Self::Item> {
        unsafe { T::fetch(row) }
    }
}

impl<'a, C: ?Sized + Component> ReadQueryData<'a> for &'a C {}
impl<'a, T: ComponentQueryElement<'a> + ReadQueryData<'a>> ReadQueryData<'a> for Option<T> {}
impl<'a> ReadQueryData<'a> for Entity {}

macro_rules! impl_tuple_query_data {
    ($($ty:ident),+) => {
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

            fn projections() -> impl IntoIterator<Item = Projection> {
                [$(<$ty as QueryElement<'a>>::projection()),+]
            }

            #[inline(always)]
            unsafe fn fetch(row: &mut RowFetch<'_>) -> Option<Self::Item> {
                unsafe { Some(($(<$ty as QueryElement<'a>>::fetch(row)?,)+)) }
            }
        }

        impl<'a, $($ty),+> ReadQueryData<'a> for ($($ty,)+)
        where
            $($ty: QueryElement<'a> + ReadQueryData<'a> + 'a),+
        {
        }
    };
}

impl_tuple_query_data!(A);
impl_tuple_query_data!(A, B);
impl_tuple_query_data!(A, B, C);
impl_tuple_query_data!(A, B, C, D);
impl_tuple_query_data!(A, B, C, D, E);
impl_tuple_query_data!(A, B, C, D, E, F);
impl_tuple_query_data!(A, B, C, D, E, F, G);
impl_tuple_query_data!(A, B, C, D, E, F, G, H);
impl_tuple_query_data!(A, B, C, D, E, F, G, H, I);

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
        let plan = super::planner::query_plan::<Data, Filters>(scene, id, &mut diagnostics);
        Query::from_plan(scene, &plan, diagnostics)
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
        let plan = super::planner::query_plan::<Data, Filters>(scene, id, &mut diagnostics);
        Query::from_plan_mut(scene, &plan, diagnostics)
    }
}
