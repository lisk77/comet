use super::declaration::data::AmountIdentity;
use super::query_data::{BindColumns, Projection, ProjectionKind, QueryElement, ReadQueryData};
use super::*;

pub struct Amount<T>(PhantomData<T>);

impl<'a, C: ?Sized + Component> QueryItem<'a> for Amount<&'a C> {
    type Item = usize;
    type Bound = usize;
}

impl<'a, C: ?Sized + Component> QueryElement<'a> for Amount<&'a C> {
    type Static = AmountIdentity<C>;

    fn projection() -> Projection {
        Projection {
            kind: ProjectionKind::Amount {
                target: TypeId::of::<C>(),
            },
            ranges: Vec::new(),
        }
    }

    #[inline(always)]
    unsafe fn fetch(row: &mut RowFetch<'_>) -> Option<Self::Item> {
        row.amount()
    }

    #[inline(always)]
    unsafe fn bind<const DIRECT: bool>(slots: &mut RowFetch<'_>) -> Self::Bound {
        slots.amount().expect("query amount slot")
    }

    #[inline(always)]
    unsafe fn fetch_bound(bound: &Self::Bound, _: &mut QueryAccess, _: usize) -> Self::Item {
        *bound
    }
    #[inline(always)]
    unsafe fn bind_cursor<const DIRECT: bool>(slots: &mut BindColumns<'_>) -> Self::Bound {
        slots.amount().expect("query amount slot")
    }

    #[inline(always)]
    unsafe fn fetch_cursor(bound: &Self::Bound, _: usize) -> Self::Item {
        *bound
    }
}

impl<'a, C: ?Sized + Component> ReadQueryData<'a> for Amount<&'a C> {}
