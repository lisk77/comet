use super::*;

mod expression;

pub(crate) use expression::{QueryFilterExpr, ResolvedQueryFilter, TemporalFilterKind};

pub struct QueryParam<Data, Filters = ()>(PhantomData<(Data, Filters)>);

pub struct Count<C: ?Sized + Component, const MIN: usize, const MAX: usize, Condition = ()>(
    PhantomData<C>,
    PhantomData<Condition>,
);
pub struct CountOf<Components, const MIN: usize, const MAX: usize, Condition = ()>(
    PhantomData<Components>,
    PhantomData<Condition>,
);
pub struct Added<C: ?Sized>(PhantomData<C>);
pub struct Changed<C: ?Sized>(PhantomData<C>);
pub struct Modified<C: ?Sized>(PhantomData<C>);
pub struct Spawned;
pub struct Or<Filters>(PhantomData<Filters>);
pub struct Not<Filter>(PhantomData<Filter>);

#[doc(hidden)]
pub trait FilterTuple {
    type With;
    type Added;
    type Changed;
    type Modified;
}

pub(crate) trait FilterTupleInfo: 'static {
    fn type_ids() -> Vec<TypeId>;
}

impl FilterTuple for () {
    type With = ();
    type Added = ();
    type Changed = ();
    type Modified = ();
}

impl FilterTupleInfo for () {
    fn type_ids() -> Vec<TypeId> {
        Vec::new()
    }
}

macro_rules! impl_filter_tuple {
    ($($name:ident),+) => {
        impl<$($name: Component),+> FilterTuple for ($($name,)+) {
            type With = ($(With<$name>,)+);
            type Added = ($(Added<$name>,)+);
            type Changed = ($(Changed<$name>,)+);
            type Modified = ($(Modified<$name>,)+);
        }

        impl<$($name: Component),+> FilterTupleInfo for ($($name,)+) {
            fn type_ids() -> Vec<TypeId> {
                vec![$(TypeId::of::<$name>()),+]
            }
        }
    };
}

impl_filter_tuple!(A);
impl_filter_tuple!(A, B);
impl_filter_tuple!(A, B, C);
impl_filter_tuple!(A, B, C, D);
impl_filter_tuple!(A, B, C, D, E);
impl_filter_tuple!(A, B, C, D, E, F);
impl_filter_tuple!(A, B, C, D, E, F, G);
impl_filter_tuple!(A, B, C, D, E, F, G, H);

pub type Exactly<C, const COUNT: usize> = Count<C, COUNT, COUNT>;
pub type AtLeast<C, const COUNT: usize> = Count<C, COUNT, { usize::MAX }>;
pub type AtMost<C, const COUNT: usize> = Count<C, 0, COUNT>;

pub type ExactlyOf<Components, const COUNT: usize> = CountOf<Components, COUNT, COUNT>;
pub type AtLeastOf<Components, const COUNT: usize> = CountOf<Components, COUNT, { usize::MAX }>;
pub type AtMostOf<Components, const COUNT: usize> = CountOf<Components, 0, COUNT>;
pub type With<C> = AtLeast<C, 1>;
pub type Without<C> = Exactly<C, 0>;
pub type WithAll<Cs> = <Cs as FilterTuple>::With;
pub type WithAny<Cs> = Or<<Cs as FilterTuple>::With>;
pub type WithoutAll<Cs> = Not<<Cs as FilterTuple>::With>;
pub type WithoutAny<Cs> = Not<Or<<Cs as FilterTuple>::With>>;
pub type AddedAll<Cs> = <Cs as FilterTuple>::Added;
pub type AddedAny<Cs> = Or<<Cs as FilterTuple>::Added>;
pub type ChangedAll<Cs> = <Cs as FilterTuple>::Changed;
pub type ChangedAny<Cs> = Or<<Cs as FilterTuple>::Changed>;
pub type ModifiedAll<Cs> = <Cs as FilterTuple>::Modified;
pub type ModifiedAny<Cs> = Or<<Cs as FilterTuple>::Modified>;
pub type AddedExactly<C, const COUNT: usize> = Count<C, COUNT, COUNT, Added<C>>;
pub type AddedAtLeast<C, const COUNT: usize> = Count<C, COUNT, { usize::MAX }, Added<C>>;
pub type AddedAtMost<C, const COUNT: usize> = Count<C, 0, COUNT, Added<C>>;
pub type AddedExactlyOf<Components, const COUNT: usize> =
    CountOf<Components, COUNT, COUNT, Added<Components>>;
pub type AddedAtLeastOf<Components, const COUNT: usize> =
    CountOf<Components, COUNT, { usize::MAX }, Added<Components>>;
pub type AddedAtMostOf<Components, const COUNT: usize> =
    CountOf<Components, 0, COUNT, Added<Components>>;
