use super::binding::MutableBinding;
use super::planner::PlannedColumn;
use super::query_data::{Projection, ProjectionKind, QueryElement, ReadQueryData};
use super::*;
use crate::archetypes::Archetype;
use crate::query_target_registry::QueryTargetRegistry;
use std::slice::Iter;

pub struct Amount<T>(PhantomData<T>);

impl<C: ?Sized + Component> QueryShape for Amount<&C> {
    type Rebind<'w> = Amount<&'w C>;
}

impl<'a, C: ?Sized + Component> QueryItem<'a> for Amount<&'a C> {
    type Item = usize;
    type Bound = usize;
}

impl<'a, C: ?Sized + Component> QueryElement<'a> for Amount<&'a C> {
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

    fn empty_cursor() -> Self::Bound {
        0
    }

    #[inline(always)]
    unsafe fn bind_cursor<const DIRECT: bool>(
        _: &Archetype,
        _: &mut Iter<'_, Option<PlannedColumn>>,
        amounts: &mut Iter<'_, usize>,
        _: &QueryTargetRegistry,
    ) -> Option<Self::Bound> {
        Some(*amounts.next().expect("query amount slot"))
    }

    #[inline(always)]
    unsafe fn bind_cursor_mut(
        _: &MutableBinding,
        _: &mut Iter<'_, Option<PlannedColumn>>,
        amounts: &mut Iter<'_, usize>,
        _: Tick,
    ) -> Self::Bound {
        *amounts.next().expect("query amount slot")
    }

    #[inline(always)]
    unsafe fn fetch_cursor<const DIRECT: bool>(bound: &Self::Bound, _: usize) -> Self::Item {
        *bound
    }
}

impl<'a, C: ?Sized + Component> ReadQueryData<'a> for Amount<&'a C> {}
