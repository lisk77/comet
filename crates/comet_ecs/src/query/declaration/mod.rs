pub(super) mod data;

use super::query_data::QueryData;
use std::any::TypeId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct QueryId {
    data: TypeId,
    filter: TypeId,
}

impl QueryId {
    pub(crate) fn of<'a, Data, Filters>() -> Self
    where
        Data: QueryData<'a>,
        Filters: 'static,
    {
        Self {
            data: TypeId::of::<Data::Static>(),
            filter: TypeId::of::<Filters>(),
        }
    }

    #[cfg(feature = "diagnostics")]
    pub(crate) fn diagnostic_hash(self) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let mut hasher = DefaultHasher::new();
        self.hash(&mut hasher);
        hasher.finish()
    }
}
