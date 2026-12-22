use crate::structural_id::ArchetypeId;
use std::{any::TypeId, sync::Arc};

#[derive(Clone)]
pub(crate) struct BundleSpawnPlan {
    pub(crate) archetype: ArchetypeId,
    pub(crate) column_indices: Arc<[usize]>,
}

#[derive(Clone)]
pub(crate) struct BundleAddPlan {
    pub(crate) target_arch: ArchetypeId,
    pub(crate) col_indices: Arc<[usize]>,
    pub(crate) type_ids: Arc<[TypeId]>,
}
