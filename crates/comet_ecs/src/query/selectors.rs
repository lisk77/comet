use super::*;

#[derive(Clone, Copy)]
enum QueryRangeBound {
    Index(usize),
    End,
    FromEnd(usize),
}

impl QueryRangeBound {
    fn resolve(self, len: usize) -> usize {
        match self {
            Self::Index(index) => index.min(len),
            Self::End => len,
            Self::FromEnd(offset) => len.saturating_sub(offset),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct QueryRange {
    start: QueryRangeBound,
    end: QueryRangeBound,
}

impl QueryRange {
    fn fixed(start: usize, end: usize) -> Self {
        Self {
            start: QueryRangeBound::Index(start),
            end: QueryRangeBound::Index(end),
        }
    }

    fn last() -> Self {
        Self {
            start: QueryRangeBound::FromEnd(1),
            end: QueryRangeBound::End,
        }
    }

    pub(crate) fn select<T>(self, values: Vec<T>) -> Vec<T> {
        let len = values.len();
        let start = self.start.resolve(len);
        let end = self.end.resolve(len);
        values
            .into_iter()
            .skip(start)
            .take(end.saturating_sub(start))
            .collect()
    }

    pub(crate) fn clip(self, start: usize, end: usize) -> (usize, usize) {
        let len = end.saturating_sub(start);
        let selected_start = start + self.start.resolve(len);
        let selected_end = start + self.end.resolve(len);
        (selected_start, selected_end.max(selected_start))
    }
}

pub struct Range<T, const START: usize, const END: usize>(PhantomData<T>);
pub struct Last<T>(PhantomData<T>);

pub type Skip<T, const COUNT: usize> = Range<T, COUNT, { usize::MAX }>;
pub type Take<T, const COUNT: usize> = Range<T, 0, COUNT>;
pub type First<T> = Range<T, 0, 1>;

impl<'a, T: QueryItem<'a>, const START: usize, const END: usize> QueryItem<'a>
    for Range<T, START, END>
{
    type Item = T::Item;
}

impl<'a, T: QueryItem<'a>> QueryItem<'a> for Last<T> {
    type Item = T::Item;
}

fn append_range(info: QueryElementInfo, range: QueryRange) -> QueryElementInfo {
    match info {
        QueryElementInfo::Entity(mut ranges) => {
            ranges.push(range);
            QueryElementInfo::Entity(ranges)
        }
        QueryElementInfo::Component(mut component) => {
            component.ranges.push(range);
            QueryElementInfo::Component(component)
        }
        QueryElementInfo::Amount(mut amount) => {
            amount.ranges.push(range);
            QueryElementInfo::Amount(amount)
        }
    }
}

impl<'a, T, const START: usize, const END: usize> QueryElement<'a> for Range<T, START, END>
where
    T: QueryElement<'a>,
{
    fn info() -> QueryElementInfo {
        append_range(T::info(), QueryRange::fixed(START, END))
    }

    unsafe fn mark_changed(
        change_state: *mut HashMap<(u32, TypeId), ComponentChangeState>,
        component_event_tick: Tick,
        entity: Entity,
        columns: &[*mut comet_structs::Column; MAX_QUERY_COMPONENTS],
        component_types: &[Option<TypeId>; MAX_QUERY_COMPONENTS],
        component_slot: &mut usize,
    ) {
        unsafe {
            T::mark_changed(
                change_state,
                component_event_tick,
                entity,
                columns,
                component_types,
                component_slot,
            );
        }
    }

    unsafe fn fetch(
        entity: Entity,
        columns: &[*mut comet_structs::Column; MAX_QUERY_COMPONENTS],
        casters: &[Option<crate::QueryCaster>; MAX_QUERY_COMPONENTS],
        amounts: &[usize],
        row: usize,
        component_slot: &mut usize,
        amount_slot: &mut usize,
    ) -> Option<Self::Item> {
        unsafe {
            T::fetch(
                entity,
                columns,
                casters,
                amounts,
                row,
                component_slot,
                amount_slot,
            )
        }
    }
}

impl<'a, T, const START: usize, const END: usize> ReadQueryElement<'a> for Range<T, START, END> where
    T: ReadQueryElement<'a>
{
}

impl<'a, T> QueryElement<'a> for Last<T>
where
    T: QueryElement<'a>,
{
    fn info() -> QueryElementInfo {
        append_range(T::info(), QueryRange::last())
    }

    unsafe fn mark_changed(
        change_state: *mut HashMap<(u32, TypeId), ComponentChangeState>,
        component_event_tick: Tick,
        entity: Entity,
        columns: &[*mut comet_structs::Column; MAX_QUERY_COMPONENTS],
        component_types: &[Option<TypeId>; MAX_QUERY_COMPONENTS],
        component_slot: &mut usize,
    ) {
        unsafe {
            T::mark_changed(
                change_state,
                component_event_tick,
                entity,
                columns,
                component_types,
                component_slot,
            );
        }
    }

    unsafe fn fetch(
        entity: Entity,
        columns: &[*mut comet_structs::Column; MAX_QUERY_COMPONENTS],
        casters: &[Option<crate::QueryCaster>; MAX_QUERY_COMPONENTS],
        amounts: &[usize],
        row: usize,
        component_slot: &mut usize,
        amount_slot: &mut usize,
    ) -> Option<Self::Item> {
        unsafe {
            T::fetch(
                entity,
                columns,
                casters,
                amounts,
                row,
                component_slot,
                amount_slot,
            )
        }
    }
}

impl<'a, T> ReadQueryElement<'a> for Last<T> where T: ReadQueryElement<'a> {}

impl<'a, T, const START: usize, const END: usize> WriteFetch<'a> for Range<T, START, END>
where
    T: WriteFetch<'a>,
{
    type Target = T::Target;

    unsafe fn get(
        col: *mut comet_structs::Column,
        caster: Option<&crate::QueryCaster>,
        row: usize,
    ) -> Option<Self::Item> {
        unsafe { T::get(col, caster, row) }
    }

    fn writes() -> bool {
        T::writes()
    }

    fn required() -> bool {
        T::required()
    }

    fn ranges() -> Vec<QueryRange> {
        let mut ranges = T::ranges();
        ranges.push(QueryRange::fixed(START, END));
        ranges
    }
}

impl<'a, T, const START: usize, const END: usize> ReadFetch<'a> for Range<T, START, END> where
    T: ReadFetch<'a> + WriteFetch<'a>
{
}

impl<'a, T> WriteFetch<'a> for Last<T>
where
    T: WriteFetch<'a>,
{
    type Target = T::Target;

    unsafe fn get(
        col: *mut comet_structs::Column,
        caster: Option<&crate::QueryCaster>,
        row: usize,
    ) -> Option<Self::Item> {
        unsafe { T::get(col, caster, row) }
    }

    fn writes() -> bool {
        T::writes()
    }

    fn required() -> bool {
        T::required()
    }

    fn ranges() -> Vec<QueryRange> {
        let mut ranges = T::ranges();
        ranges.push(QueryRange::last());
        ranges
    }
}

impl<'a, T> ReadFetch<'a> for Last<T> where T: ReadFetch<'a> + WriteFetch<'a> {}
