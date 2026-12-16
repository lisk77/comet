use super::declaration::data::AmountIdentity;
use super::query_data::{Projection, ProjectionKind, QueryElement, ReadQueryData};
use super::*;

pub struct Amount<T>(PhantomData<T>);

impl<'a, C: ?Sized + Component> QueryItem<'a> for Amount<&'a C> {
    type Item = usize;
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
}

impl<'a, C: ?Sized + Component> ReadQueryData<'a> for Amount<&'a C> {}
