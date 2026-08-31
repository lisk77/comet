mod changes;
mod commands;
mod components;
mod entities;
mod erased_components;
mod prefabs;
mod query;
mod registration;
mod requirements;
mod spawn;

use crate::archetypes::{Archetypes, ComponentInfo};
use crate::bundles::Bundle;
use crate::component_changes::{ComponentChange, ComponentChangeState};
use crate::component_set::ComponentSet;
use crate::prefabs::{ErasedComponent, PrefabManager};
use crate::query::CachedPlan;
use crate::query::QueryId;
use crate::query_plan_cache::QueryPlanCache;
use crate::query_target_registry::{QueryTarget, QueryTargetRegistry};
use crate::scene_commands::{SceneCommand, SceneCommands};
use crate::scene_internals::{BundleAddPlan, BundleSpawnPlan};
use crate::structural_id::{ArchetypeId, ColumnId, ComponentId};
use crate::{
    Component, ComponentTuple, EcsError, Entity, EntityLocation, IdQueue, NeededComponent,
    NeededComponents, QueryTargets, RequiredBundle, RequiredComponents, Tick,
};
use comet_log::{error, fatal, info, warn};
use comet_structs::Column;
use std::alloc::Layout;
use std::any::TypeId;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ptr;
use std::slice;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

const DEFAULT_ENTITY_STORAGE_CAPACITY: usize = 256;

static NEXT_SCENE_ID: AtomicU64 = AtomicU64::new(0);

pub struct Scene {
    query_identity: u64,
    component_event_tick: Tick,
    default_query_since_tick: Tick,
    id_queue: IdQueue,
    next_id: u32,
    generations: Vec<u32>,
    entities: Vec<Option<Entity>>,
    active_entities: u32,
    component_registry: Vec<Option<TypeId>>,
    component_index: HashMap<TypeId, ComponentId>,
    component_info: HashMap<TypeId, ComponentInfo>,
    required_components: HashMap<TypeId, Vec<RequiredBundle>>,
    needed_components: HashMap<TypeId, Vec<NeededComponent>>,
    needed_by: HashMap<TypeId, HashSet<TypeId>>,
    query_target_registry: QueryTargetRegistry,
    entity_locations: Vec<Option<EntityLocation>>,
    archetypes: Archetypes,
    query_generation: usize,
    population_generation: u64,
    archetype_rebuild_generation: usize,
    component_registry_generation: usize,
    query_plan_cache: RefCell<QueryPlanCache>,
    bundle_spawn_cache: HashMap<TypeId, BundleSpawnPlan>,
    bundle_add_cache: HashMap<(ArchetypeId, TypeId), Option<BundleAddPlan>>,
    entity_spawn_ticks: HashMap<Entity, Tick>,
    removed_component_events: HashMap<TypeId, Vec<(Entity, Tick)>>,
    prefabs: PrefabManager,
    commands: SceneCommands,
}

impl Scene {
    /// Creates a new empty scene.
    pub fn new() -> Self {
        let mut scene = Self {
            query_identity: NEXT_SCENE_ID
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
                .expect("scene identity exhausted"),
            component_event_tick: 0,
            default_query_since_tick: 0,
            id_queue: IdQueue::new(),
            next_id: 0,
            generations: Vec::with_capacity(DEFAULT_ENTITY_STORAGE_CAPACITY),
            entities: Vec::with_capacity(DEFAULT_ENTITY_STORAGE_CAPACITY),
            active_entities: 0,
            component_registry: Vec::new(),
            component_index: HashMap::new(),
            component_info: HashMap::new(),
            required_components: HashMap::new(),
            needed_components: HashMap::new(),
            needed_by: HashMap::new(),
            query_target_registry: QueryTargetRegistry::default(),
            entity_locations: Vec::with_capacity(DEFAULT_ENTITY_STORAGE_CAPACITY),
            archetypes: Archetypes::new(),
            query_generation: 0,
            population_generation: 1,
            archetype_rebuild_generation: 0,
            component_registry_generation: 0,
            query_plan_cache: RefCell::new(QueryPlanCache::default()),
            bundle_spawn_cache: HashMap::new(),
            bundle_add_cache: HashMap::new(),
            entity_spawn_ticks: HashMap::new(),
            removed_component_events: HashMap::new(),
            prefabs: PrefabManager::new(),
            commands: SceneCommands::new(),
        };
        let empty_set = ComponentSet::new();
        let _ = scene.archetypes.get_or_create(
            empty_set,
            &scene.component_info,
            &scene.component_registry,
        );
        scene
    }

    /// Returns the number of how many entities exist in the current Scene.
    pub fn active_entities(&self) -> u32 {
        self.active_entities
    }
}
