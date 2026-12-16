use crate::query::{CachedPlan, QueryId};
use std::collections::HashMap;

const PLAN_CACHE_CAPACITY: usize = 128;

struct CacheEntry {
    plan: CachedPlan,
    last_used: u64,
}

#[derive(Default)]
pub(crate) struct QueryPlanCache {
    entries: HashMap<QueryId, CacheEntry>,
    counts: [usize; 2],
    usage: u64,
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
        let class = usize::from(plan.is_concrete());
        let evicted = self.counts[class] >= PLAN_CACHE_CAPACITY;
        if evicted {
            let oldest = self
                .entries
                .iter()
                .filter(|(_, entry)| entry.plan.is_concrete() == plan.is_concrete())
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(&id, _)| id)
                .expect("full query cache partition");
            self.remove(oldest);
        }

        self.usage = self.usage.wrapping_add(1);
        self.counts[class] += 1;
        self.entries.insert(
            id,
            CacheEntry {
                plan,
                last_used: self.usage,
            },
        );
        evicted
    }

    pub(crate) fn remove(&mut self, id: QueryId) {
        if let Some(entry) = self.entries.remove(&id) {
            self.counts[usize::from(entry.plan.is_concrete())] -= 1;
        }
    }
}
