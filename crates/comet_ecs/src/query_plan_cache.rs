use crate::query::{CachedPlan, QueryId};
use std::collections::HashMap;
use std::mem::size_of;

const DEFAULT_QUERY_CACHE_BUDGET: usize = 16 * 1024 * 1024;

struct CacheEntry {
    plan: CachedPlan,
    last_used: u64,
    bytes: usize,
}

pub(crate) struct QueryPlanCache {
    entries: HashMap<QueryId, CacheEntry>,
    usage: u64,
    budget: usize,
    retained: usize,
}

impl Default for QueryPlanCache {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            usage: 0,
            budget: DEFAULT_QUERY_CACHE_BUDGET,
            retained: 0,
        }
    }
}

impl QueryPlanCache {
    pub(crate) fn get(&mut self, id: QueryId) -> Option<CachedPlan> {
        self.usage = self.usage.wrapping_add(1);
        let entry = self.entries.get_mut(&id)?;
        entry.last_used = self.usage;
        Some(entry.plan.clone())
    }

    pub(crate) fn insert(&mut self, id: QueryId, plan: CachedPlan) -> bool {
        self.remove(id);
        if self.budget == 0 {
            return false;
        }
        let bytes = size_of::<(QueryId, CacheEntry)>() + plan.retained_bytes();
        if bytes > self.budget {
            return false;
        }
        let evicted = self.evict_to(self.budget - bytes);
        self.usage = self.usage.wrapping_add(1);
        self.retained += bytes;
        self.entries.insert(
            id,
            CacheEntry {
                plan,
                last_used: self.usage,
                bytes,
            },
        );
        evicted
    }

    pub(crate) fn remove(&mut self, id: QueryId) {
        if let Some(entry) = self.entries.remove(&id) {
            self.retained -= entry.bytes;
        }
    }

    fn evict_to(&mut self, limit: usize) -> bool {
        let mut evicted = false;
        while self.retained > limit {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(&id, _)| id)
                .expect("nonempty query cache exceeds budget");
            self.remove(oldest);
            evicted = true;
        }
        evicted
    }

    pub(crate) fn set_budget(&mut self, bytes: usize) {
        self.budget = bytes;
        self.evict_to(bytes);
        self.entries.shrink_to_fit();
    }

    pub(crate) fn budget(&self) -> usize {
        self.budget
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.retained
    }
}
