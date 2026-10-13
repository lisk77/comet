use crate::component::QueryTarget;
use crate::query::{
    ConcreteQuerySpec, QueryId, ResolvedQueryFilter, MAX_QUERY_COMPONENTS, MAX_QUERY_PROJECTIONS,
};
use crate::structural_id::{ArchetypeId, ColumnId};
use std::any::TypeId;
use std::collections::HashMap;
use std::sync::Arc;

const CONCRETE_QUERY_CACHE_CAPACITY: usize = 128;
const TRAIT_PRODUCT_CACHE_CAPACITY: usize = 128;
const TRAIT_PRODUCT_CACHE_MAX_COMBINATIONS: usize = 64;

#[derive(Clone, PartialEq, Eq, Hash)]
struct SinglePlanKey {
    component: TypeId,
    with_components: Vec<TypeId>,
    without_components: Vec<TypeId>,
    with_any_components: Vec<TypeId>,
    without_any_components: Vec<TypeId>,
}

pub(crate) type TraitProductEntry = (ArchetypeId, [Option<QueryTarget>; MAX_QUERY_COMPONENTS]);

#[derive(Clone)]
pub(crate) struct QueryPlanEntry {
    pub(crate) archetype: ArchetypeId,
    pub(crate) columns: [Option<ColumnId>; MAX_QUERY_COMPONENTS],
    pub(crate) amounts: [usize; MAX_QUERY_PROJECTIONS],
    pub(crate) filter: Option<Arc<ResolvedQueryFilter>>,
}

#[derive(Clone)]
pub(crate) struct CachedConcreteQuery {
    pub(crate) spec: ConcreteQuerySpec,
    pub(crate) plan: Arc<[QueryPlanEntry]>,
    pub(crate) capabilities: u16,
    pub(crate) predicate_scope: u8,
    pub(crate) structural_filters: usize,
    pub(crate) component_registry_generation: usize,
    pub(crate) archetype_generation: usize,
    pub(crate) archetype_rebuild_generation: usize,
    pub(crate) archetype_count: usize,
}

struct ConcreteCacheEntry {
    state: CachedConcreteQuery,
    last_used: u64,
}

struct TraitProductCacheEntry {
    product: Arc<[TraitProductEntry]>,
    last_used: u64,
}

#[derive(Default)]
pub(crate) struct QueryPlanCache {
    legacy_version: (usize, usize),
    single: HashMap<SinglePlanKey, Vec<(ArchetypeId, ColumnId)>>,
    trait_candidates: HashMap<(ArchetypeId, TypeId), Arc<[QueryTarget]>>,
    trait_products: HashMap<QueryId, TraitProductCacheEntry>,
    concrete: HashMap<QueryId, ConcreteCacheEntry>,
    usage: u64,
}

impl QueryPlanCache {
    pub(crate) fn sync_version(&mut self, version: (usize, usize)) {
        if self.legacy_version != version {
            self.legacy_version = version;
            self.single.clear();
            self.trait_candidates.clear();
            self.trait_products.clear();
        }
    }

    pub(crate) fn get_single_cloned(
        &self,
        component: TypeId,
        with_components: &[TypeId],
        without_components: &[TypeId],
        with_any_components: &[TypeId],
        without_any_components: &[TypeId],
    ) -> Option<Vec<(ArchetypeId, ColumnId)>> {
        self.single
            .get(&SinglePlanKey {
                component,
                with_components: with_components.to_vec(),
                without_components: without_components.to_vec(),
                with_any_components: with_any_components.to_vec(),
                without_any_components: without_any_components.to_vec(),
            })
            .cloned()
    }

    pub(crate) fn trait_candidates(
        &self,
        archetype: ArchetypeId,
        target: TypeId,
    ) -> Option<Arc<[QueryTarget]>> {
        self.trait_candidates.get(&(archetype, target)).cloned()
    }

    pub(crate) fn insert_trait_candidates(
        &mut self,
        archetype: ArchetypeId,
        target: TypeId,
        candidates: Arc<[QueryTarget]>,
    ) {
        self.trait_candidates
            .insert((archetype, target), candidates);
    }

    pub(crate) fn trait_product(&mut self, query_id: QueryId) -> Option<Arc<[TraitProductEntry]>> {
        self.usage = self.usage.wrapping_add(1);
        let entry = self.trait_products.get_mut(&query_id)?;
        entry.last_used = self.usage;
        Some(entry.product.clone())
    }

    pub(crate) fn insert_trait_product(
        &mut self,
        query_id: QueryId,
        product: Arc<[TraitProductEntry]>,
    ) {
        if product.len() > TRAIT_PRODUCT_CACHE_MAX_COMBINATIONS {
            return;
        }
        self.usage = self.usage.wrapping_add(1);
        if !self.trait_products.contains_key(&query_id)
            && self.trait_products.len() >= TRAIT_PRODUCT_CACHE_CAPACITY
        {
            if let Some((&oldest, _)) = self
                .trait_products
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
            {
                self.trait_products.remove(&oldest);
            }
        }
        self.trait_products.insert(
            query_id,
            TraitProductCacheEntry {
                product,
                last_used: self.usage,
            },
        );
    }

    pub(crate) fn insert_single(
        &mut self,
        component: TypeId,
        with_components: &[TypeId],
        without_components: &[TypeId],
        with_any_components: &[TypeId],
        without_any_components: &[TypeId],
        matches: Vec<(ArchetypeId, ColumnId)>,
    ) {
        self.single.insert(
            SinglePlanKey {
                component,
                with_components: with_components.to_vec(),
                without_components: without_components.to_vec(),
                with_any_components: with_any_components.to_vec(),
                without_any_components: without_any_components.to_vec(),
            },
            matches,
        );
    }

    pub(crate) fn concrete(&mut self, query_id: QueryId) -> Option<CachedConcreteQuery> {
        self.usage = self.usage.wrapping_add(1);
        let entry = self.concrete.get_mut(&query_id)?;
        entry.last_used = self.usage;
        Some(entry.state.clone())
    }

    pub(crate) fn insert_concrete(
        &mut self,
        query_id: QueryId,
        state: CachedConcreteQuery,
    ) -> bool {
        self.usage = self.usage.wrapping_add(1);
        let mut evicted = false;
        if !self.concrete.contains_key(&query_id)
            && self.concrete.len() >= CONCRETE_QUERY_CACHE_CAPACITY
        {
            if let Some((&oldest, _)) = self
                .concrete
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
            {
                self.concrete.remove(&oldest);
                evicted = true;
            }
        }
        self.concrete.insert(
            query_id,
            ConcreteCacheEntry {
                state,
                last_used: self.usage,
            },
        );
        evicted
    }

    pub(crate) fn remove_concrete(&mut self, query_id: QueryId) {
        self.concrete.remove(&query_id);
    }
}
