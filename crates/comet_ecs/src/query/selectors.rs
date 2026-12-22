use super::binding::MutableBinding;
use super::planner::PlannedColumn;
use super::query_data::{ComponentQueryElement, Projection, QueryElement, ReadQueryData};
use super::*;
use crate::archetypes::Archetype;
use crate::query_target_registry::QueryTargetRegistry;
use std::slice::Iter;

#[derive(Clone, Copy)]
pub(crate) enum Selector {
    Range { start: usize, end: usize },
    Last,
}

impl Selector {
    pub(super) fn needs_length(self) -> bool {
        matches!(self, Self::Last)
    }

    pub(super) fn window(ranges: &[Self], len: usize) -> std::ops::Range<usize> {
        let (start, end) = ranges
            .iter()
            .fold((0, len), |(start, end), range| range.clip(start, end));
        start..end
    }

    pub(crate) fn clip(self, start: usize, end: usize) -> (usize, usize) {
        let len = end.saturating_sub(start);
        match self {
            Self::Range {
                start: from,
                end: to,
            } => {
                let selected_start = start + from.min(len);
                let selected_end = start + to.min(len);
                (selected_start, selected_end.max(selected_start))
            }
            Self::Last => (start + len.saturating_sub(1), start + len),
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Selectors {
    pub(super) entities: Vec<Selector>,
    pub(super) results: Vec<Selector>,
}

impl Selectors {
    pub(super) fn is_empty(&self) -> bool {
        self.entities.is_empty() && self.results.is_empty()
    }
}

pub struct Range<T, const START: usize, const END: usize>(PhantomData<T>);
pub struct Last<T>(PhantomData<T>);

pub type Skip<T, const COUNT: usize> = Range<T, COUNT, { usize::MAX }>;
pub type Take<T, const COUNT: usize> = Range<T, 0, COUNT>;
pub type First<T> = Range<T, 0, 1>;

impl<T: QueryShape, const START: usize, const END: usize> QueryShape for Range<T, START, END> {
    type Rebind<'w> = Range<T::Rebind<'w>, START, END>;
}

impl<T: QueryShape> QueryShape for Last<T> {
    type Rebind<'w> = Last<T::Rebind<'w>>;
}

impl<'a, T: QueryItem<'a>, const START: usize, const END: usize> QueryItem<'a>
    for Range<T, START, END>
{
    type Item = T::Item;
    type Bound = T::Bound;
}

impl<'a, T: QueryItem<'a>> QueryItem<'a> for Last<T> {
    type Item = T::Item;
    type Bound = T::Bound;
}

impl<'a, T, const START: usize, const END: usize> QueryElement<'a> for Range<T, START, END>
where
    T: QueryElement<'a>,
{
    const WRITES: bool = <T as QueryElement<'a>>::WRITES;
    const WIDE_FETCH: bool = T::WIDE_FETCH;

    fn projection() -> Projection {
        let mut projection = T::projection();
        projection.ranges.push(Selector::Range {
            start: START,
            end: END,
        });
        projection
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
    unsafe fn bind_cursor<const DIRECT: bool>(
        archetype: &Archetype,
        columns: &mut Iter<'_, Option<PlannedColumn>>,
        amounts: &mut Iter<'_, usize>,
        registry: &QueryTargetRegistry,
    ) -> Option<Self::Bound> {
        unsafe { T::bind_cursor::<DIRECT>(archetype, columns, amounts, registry) }
    }

    #[inline(always)]
    unsafe fn bind_cursor_mut(
        binding: &MutableBinding,
        columns: &mut Iter<'_, Option<PlannedColumn>>,
        amounts: &mut Iter<'_, usize>,
        tick: Tick,
    ) -> Self::Bound {
        unsafe { T::bind_cursor_mut(binding, columns, amounts, tick) }
    }

    #[inline(always)]
    unsafe fn fetch_cursor<const DIRECT: bool>(bound: &Self::Bound, row: usize) -> Self::Item {
        unsafe { T::fetch_cursor::<DIRECT>(bound, row) }
    }

    #[inline(always)]
    unsafe fn fetch_in_chunk(bound: &Self::Bound, row: usize) -> Self::Item {
        unsafe { T::fetch_in_chunk(bound, row) }
    }
}

impl<'a, T, const START: usize, const END: usize> ReadQueryData<'a> for Range<T, START, END> where
    T: QueryElement<'a> + ReadQueryData<'a>
{
}

impl<'a, T, const START: usize, const END: usize> ComponentQueryElement<'a> for Range<T, START, END> where
    T: ComponentQueryElement<'a>
{
}

impl<'a, T: QueryElement<'a>> QueryElement<'a> for Last<T> {
    const WRITES: bool = <T as QueryElement<'a>>::WRITES;
    const WIDE_FETCH: bool = T::WIDE_FETCH;

    fn projection() -> Projection {
        let mut projection = T::projection();
        projection.ranges.push(Selector::Last);
        projection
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
    unsafe fn bind_cursor<const DIRECT: bool>(
        archetype: &Archetype,
        columns: &mut Iter<'_, Option<PlannedColumn>>,
        amounts: &mut Iter<'_, usize>,
        registry: &QueryTargetRegistry,
    ) -> Option<Self::Bound> {
        unsafe { T::bind_cursor::<DIRECT>(archetype, columns, amounts, registry) }
    }

    #[inline(always)]
    unsafe fn bind_cursor_mut(
        binding: &MutableBinding,
        columns: &mut Iter<'_, Option<PlannedColumn>>,
        amounts: &mut Iter<'_, usize>,
        tick: Tick,
    ) -> Self::Bound {
        unsafe { T::bind_cursor_mut(binding, columns, amounts, tick) }
    }

    #[inline(always)]
    unsafe fn fetch_cursor<const DIRECT: bool>(bound: &Self::Bound, row: usize) -> Self::Item {
        unsafe { T::fetch_cursor::<DIRECT>(bound, row) }
    }

    #[inline(always)]
    unsafe fn fetch_in_chunk(bound: &Self::Bound, row: usize) -> Self::Item {
        unsafe { T::fetch_in_chunk(bound, row) }
    }
}

impl<'a, T: QueryElement<'a> + ReadQueryData<'a>> ReadQueryData<'a> for Last<T> {}
impl<'a, T: ComponentQueryElement<'a>> ComponentQueryElement<'a> for Last<T> {}
