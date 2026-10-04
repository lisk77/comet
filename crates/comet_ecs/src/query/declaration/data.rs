use super::QueryDeclaration;
use crate::query::{Amount, Last, QueryElement, Range};
use crate::{Component, Entity, Scene};
use std::any::TypeId;
use std::marker::PhantomData;

pub(crate) struct ReadIdentity<C: ?Sized>(PhantomData<*const C>);
pub(crate) struct WriteIdentity<C: ?Sized>(PhantomData<*const C>);
pub(crate) struct EntityIdentity;
pub(crate) struct OptionalIdentity<I>(PhantomData<I>);
pub(crate) struct AmountIdentity<C: ?Sized>(PhantomData<*const C>);
pub(crate) struct RangeIdentity<I, const START: usize, const END: usize>(PhantomData<I>);
pub(crate) struct LastIdentity<I>(PhantomData<I>);

pub(crate) trait QueryDataDeclaration<'a> {
    type Identity: 'static;

    fn declare(scene: &Scene, declaration: &mut QueryDeclaration);
}

impl<'a, C: ?Sized + Component> QueryDataDeclaration<'a> for &'a C {
    type Identity = ReadIdentity<C>;

    fn declare(scene: &Scene, declaration: &mut QueryDeclaration) {
        declaration.push_component(scene, TypeId::of::<C>(), false);
    }
}

impl<'a, C: ?Sized + Component> QueryDataDeclaration<'a> for &'a mut C {
    type Identity = WriteIdentity<C>;

    fn declare(scene: &Scene, declaration: &mut QueryDeclaration) {
        declaration.push_component(scene, TypeId::of::<C>(), true);
    }
}

impl<'a, C: ?Sized + Component> QueryDataDeclaration<'a> for Amount<&'a C> {
    type Identity = AmountIdentity<C>;

    fn declare(scene: &Scene, declaration: &mut QueryDeclaration) {
        declaration.push_amount(scene, TypeId::of::<C>());
    }
}

impl<'a> QueryDataDeclaration<'a> for Entity {
    type Identity = EntityIdentity;

    fn declare(_scene: &Scene, declaration: &mut QueryDeclaration) {
        declaration.push_entity();
    }
}

impl<'a, T> QueryDataDeclaration<'a> for Option<T>
where
    T: QueryDataDeclaration<'a>,
    Option<T>: QueryElement<'a>,
{
    type Identity = OptionalIdentity<T::Identity>;

    fn declare(scene: &Scene, declaration: &mut QueryDeclaration) {
        T::declare(scene, declaration);
        declaration.make_last_optional();
    }
}

impl<'a, T, const START: usize, const END: usize> QueryDataDeclaration<'a> for Range<T, START, END>
where
    T: QueryDataDeclaration<'a>,
    Range<T, START, END>: QueryElement<'a>,
{
    type Identity = RangeIdentity<T::Identity, START, END>;

    fn declare(scene: &Scene, declaration: &mut QueryDeclaration) {
        T::declare(scene, declaration);
        declaration.select_last();
    }
}

impl<'a, T> QueryDataDeclaration<'a> for Last<T>
where
    T: QueryDataDeclaration<'a>,
    Last<T>: QueryElement<'a>,
{
    type Identity = LastIdentity<T::Identity>;

    fn declare(scene: &Scene, declaration: &mut QueryDeclaration) {
        T::declare(scene, declaration);
        declaration.select_last();
    }
}

macro_rules! impl_tuple_query_declaration {
    ($($ty:ident),+) => {
        impl<'a, $($ty),+> QueryDataDeclaration<'a> for ($($ty,)+)
        where
            $($ty: QueryDataDeclaration<'a>),+
        {
            type Identity = ($($ty::Identity,)+);

            fn declare(scene: &Scene, declaration: &mut QueryDeclaration) {
                $($ty::declare(scene, declaration);)+
            }
        }
    };
}

impl_tuple_query_declaration!(A);
impl_tuple_query_declaration!(A, B);
impl_tuple_query_declaration!(A, B, C);
impl_tuple_query_declaration!(A, B, C, D);
impl_tuple_query_declaration!(A, B, C, D, E);
impl_tuple_query_declaration!(A, B, C, D, E, F);
impl_tuple_query_declaration!(A, B, C, D, E, F, G);
impl_tuple_query_declaration!(A, B, C, D, E, F, G, H);
impl_tuple_query_declaration!(A, B, C, D, E, F, G, H, I);