pub type ChangedExactly<C, const COUNT: usize> = Count<C, COUNT, COUNT, Changed<C>>;
pub type ChangedAtLeast<C, const COUNT: usize> = Count<C, COUNT, { usize::MAX }, Changed<C>>;
pub type ChangedAtMost<C, const COUNT: usize> = Count<C, 0, COUNT, Changed<C>>;
pub type ChangedExactlyOf<Components, const COUNT: usize> =
    CountOf<Components, COUNT, COUNT, Changed<Components>>;
pub type ChangedAtLeastOf<Components, const COUNT: usize> =
    CountOf<Components, COUNT, { usize::MAX }, Changed<Components>>;
pub type ChangedAtMostOf<Components, const COUNT: usize> =
    CountOf<Components, 0, COUNT, Changed<Components>>;
pub type ModifiedExactly<C, const COUNT: usize> = Count<C, COUNT, COUNT, Modified<C>>;
pub type ModifiedAtLeast<C, const COUNT: usize> = Count<C, COUNT, { usize::MAX }, Modified<C>>;
pub type ModifiedAtMost<C, const COUNT: usize> = Count<C, 0, COUNT, Modified<C>>;
pub type ModifiedExactlyOf<Components, const COUNT: usize> =
    CountOf<Components, COUNT, COUNT, Modified<Components>>;
pub type ModifiedAtLeastOf<Components, const COUNT: usize> =
    CountOf<Components, COUNT, { usize::MAX }, Modified<Components>>;
pub type ModifiedAtMostOf<Components, const COUNT: usize> =
    CountOf<Components, 0, COUNT, Modified<Components>>;

pub(crate) trait QueryFilterSet: 'static {
    fn expression() -> QueryFilterExpr;
}

impl QueryFilterSet for () {
    fn expression() -> QueryFilterExpr {
        QueryFilterExpr::True
    }
}

trait CountCondition<T: ?Sized>: 'static {
    const KIND: Option<TemporalFilterKind>;
}

impl<T: ?Sized> CountCondition<T> for () {
    const KIND: Option<TemporalFilterKind> = None;
}

macro_rules! impl_temporal_filter {
    ($name:ident) => {
        impl<T: ?Sized + 'static> CountCondition<T> for $name<T> {
            const KIND: Option<TemporalFilterKind> = Some(TemporalFilterKind::$name);
        }

        impl<C: ?Sized + Component> QueryFilterSet for $name<C> {
            fn expression() -> QueryFilterExpr {
                QueryFilterExpr::Change(TypeId::of::<C>(), TemporalFilterKind::$name)
            }
        }
    };
}

impl_temporal_filter!(Added);
impl_temporal_filter!(Changed);
impl_temporal_filter!(Modified);

impl<C: ?Sized + Component, Condition: CountCondition<C>, const MIN: usize, const MAX: usize>
    QueryFilterSet for Count<C, MIN, MAX, Condition>
{
    fn expression() -> QueryFilterExpr {
        QueryFilterExpr::count(vec![TypeId::of::<C>()], MIN, MAX, Condition::KIND)
    }
}

impl<
        Components: FilterTupleInfo,
        Condition: CountCondition<Components>,
        const MIN: usize,
        const MAX: usize,
    > QueryFilterSet for CountOf<Components, MIN, MAX, Condition>
{
    fn expression() -> QueryFilterExpr {
        QueryFilterExpr::count(Components::type_ids(), MIN, MAX, Condition::KIND)
    }
}

impl QueryFilterSet for Spawned {
    fn expression() -> QueryFilterExpr {
        QueryFilterExpr::Spawned
    }
}

impl<Filters: QueryFilterList> QueryFilterSet for Or<Filters> {
    fn expression() -> QueryFilterExpr {
        QueryFilterExpr::or(Filters::expressions())
    }
}

impl<Filter: QueryFilterSet> QueryFilterSet for Not<Filter> {
    fn expression() -> QueryFilterExpr {
        QueryFilterExpr::not(Filter::expression())
    }
}

pub(crate) trait QueryFilterList: 'static {
    fn expressions() -> Vec<QueryFilterExpr>;
}

impl QueryFilterList for () {
    fn expressions() -> Vec<QueryFilterExpr> {
        Vec::new()
    }
}

macro_rules! impl_query_filter_set_tuple {
    ($($name:ident),+) => {
        impl<$($name: QueryFilterSet),+> QueryFilterList for ($($name,)+) {
            fn expressions() -> Vec<QueryFilterExpr> {
                vec![$($name::expression()),+]
            }
        }

        impl<$($name: QueryFilterSet),+> QueryFilterSet for ($($name,)+) {
            fn expression() -> QueryFilterExpr {
                QueryFilterExpr::and(<Self as QueryFilterList>::expressions())
            }
        }
    };
}

impl_query_filter_set_tuple!(A);
impl_query_filter_set_tuple!(A, B);
impl_query_filter_set_tuple!(A, B, C);
impl_query_filter_set_tuple!(A, B, C, D);
impl_query_filter_set_tuple!(A, B, C, D, E);
impl_query_filter_set_tuple!(A, B, C, D, E, F);
impl_query_filter_set_tuple!(A, B, C, D, E, F, G);
impl_query_filter_set_tuple!(A, B, C, D, E, F, G, H);
