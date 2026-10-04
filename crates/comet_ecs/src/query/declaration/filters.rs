use super::{DeclaredStructuralFilter, QueryDeclaration};
use crate::query::{Added, Changed, Count, CountOf, Modified, Not, Or, Spawned};
use crate::{Component, Scene};
use std::any::TypeId;

pub(crate) trait QueryFilterDeclaration: 'static {
    fn declare(scene: &Scene, declaration: &mut QueryDeclaration);
}

impl QueryFilterDeclaration for () {
    fn declare(_scene: &Scene, _declaration: &mut QueryDeclaration) {}
}

impl<C: ?Sized + Component, const MIN: usize, const MAX: usize> QueryFilterDeclaration
    for Count<C, MIN, MAX>
{
    fn declare(scene: &Scene, declaration: &mut QueryDeclaration) {
        let type_id = TypeId::of::<C>();
        declaration.mark_filter_target(scene, type_id);
        if MIN == 1 && MAX == usize::MAX {
            declaration.push_structural_filter(DeclaredStructuralFilter::With(type_id));
        } else if MIN == 0 && MAX == 0 {
            declaration.push_structural_filter(DeclaredStructuralFilter::Without(type_id));
        } else {
            declaration.mark_cardinality();
        }
    }
}

trait FilterComponentTupleDeclaration {
    fn declare(scene: &Scene, declaration: &mut QueryDeclaration);
}

impl FilterComponentTupleDeclaration for () {
    fn declare(_scene: &Scene, _declaration: &mut QueryDeclaration) {}
}

macro_rules! impl_filter_component_tuple_declaration {
    ($($ty:ident),+) => {
        impl<$($ty: Component),+> FilterComponentTupleDeclaration for ($($ty,)+) {
            fn declare(scene: &Scene, declaration: &mut QueryDeclaration) {
                $(declaration.mark_filter_target(scene, TypeId::of::<$ty>());)+
            }
        }
    };
}

impl_filter_component_tuple_declaration!(A);
impl_filter_component_tuple_declaration!(A, B);
impl_filter_component_tuple_declaration!(A, B, C);
impl_filter_component_tuple_declaration!(A, B, C, D);
impl_filter_component_tuple_declaration!(A, B, C, D, E);
impl_filter_component_tuple_declaration!(A, B, C, D, E, F);
impl_filter_component_tuple_declaration!(A, B, C, D, E, F, G);
impl_filter_component_tuple_declaration!(A, B, C, D, E, F, G, H);

impl<Components: FilterComponentTupleDeclaration + 'static, const MIN: usize, const MAX: usize>
    QueryFilterDeclaration for CountOf<Components, MIN, MAX>
{
    fn declare(scene: &Scene, declaration: &mut QueryDeclaration) {
        Components::declare(scene, declaration);
        declaration.mark_cardinality();
    }
}

macro_rules! impl_temporal_count_declaration {
    ($condition:ident, $method:ident) => {
        impl<C: ?Sized + Component, const MIN: usize, const MAX: usize> QueryFilterDeclaration
            for Count<C, MIN, MAX, $condition<C>>
        {
            fn declare(scene: &Scene, declaration: &mut QueryDeclaration) {
                declaration.mark_filter_target(scene, TypeId::of::<C>());
                declaration.mark_cardinality();
                declaration.$method();
            }
        }

        impl<
                Components: FilterComponentTupleDeclaration + 'static,
                const MIN: usize,
                const MAX: usize,
            > QueryFilterDeclaration for CountOf<Components, MIN, MAX, $condition<Components>>
        {
            fn declare(scene: &Scene, declaration: &mut QueryDeclaration) {
                Components::declare(scene, declaration);
                declaration.mark_cardinality();
                declaration.$method();
            }
        }
    };
}

impl_temporal_count_declaration!(Added, mark_temporal);
impl_temporal_count_declaration!(Changed, mark_temporal);
impl_temporal_count_declaration!(Modified, mark_temporal);

macro_rules! impl_temporal_filter_declaration {
    ($filter:ident) => {
        impl<C: ?Sized + Component> QueryFilterDeclaration for $filter<C> {
            fn declare(scene: &Scene, declaration: &mut QueryDeclaration) {
                declaration.mark_filter_target(scene, TypeId::of::<C>());
                declaration.mark_temporal();
            }
        }
    };
}

impl_temporal_filter_declaration!(Added);
impl_temporal_filter_declaration!(Changed);
impl_temporal_filter_declaration!(Modified);

impl QueryFilterDeclaration for Spawned {
    fn declare(_scene: &Scene, declaration: &mut QueryDeclaration) {
        declaration.mark_lifecycle();
    }
}

impl<Filters: QueryFilterDeclaration> QueryFilterDeclaration for Or<Filters> {
    fn declare(scene: &Scene, declaration: &mut QueryDeclaration) {
        declaration.mark_boolean();
        Filters::declare(scene, declaration);
    }
}

impl<Filter: QueryFilterDeclaration> QueryFilterDeclaration for Not<Filter> {
    fn declare(scene: &Scene, declaration: &mut QueryDeclaration) {
        declaration.mark_boolean();
        Filter::declare(scene, declaration);
    }
}

macro_rules! impl_filter_tuple_declaration {
    ($($filter:ident),+) => {
        impl<$($filter: QueryFilterDeclaration),+> QueryFilterDeclaration for ($($filter,)+) {
            fn declare(scene: &Scene, declaration: &mut QueryDeclaration) {
                $($filter::declare(scene, declaration);)+
            }
        }
    };
}

impl_filter_tuple_declaration!(A);
impl_filter_tuple_declaration!(A, B);
impl_filter_tuple_declaration!(A, B, C);
impl_filter_tuple_declaration!(A, B, C, D);
impl_filter_tuple_declaration!(A, B, C, D, E);
impl_filter_tuple_declaration!(A, B, C, D, E, F);
impl_filter_tuple_declaration!(A, B, C, D, E, F, G);
impl_filter_tuple_declaration!(A, B, C, D, E, F, G, H);
