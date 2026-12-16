use std::marker::PhantomData;

pub(crate) struct ReadIdentity<C: ?Sized>(PhantomData<*const C>);
pub(crate) struct WriteIdentity<C: ?Sized>(PhantomData<*const C>);
pub(crate) struct EntityIdentity;
pub(crate) struct OptionalIdentity<I>(PhantomData<I>);
pub(crate) struct AmountIdentity<C: ?Sized>(PhantomData<*const C>);
pub(crate) struct RangeIdentity<I, const START: usize, const END: usize>(PhantomData<I>);
pub(crate) struct LastIdentity<I>(PhantomData<I>);
