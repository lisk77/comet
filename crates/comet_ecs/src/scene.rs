use crate::archetypes::{Archetypes, ComponentInfo};
use crate::bundles::Bundle;
use crate::component_changes::{ComponentChange, ComponentChangeState};
use crate::component_set::ComponentSet;
use crate::prefabs::{ErasedComponent, PrefabManager};
use crate::query::CachedPlan;
use crate::query::QueryId;
use crate::query_plan_cache::QueryPlanCache;
use crate::query_target_registry::QueryTargetRegistry;
use crate::scene_commands::{SceneCommand, SceneCommands};
use crate::scene_internals::{BundleAddPlan, BundleSpawnPlan};
use crate::structural_id::{ArchetypeId, ColumnId, ComponentId};
use crate::{
    Component, ComponentTuple, EcsError, Entity, EntityLocation, IdQueue, NeededComponent,
    NeededComponents, QueryTarget, QueryTargets, RequiredBundle, RequiredComponents, Tick,
};
use comet_log::*;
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

    /// Returns the tick used to stamp component add/change/remove events.
    pub fn component_event_tick(&self) -> Tick {
        self.component_event_tick
    }

    /// Sets the current logical tick used to stamp component add/change/remove events.
    pub fn set_component_event_tick(&mut self, tick: Tick) {
        self.component_event_tick = tick;
    }

    /// Returns the default baseline used by temporal query filters like `Added<T>` and `Changed<T>`.
    pub fn default_query_since_tick(&self) -> Tick {
        self.default_query_since_tick
    }

    /// Sets the default baseline used by temporal query filters like `Added<T>` and `Changed<T>`.
    pub fn set_default_query_since_tick(&mut self, tick: Tick) {
        self.default_query_since_tick = tick;
    }

    /// Advances the component-event tick by one and returns it.
    pub fn advance_component_event_tick(&mut self) -> Tick {
        self.component_event_tick = self.component_event_tick.wrapping_add(1);
        self.component_event_tick
    }

    /// Queues spawning an empty entity.
    /// The command executes on [`Scene::apply_commands`] or at app tick-end.
    pub fn deferred_spawn_empty(&mut self) {
        self.commands.spawn_empty();
    }

    /// Queues spawning an entity with the given components.
    /// The command executes on [`Scene::apply_commands`] or at app tick-end.
    pub fn deferred_spawn<B: Bundle>(&mut self, bundle: B) {
        self.commands.spawn(bundle.into_components());
    }

    /// Queues spawning a batch of entities with the given components.
    /// The command executes on [`Scene::apply_commands`] or at app tick-end.
    pub fn deferred_spawn_batch<B: Bundle>(&mut self, batch: Vec<B>) {
        let entities = batch
            .into_iter()
            .map(|bundle| bundle.into_components())
            .collect();
        self.commands.spawn_batch(entities);
    }

    /// Queues deleting an entity.
    pub fn deferred_despawn(&mut self, entity: Entity) {
        self.commands.despawn(entity);
    }

    /// Queues adding or setting multiple components on an entity.
    pub fn deferred_add_components<B: Bundle>(&mut self, entity: Entity, bundle: B) {
        self.commands
            .add_components(entity, bundle.into_components());
    }

    /// Queues removing a component from an entity.
    pub fn deferred_remove_component<C: Component + 'static>(&mut self, entity: Entity) {
        self.commands.remove_component::<C>(entity);
    }

    /// Queues removing multiple components from an entity.
    pub fn deferred_remove_components<T: ComponentTuple>(&mut self, entity: Entity) {
        self.commands.remove_components(entity, T::type_ids());
    }

    /// Queues deleting all entities that contain the given component set.
    pub fn deferred_despawn_with(&mut self, components: Vec<TypeId>) {
        self.commands.push(SceneCommand::DespawnWith(components));
    }

    /// Queues prefab registration.
    pub fn deferred_register_prefab(
        &mut self,
        name: impl Into<String>,
        factory: crate::prefabs::PrefabFactory,
    ) {
        self.commands.register_prefab(name, factory);
    }

    /// Queues prefab spawning by name.
    pub fn deferred_spawn_prefab(&mut self, name: impl Into<String>) {
        self.commands.spawn_prefab(name);
    }

    /// Returns the amount of currently queued deferred commands.
    pub fn queued_command_count(&self) -> usize {
        self.commands.len()
    }

    /// Applies all queued deferred commands in FIFO order.
    pub fn apply_commands(&mut self) {
        let mut commands = std::mem::take(&mut self.commands);
        commands.apply(self);
        self.commands = commands;
    }

    /// Applies a single command immediately.
    pub fn apply_command(&mut self, command: SceneCommand) {
        SceneCommands::apply_command(self, command);
    }

    #[inline(always)]
    fn mark_component_added_and_changed(&mut self, entity: Entity, type_id: TypeId) {
        let tick = self.component_event_tick;
        if let Some(location) = self.get_location(entity) {
            let archetype = self.archetypes.get_mut(location.archetype);
            if let Some(column) = archetype.column_id(type_id) {
                archetype.mark_component_added_and_changed(column, location.row, tick);
            }
        }
    }

    #[inline(always)]
    fn mark_component_changed(&mut self, entity: Entity, type_id: TypeId) {
        let tick = self.component_event_tick;
        if let Some(location) = self.get_location(entity) {
            let archetype = self.archetypes.get_mut(location.archetype);
            if let Some(column) = archetype.column_id(type_id) {
                archetype.mark_component_changed(column, location.row, tick);
            }
        }
    }

    #[inline(always)]
    fn mark_component_removed(&mut self, entity: Entity, type_id: TypeId) {
        self.removed_component_events
            .entry(type_id)
            .or_default()
            .push((entity, self.component_event_tick));
    }

    #[inline(always)]
    fn tick_is_newer_than(tick: Tick, last_seen_tick: Tick) -> bool {
        tick != last_seen_tick && tick.wrapping_sub(last_seen_tick) <= (u32::MAX / 2)
    }

    /// Returns whether a specific component has been added to the entity since the given tick
    pub fn component_added_since<C: Component + 'static>(
        &self,
        entity: Entity,
        last_seen_tick: Tick,
    ) -> bool {
        self.component_added_since_type(entity, TypeId::of::<C>(), last_seen_tick)
    }

    pub(crate) fn component_added_since_type(
        &self,
        entity: Entity,
        type_id: TypeId,
        last_seen_tick: Tick,
    ) -> bool {
        let Some(location) = self.get_location(entity) else {
            return false;
        };
        let archetype = self.archetypes.get(location.archetype);
        let Some(column) = archetype.column_id(type_id) else {
            return false;
        };
        archetype
            .component_change_state(column)
            .get(location.row)
            .is_some_and(|state| Self::tick_is_newer_than(state.added_tick, last_seen_tick))
    }

    /// Returns whether a specific component of an entity has been changed since the given tick
    pub fn component_changed_since<C: Component + 'static>(
        &self,
        entity: Entity,
        last_seen_tick: Tick,
    ) -> bool {
        self.component_changed_since_type(entity, TypeId::of::<C>(), last_seen_tick)
    }

    pub(crate) fn component_changed_since_type(
        &self,
        entity: Entity,
        type_id: TypeId,
        last_seen_tick: Tick,
    ) -> bool {
        let Some(location) = self.get_location(entity) else {
            return false;
        };
        let archetype = self.archetypes.get(location.archetype);
        let Some(column) = archetype.column_id(type_id) else {
            return false;
        };
        archetype
            .component_change_state(column)
            .get(location.row)
            .is_some_and(|state| Self::tick_is_newer_than(state.changed_tick, last_seen_tick))
    }

    fn component_changes_since<C: ?Sized + Component>(
        &self,
        last_seen_tick: Tick,
        tick: impl Fn(&ComponentChangeState) -> Tick,
    ) -> Vec<ComponentChange> {
        let component_types = self
            .query_targets(TypeId::of::<C>())
            .iter()
            .map(|target| target.component_type)
            .collect::<HashSet<_>>();
        let mut changes = Vec::new();
        for archetype in self.archetypes.iter() {
            for (column_index, component_type) in archetype.types().iter().enumerate() {
                if !component_types.contains(component_type) {
                    continue;
                }
                let states = archetype.component_change_state(ColumnId::new(column_index));
                for (row, state) in states.iter().enumerate() {
                    if Self::tick_is_newer_than(tick(state), last_seen_tick) {
                        changes.push(ComponentChange {
                            entity: archetype.entities()[row],
                            component_type: *component_type,
                        });
                    }
                }
            }
        }
        changes
    }

    pub fn added_since<C: ?Sized + Component>(&self, last_seen_tick: Tick) -> Vec<ComponentChange> {
        self.component_changes_since::<C>(last_seen_tick, |state| state.added_tick)
    }

    pub fn changed_since<C: ?Sized + Component>(
        &self,
        last_seen_tick: Tick,
    ) -> Vec<ComponentChange> {
        self.component_changes_since::<C>(last_seen_tick, |state| state.changed_tick)
    }

    pub fn removed_since<C: ?Sized + Component>(
        &self,
        last_seen_tick: Tick,
    ) -> Vec<ComponentChange> {
        self.query_targets(TypeId::of::<C>())
            .iter()
            .flat_map(|target| {
                self.removed_component_events
                    .get(&target.component_type)
                    .into_iter()
                    .flatten()
                    .filter_map(move |(entity, tick)| {
                        Self::tick_is_newer_than(*tick, last_seen_tick).then_some(ComponentChange {
                            entity: *entity,
                            component_type: target.component_type,
                        })
                    })
            })
            .collect()
    }

    #[inline(always)]
    fn get_next_id(&mut self) {
        self.next_id = self
            .id_queue
            .dequeue()
            .unwrap_or_else(|| self.entities.len() as u32);
    }

    fn is_alive(&self, id: Entity) -> bool {
        self.generations
            .get(id.index as usize)
            .is_some_and(|g| *g == id.gen)
            && self
                .entities
                .get(id.index as usize)
                .is_some_and(|e| e.is_some())
    }

    /// Returns sparse entity storage indexed by entity index.
    pub fn entities(&self) -> &Vec<Option<Entity>> {
        &self.entities
    }

    #[inline(always)]
    fn allocate_entity_slot(&mut self) -> Entity {
        let index = self.next_id;
        let gen = if (index as usize) >= self.generations.len() {
            self.generations.push(0);
            0
        } else {
            self.generations[index as usize]
        };
        let id = Entity { index, gen };

        if (index as usize) >= self.entities.len() {
            self.entities.push(Some(id));
        } else {
            self.entities[index as usize] = Some(id);
        }

        self.entity_spawn_ticks
            .insert(id, self.component_event_tick);
        self.active_entities += 1;
        self.get_next_id();
        id
    }

    #[inline(always)]
    fn place_entity_in_archetype(&mut self, entity: Entity, archetype: ArchetypeId) -> usize {
        self.bump_population_generation();
        let row = self
            .archetypes
            .get_mut(archetype)
            .push_entity(entity, self.component_event_tick);
        self.set_location(entity, archetype, row);
        row
    }

    /// Creates a new entity and returns its ID.
    pub fn new_entity(&mut self) -> Entity {
        self.new_entity_immediate()
    }

    pub(crate) fn new_entity_immediate(&mut self) -> Entity {
        let id = self.allocate_entity_slot();
        let empty_set = ComponentSet::new();
        let empty_arch = self.archetypes.get_or_create(
            empty_set,
            &self.component_info,
            &self.component_registry,
        );
        let _ = self.place_entity_in_archetype(id, empty_arch);
        id
    }

    /// Gets an immutable reference to an entity by its ID.
    pub fn get_entity(&self, entity_id: Entity) -> Option<&Entity> {
        if !self.is_alive(entity_id) {
            return None;
        }
        self.entities
            .get(entity_id.index as usize)
            .and_then(|e| e.as_ref())
    }

    /// Deletes an entity by its ID.
    pub fn despawn(&mut self, entity_id: Entity) {
        self.despawn_immediate(entity_id);
    }

    pub(crate) fn despawn_immediate(&mut self, entity_id: Entity) {
        if !self.is_alive(entity_id) {
            return;
        }

        self.bump_population_generation();
        let idx = entity_id.index as usize;
        if let Some(loc) = self.entity_locations.get(idx).and_then(|l| *l) {
            let removed_types = self.archetypes.get(loc.archetype).types().to_vec();
            let last_row = self.archetypes.get(loc.archetype).len().saturating_sub(1);
            if loc.row != last_row {
                let swapped_entity = {
                    let arch = self.archetypes.get_mut(loc.archetype);
                    arch.swap_rows(loc.row, last_row);
                    arch.entities()[loc.row]
                };
                let swapped_idx = swapped_entity.index as usize;
                if let Some(entry) = self.entity_locations.get_mut(swapped_idx) {
                    *entry = Some(EntityLocation {
                        archetype: loc.archetype,
                        row: loc.row,
                        gen: swapped_entity.gen,
                    });
                }
            }

            let arch = self.archetypes.get_mut(loc.archetype);
            for col in arch.columns_mut() {
                let _ = col.drop_last();
            }
            arch.pop_entity();

            for type_id in removed_types {
                self.mark_component_removed(entity_id, type_id);
            }
        }

        self.entities[idx] = None;
        self.entity_spawn_ticks.remove(&entity_id);
        if idx < self.entity_locations.len() {
            self.entity_locations[idx] = None;
        }
        info!("Deleted entity! ID: {}", idx);
        if let Some(gen) = self.generations.get_mut(idx) {
            *gen = gen.wrapping_add(1);
        }
        self.id_queue.sorted_enqueue(entity_id.index);
        self.get_next_id();
        self.active_entities -= 1;
    }

    fn get_location(&self, entity_id: Entity) -> Option<EntityLocation> {
        self.entity_locations
            .get(entity_id.index as usize)
            .and_then(|l| *l)
            .filter(|l| l.gen == entity_id.gen)
    }

    #[inline(always)]
    fn set_location(&mut self, entity_id: Entity, archetype: ArchetypeId, row: usize) {
        let index = entity_id.index as usize;
        if index >= self.entity_locations.len() {
            self.entity_locations.resize(index + 1, None);
        }
        self.entity_locations[index] = Some(EntityLocation {
            archetype,
            row,
            gen: entity_id.gen,
        });
    }

    fn get_two_archetypes_mut(
        &mut self,
        a: ArchetypeId,
        b: ArchetypeId,
    ) -> (
        &mut crate::archetypes::Archetype,
        &mut crate::archetypes::Archetype,
    ) {
        self.bump_population_generation();
        self.archetypes.get_two_mut(a, b)
    }

    fn ensure_archetype(&mut self, set: ComponentSet) -> ArchetypeId {
        let before = self.archetypes.len();
        let id = self.archetypes.get_or_create(
            set,
            &self.component_info,
            &self.component_registry,
        );
        self.bump_archetype_generation_if_changed(before);
        id
    }

    fn bump_archetype_generation_if_changed(&mut self, before: usize) {
        if self.archetypes.len() != before {
            self.query_generation = self.query_generation.wrapping_add(1);
        }
    }

    pub(crate) fn component_id(&self, type_id: TypeId) -> Option<ComponentId> {
        self.component_index.get(&type_id).copied()
    }

    pub(crate) fn query_identity(&self) -> u64 {
        self.query_identity
    }

    #[inline(always)]
    fn bump_population_generation(&mut self) {
        self.population_generation = self
            .population_generation
            .checked_add(1)
            .expect("population generation exhausted");
    }

    #[inline(always)]
    pub(crate) fn population_generation(&self) -> u64 {
        self.population_generation
    }

    #[inline(always)]
    pub(crate) fn query_generation(&self) -> usize {
        self.query_generation
    }

    pub(crate) fn query_structure_state(&self) -> (usize, usize, usize, usize) {
        (
            self.component_registry_generation,
            self.query_generation,
            self.archetype_rebuild_generation,
            self.archetypes.len(),
        )
    }

    /// Sets the estimated query plan cache budget in bytes.
    /// The default is 16 MiB. Zero disables caching.
    pub fn set_query_cache_budget(&mut self, bytes: usize) {
        self.query_plan_cache.get_mut().set_budget(bytes);
    }

    /// Returns the configured query plan cache budget in bytes.
    pub fn query_cache_budget(&self) -> usize {
        self.query_plan_cache.borrow().budget()
    }

    /// Returns the estimated retained plan memory, excluding allocator and hash table overhead.
    pub fn query_cache_usage(&self) -> usize {
        self.query_plan_cache.borrow().retained_bytes()
    }

    pub(crate) fn cached_query(&self, id: QueryId) -> Option<CachedPlan> {
        self.query_plan_cache.borrow_mut().get(id)
    }

    pub(crate) fn cache_query(&self, id: QueryId, plan: CachedPlan) -> bool {
        self.query_plan_cache.borrow_mut().insert(id, plan)
    }

    pub(crate) fn remove_cached_query(&self, id: QueryId) {
        self.query_plan_cache.borrow_mut().remove(id);
    }

    fn take_last_component_of_type(
        components: &mut Vec<ErasedComponent>,
        type_id: TypeId,
    ) -> Option<ErasedComponent> {
        let idx = components
            .iter()
            .rposition(|component| component.type_id == type_id)?;
        Some(components.swap_remove(idx))
    }

    fn has_live_component_instances(&self, type_id: TypeId) -> bool {
        self.archetypes
            .iter()
            .any(|arch| arch.column_id(type_id).is_some() && !arch.is_empty())
    }

    /// Ensures that a component type is registered in the scene.
    pub fn ensure_component<C: Component>(&mut self) {
        if !self.component_info.contains_key(&TypeId::of::<C>()) {
            self.register_component_immediate::<C>();
        }
    }

    /// Ensures that a tuple of component types is registered in the scene.
    pub fn ensure_components<T: ComponentTuple>(&mut self) {
        T::ensure_all(self);
    }

    pub(crate) fn register_component_immediate<C: Component + 'static>(&mut self) {
        let type_id = TypeId::of::<C>();
        if self.component_info.contains_key(&type_id) {
            warn!(
                "Component {} is already registered!",
                std::any::type_name::<C>()
            );
            return;
        }

        let drop_fn: unsafe fn(*mut u8) = |ptr| unsafe { ptr::drop_in_place(ptr as *mut C) };
        let info = ComponentInfo {
            type_id,
            type_name: std::any::type_name::<C>(),
            layout: Layout::new::<C>(),
            drop_fn,
        };
        self.component_info.insert(type_id, info);

        let mut requirements = RequiredComponents::new();
        C::register_required_components(&mut requirements);
        self.required_components
            .insert(type_id, requirements.into_bundles());

        let mut needs = NeededComponents::new();
        C::register_needed_components(&mut needs);
        let needs = needs.into_components();
        for needed in &needs {
            if needed.type_id != type_id {
                self.needed_by
                    .entry(needed.type_id)
                    .or_default()
                    .insert(type_id);
            }
        }
        self.needed_components.insert(type_id, needs);

        let mut query_targets = QueryTargets::new();
        query_targets.register_component::<C>();
        C::register_query_targets(&mut query_targets);

        let component_id = if let Some((index, _)) = self
            .component_registry
            .iter()
            .enumerate()
            .find(|(_, value)| value.is_none())
        {
            let component_id = ComponentId::new(index);
            debug_assert!(self
                .archetypes
                .iter()
                .all(|archetype| !archetype.set().contains(component_id)));
            self.component_registry[index] = Some(type_id);
            component_id
        } else {
            self.component_registry.push(Some(type_id));
            ComponentId::new(self.component_registry.len() - 1)
        };
        self.component_index.insert(type_id, component_id);
        self.query_target_registry
            .register_component_targets(component_id, type_id, query_targets.into_targets());
        self.component_registry_generation = self.component_registry_generation.wrapping_add(1);
        self.query_generation = self.query_generation.wrapping_add(1);
        self.bundle_spawn_cache.clear();
        self.bundle_add_cache.clear();

        info!("Registered component: {}", std::any::type_name::<C>());
    }

    /// Deregisters a component from the scene.
    pub fn deregister_component<C: Component + 'static>(&mut self) {
        self.deregister_component_immediate::<C>();
    }

    pub(crate) fn deregister_component_immediate<C: Component + 'static>(&mut self) {
        let type_id = TypeId::of::<C>();
        if !self.component_info.contains_key(&type_id) {
            warn!(
                "Component {} was not registered!",
                std::any::type_name::<C>()
            );
            return;
        }

        if let Some(dependents) = self.needed_by.get(&type_id) {
            if !dependents.is_empty() {
                let dependent_names = dependents
                    .iter()
                    .filter_map(|dependent| self.component_info.get(dependent))
                    .map(|info| info.type_name)
                    .collect::<Vec<_>>()
                    .join(", ");
                error!(
                    "Cannot deregister component {} because it is needed by {}",
                    std::any::type_name::<C>(),
                    dependent_names
                );
                return;
            }
        }

        if self.has_live_component_instances(type_id) {
            error!(
                "Cannot deregister component {} while live entities still contain it",
                std::any::type_name::<C>()
            );
            return;
        }

        if let Some(component_id) = self.component_index.remove(&type_id) {
            self.query_target_registry
                .deregister_component(component_id);
            let before = self.archetypes.len();
            let remap = self.archetypes.remove_empty_with_component(component_id);
            for location in self.entity_locations.iter_mut().flatten() {
                location.archetype = remap[location.archetype.index()]
                    .unwrap_or_else(|| panic!("live entity occupied a removed archetype"));
            }
            if let Some(slot) = self.component_registry.get_mut(component_id.index()) {
                *slot = None;
            }
            if self.archetypes.len() != before {
                self.archetype_rebuild_generation =
                    self.archetype_rebuild_generation.wrapping_add(1);
            }
            self.bump_archetype_generation_if_changed(before);
            self.component_registry_generation = self.component_registry_generation.wrapping_add(1);
            self.query_generation = self.query_generation.wrapping_add(1);
        }
        self.bundle_spawn_cache.clear();
        self.bundle_add_cache.clear();
        self.removed_component_events.remove(&type_id);

        self.required_components.remove(&type_id);
        if let Some(needs) = self.needed_components.remove(&type_id) {
            for needed in needs {
                let remove_entry =
                    self.needed_by
                        .get_mut(&needed.type_id)
                        .is_some_and(|dependents| {
                            dependents.remove(&type_id);
                            dependents.is_empty()
                        });
                if remove_entry {
                    self.needed_by.remove(&needed.type_id);
                }
            }
        }
        self.needed_by.remove(&type_id);

        if self.component_info.remove(&type_id).is_some() {
            info!("Deregistered component: {}", std::any::type_name::<C>());
        } else {
            warn!(
                "Component {} was not registered!",
                std::any::type_name::<C>()
            );
        }
    }

    #[doc(hidden)]
    pub fn __bundle_has_required_components(&self, component_types: &[TypeId]) -> bool {
        component_types.iter().any(|type_id| {
            self.required_components
                .get(type_id)
                .is_some_and(|requirements| !requirements.is_empty())
        })
    }

    fn expand_required_components(
        &mut self,
        components: &mut Vec<ErasedComponent>,
        existing_types: impl IntoIterator<Item = TypeId>,
    ) {
        let explicit_types: Vec<TypeId> = components
            .iter()
            .map(|component| component.type_id)
            .collect();
        let mut present: HashSet<TypeId> = existing_types.into_iter().collect();
        present.extend(explicit_types.iter().copied());
        let mut states = HashMap::new();
        let mut stack = Vec::new();

        for type_id in explicit_types {
            self.expand_requirements_from(
                type_id,
                components,
                &mut present,
                &mut states,
                &mut stack,
            );
        }
    }

    fn expand_requirements_from(
        &mut self,
        type_id: TypeId,
        components: &mut Vec<ErasedComponent>,
        present: &mut HashSet<TypeId>,
        states: &mut HashMap<TypeId, u8>,
        stack: &mut Vec<TypeId>,
    ) {
        match states.get(&type_id).copied() {
            Some(2) => return,
            Some(1) => {
                let cycle_start = stack
                    .iter()
                    .position(|entry| *entry == type_id)
                    .unwrap_or(0);
                let mut cycle = stack[cycle_start..]
                    .iter()
                    .map(|entry| {
                        self.component_info
                            .get(entry)
                            .map_or("<unregistered>", |info| info.type_name)
                    })
                    .collect::<Vec<_>>();
                cycle.push(
                    self.component_info
                        .get(&type_id)
                        .map_or("<unregistered>", |info| info.type_name),
                );
                panic!("required component cycle: {}", cycle.join(" -> "));
            }
            _ => {}
        }

        states.insert(type_id, 1);
        stack.push(type_id);
        let requirements = self
            .required_components
            .get(&type_id)
            .cloned()
            .unwrap_or_default();

        for required in requirements {
            if required
                .component_types
                .iter()
                .any(|component_type| !present.contains(component_type))
            {
                let required_components = (required.factory)();
                for component in &required_components {
                    (component.register_fn)(self);
                }
                for component in required_components {
                    if present.insert(component.type_id) {
                        components.push(component);
                    }
                }
            }
            for component_type in required.component_types {
                self.expand_requirements_from(component_type, components, present, states, stack);
            }
        }

        let popped = stack.pop();
        debug_assert_eq!(popped, Some(type_id));
        states.insert(type_id, 2);
    }

    fn validate_unique_components(&self, component_types: &[TypeId]) -> Result<(), EcsError> {
        let mut seen = HashSet::with_capacity(component_types.len());
        for component_type in component_types {
            if !seen.insert(*component_type) {
                let component = self
                    .component_info
                    .get(component_type)
                    .map_or("<unregistered>", |info| info.type_name);
                return Err(EcsError::DuplicateComponent { component });
            }
        }
        Ok(())
    }

    fn validate_needed_components(&self, component_set: &ComponentSet) -> Result<(), EcsError> {
        for (dependent, needs) in &self.needed_components {
            let Some(dependent_index) = self.component_index.get(dependent) else {
                continue;
            };
            if !component_set.contains(*dependent_index) {
                continue;
            }
            for needed in needs {
                let present = self
                    .component_index
                    .get(&needed.type_id)
                    .is_some_and(|index| component_set.contains(*index));
                if !present {
                    let dependent = self
                        .component_info
                        .get(dependent)
                        .map_or("<unregistered>", |info| info.type_name);
                    return Err(EcsError::MissingNeededComponent {
                        dependent,
                        missing: needed.type_name,
                    });
                }
            }
        }
        Ok(())
    }

    fn assert_valid_needed_components(&self, component_set: &ComponentSet) {
        if let Err(error) = self.validate_needed_components(component_set) {
            fatal!("{}", error);
        }
    }

    fn assert_valid_bundle_components(&self, component_types: &[TypeId]) {
        if let Err(error) = self.validate_unique_components(component_types) {
            fatal!("{}", error);
        }
    }

    fn report_invalid_bundle_components(&self, component_types: &[TypeId]) -> bool {
        if let Err(error) = self.validate_unique_components(component_types) {
            error!("{}", error);
            return true;
        }
        false
    }

    fn report_invalid_needed_components(&self, component_set: &ComponentSet) -> bool {
        if let Err(error) = self.validate_needed_components(component_set) {
            error!("{}", error);
            return true;
        }
        false
    }

    fn validate_components_registered(&self, components: &[ErasedComponent]) -> bool {
        for component in components {
            if !self.component_info.contains_key(&component.type_id) {
                error!(
                    "Component TypeId {:?} not registered, cannot add bundle/components",
                    component.type_id
                );
                return false;
            }
        }
        true
    }

    fn validate_type_ids_registered(&self, component_types: &[TypeId]) -> bool {
        for component_type in component_types {
            if !self.component_info.contains_key(component_type) {
                error!(
                    "Component TypeId {:?} not registered, cannot add bundle/components",
                    component_type
                );
                return false;
            }
        }
        true
    }

    pub fn try_add_components<B: Bundle + 'static>(
        &mut self,
        entity_id: Entity,
        bundle: B,
    ) -> Result<(), EcsError> {
        if !self.is_alive(entity_id) {
            return Err(EcsError::EntityNotFound(entity_id));
        }
        bundle.ensure_registered(self);
        let mut components = bundle.into_components();
        let loc = self
            .get_location(entity_id)
            .ok_or(EcsError::EntityNotFound(entity_id))?;
        let existing_types = self.archetypes.get(loc.archetype).types().to_vec();
        self.expand_required_components(&mut components, existing_types);
        let component_types = components
            .iter()
            .map(|component| component.type_id)
            .collect::<Vec<_>>();
        self.validate_unique_components(&component_types)?;
        let mut component_set = self.archetypes.get(loc.archetype).set().clone();
        for component in &components {
            component_set.insert(self.component_index[&component.type_id]);
        }
        self.validate_needed_components(&component_set)?;
        self.add_with_components_immediate(entity_id, components);
        Ok(())
    }

    pub fn add_components<B: Bundle + 'static>(&mut self, entity_id: Entity, bundle: B) {
        if !self.is_alive(entity_id) {
            return;
        }
        let loc = match self.get_location(entity_id) {
            Some(loc) => loc,
            None => return,
        };
        bundle.ensure_registered(self);
        let explicit_types = bundle.type_ids();
        if self.report_invalid_bundle_components(&explicit_types) {
            return;
        }
        if self.__bundle_has_required_components(&explicit_types) {
            self.add_with_components_immediate(entity_id, bundle.into_components());
            return;
        }
        let old_arch_id = loc.archetype;
        let cache_key = (old_arch_id, TypeId::of::<B>());

        if !self.bundle_add_cache.contains_key(&cache_key) {
            let type_ids = bundle.type_ids();
            if type_ids.is_empty() {
                return;
            }
            if !self.validate_type_ids_registered(&type_ids) {
                return;
            }
            let all_new = type_ids
                .iter()
                .all(|t| self.archetypes.get(old_arch_id).column_id(*t).is_none());

            if !all_new {
                self.bundle_add_cache.insert(cache_key, None);
                self.add_with_components_immediate(entity_id, bundle.into_components());
                return;
            }

            let mut component_set = self.archetypes.get(old_arch_id).set().clone();
            for &type_id in &type_ids {
                let index = self.component_index[&type_id];
                component_set.insert(index);
            }
            if self.report_invalid_needed_components(&component_set) {
                return;
            }
            let target_arch = self.ensure_archetype(component_set);
            let col_indices: Arc<[usize]> = type_ids
                .iter()
                .map(|t| {
                    self.archetypes
                        .get(target_arch)
                        .column_id(*t)
                        .unwrap()
                        .index()
                })
                .collect();
            self.bundle_add_cache.insert(
                cache_key,
                Some(BundleAddPlan {
                    target_arch,
                    col_indices,
                    type_ids: type_ids.into(),
                }),
            );
        }

        let (target_arch, col_indices, type_ids) =
            match self.bundle_add_cache.get(&cache_key).unwrap() {
                None => {
                    self.add_with_components_immediate(entity_id, bundle.into_components());
                    return;
                }
                Some(plan) => (
                    plan.target_arch,
                    plan.col_indices.clone(),
                    plan.type_ids.clone(),
                ),
            };

        let old_len = self.archetypes.get(old_arch_id).len();
        if old_len == 0 {
            return;
        }

        if loc.row != old_len - 1 {
            let swapped = {
                let arch = self.archetypes.get_mut(old_arch_id);
                arch.swap_rows(loc.row, old_len - 1);
                arch.entities()[loc.row]
            };
            self.set_location(swapped, old_arch_id, loc.row);
        }

        let component_event_tick = self.component_event_tick;
        let new_row = {
            let (old_arch, new_arch) = self.get_two_archetypes_mut(old_arch_id, target_arch);
            let new_row = new_arch.push_entity(entity_id, component_event_tick);
            for new_idx in 0..new_arch.types().len() {
                let t = new_arch.types()[new_idx];
                if let Some(old_idx) = old_arch.column_id(t) {
                    let _ =
                        old_arch.move_last_component_to(old_idx, new_arch, ColumnId::new(new_idx));
                }
            }
            old_arch.pop_entity();
            bundle.write_components(new_arch.columns_mut(), &col_indices, new_row);
            new_row
        };

        self.set_location(entity_id, target_arch, new_row);
        for &type_id in type_ids.iter() {
            self.mark_component_added_and_changed(entity_id, type_id);
        }
    }

    pub fn try_remove_component<C: Component + 'static>(
        &mut self,
        entity_id: Entity,
    ) -> Result<(), EcsError> {
        self.validate_removal(entity_id, &[TypeId::of::<C>()])?;
        self.remove_component_immediate::<C>(entity_id);
        Ok(())
    }

    pub fn remove_component<C: Component + 'static>(&mut self, entity_id: Entity) {
        self.remove_component_immediate::<C>(entity_id);
    }

    pub fn try_remove_components<T: ComponentTuple>(
        &mut self,
        entity_id: Entity,
    ) -> Result<(), EcsError> {
        let component_types = T::type_ids();
        self.validate_removal(entity_id, &component_types)?;
        self.remove_with_components_immediate(entity_id, component_types);
        Ok(())
    }

    pub fn remove_components<T: ComponentTuple>(&mut self, entity_id: Entity) {
        self.remove_with_components_immediate(entity_id, T::type_ids());
    }

    fn validate_removal(
        &self,
        entity_id: Entity,
        component_types: &[TypeId],
    ) -> Result<(), EcsError> {
        let loc = self
            .get_location(entity_id)
            .ok_or(EcsError::EntityNotFound(entity_id))?;
        let mut component_set = self.archetypes.get(loc.archetype).set().clone();
        for component_type in component_types {
            if let Some(index) = self.component_index.get(component_type) {
                component_set.remove(*index);
            }
        }
        self.validate_needed_components(&component_set)
    }

    pub(crate) fn remove_with_components_immediate(
        &mut self,
        entity_id: Entity,
        component_types: Vec<TypeId>,
    ) {
        if !self.is_alive(entity_id) || component_types.is_empty() {
            return;
        }

        let loc = match self.get_location(entity_id) {
            Some(loc) => loc,
            None => return,
        };
        let old_arch_id = loc.archetype;
        let old_arch = self.archetypes.get(old_arch_id);

        let mut removed_types = Vec::new();
        let mut removed_indices = Vec::new();
        for type_id in component_types {
            if removed_types.contains(&type_id) {
                continue;
            }
            let Some(index) = self.component_index.get(&type_id).copied() else {
                continue;
            };
            if old_arch.column_id(type_id).is_none() {
                continue;
            }
            removed_types.push(type_id);
            removed_indices.push(index);
        }

        if removed_types.is_empty() {
            return;
        }

        let mut component_set = old_arch.set().clone();
        for index in removed_indices {
            component_set.remove(index);
        }

        if self.report_invalid_needed_components(&component_set) {
            return;
        }
        let new_arch_id = self.ensure_archetype(component_set);
        let old_len = self.archetypes.get(old_arch_id).len();
        if old_len == 0 {
            return;
        }

        if loc.row != old_len - 1 {
            let swapped = {
                let arch = self.archetypes.get_mut(old_arch_id);
                arch.swap_rows(loc.row, old_len - 1);
                arch.entities()[loc.row]
            };
            self.set_location(swapped, old_arch_id, loc.row);
        }

        let component_event_tick = self.component_event_tick;
        let (old_arch, new_arch) = self.get_two_archetypes_mut(old_arch_id, new_arch_id);
        let new_row = new_arch.push_entity(entity_id, component_event_tick);

        for new_idx in 0..new_arch.types().len() {
            let type_id = new_arch.types()[new_idx];
            if let Some(old_idx) = old_arch.column_id(type_id) {
                let _ = old_arch.move_last_component_to(old_idx, new_arch, ColumnId::new(new_idx));
            }
        }

        for old_idx in 0..old_arch.types().len() {
            let type_id = old_arch.types()[old_idx];
            if new_arch.column_id(type_id).is_none() {
                let _ = old_arch.columns_mut()[old_idx].drop_last();
            }
        }

        old_arch.pop_entity();
        self.set_location(entity_id, new_arch_id, new_row);

        for type_id in removed_types {
            self.mark_component_removed(entity_id, type_id);
        }
    }

    pub(crate) fn remove_component_immediate<C: Component + 'static>(&mut self, entity_id: Entity) {
        if !self.is_alive(entity_id) {
            return;
        }
        let type_id = TypeId::of::<C>();
        let loc = match self.get_location(entity_id) {
            Some(loc) => loc,
            None => return,
        };
        let old_arch_id = loc.archetype;
        if self
            .archetypes
            .get(old_arch_id)
            .column_id(type_id)
            .is_none()
        {
            return;
        }

        let mut component_set = self.archetypes.get(old_arch_id).set().clone();
        component_set.remove(self.component_index[&type_id]);
        if self.report_invalid_needed_components(&component_set) {
            return;
        }

        let before = self.archetypes.len();
        let new_arch_id = self.archetypes.get_or_create_remove_edge(
            old_arch_id,
            type_id,
            &self.component_info,
            &self.component_index,
            &self.component_registry,
        );
        self.bump_archetype_generation_if_changed(before);
        let old_len = self.archetypes.get(old_arch_id).len();
        if old_len == 0 {
            return;
        }

        if loc.row != old_len - 1 {
            let swapped = {
                let arch = self.archetypes.get_mut(old_arch_id);
                arch.swap_rows(loc.row, old_len - 1);
                arch.entities()[loc.row]
            };
            self.set_location(swapped, old_arch_id, loc.row);
        }

        let component_event_tick = self.component_event_tick;
        let (old_arch, new_arch) = self.get_two_archetypes_mut(old_arch_id, new_arch_id);
        let new_row = new_arch.push_entity(entity_id, component_event_tick);

        for new_idx in 0..new_arch.types().len() {
            let t = new_arch.types()[new_idx];
            if let Some(old_idx) = old_arch.column_id(t) {
                let _ = old_arch.move_last_component_to(old_idx, new_arch, ColumnId::new(new_idx));
            }
        }

        for old_idx in 0..old_arch.types().len() {
            let t = old_arch.types()[old_idx];
            if new_arch.column_id(t).is_none() {
                let _ = old_arch.columns_mut()[old_idx].drop_last();
            }
        }

        old_arch.pop_entity();
        self.set_location(entity_id, new_arch_id, new_row);
        self.mark_component_removed(entity_id, type_id);

        info!(
            "Removed component {} from entity {}!",
            std::any::type_name::<C>(),
            entity_id.index
        );
    }

    /// Returns a reference to a component of an entity by its ID.
    pub fn get_component<C: Component + 'static>(&self, entity_id: Entity) -> Option<&C> {
        if !self.is_alive(entity_id) {
            return None;
        }
        let loc = self.get_location(entity_id)?;
        let arch = self.archetypes.get(loc.archetype);
        let col_idx = arch.column_id(TypeId::of::<C>())?;
        arch.column(col_idx).get::<C>(loc.row)
    }

    pub fn get_component_mut<C: Component + 'static>(
        &mut self,
        entity_id: Entity,
    ) -> Option<&mut C> {
        if !self.is_alive(entity_id) {
            return None;
        }
        self.mark_component_changed(entity_id, TypeId::of::<C>());
        let loc = self.get_location(entity_id)?;
        let arch = self.archetypes.get_mut(loc.archetype);
        let col_idx = arch.column_id(TypeId::of::<C>())?;
        arch.column_mut(col_idx).get_mut::<C>(loc.row)
    }

    /// Returns whether the entity currently has component `C`.
    pub fn has<C: Component + 'static>(&self, entity_id: Entity) -> bool {
        self.is_alive(entity_id) && self.get_component::<C>(entity_id).is_some()
    }

    fn component_ids_from_type_ids(&self, components: &[TypeId]) -> Option<Vec<ComponentId>> {
        let mut ids = Vec::with_capacity(components.len());
        for type_id in components {
            let index = self.component_index.get(type_id).copied()?;
            ids.push(index);
        }
        Some(ids)
    }

    /// Returns a list of entities that have the given component indices.
    fn get_entities_with_ids(&self, components: &[ComponentId]) -> Vec<Entity> {
        let component_set = ComponentSet::from_ids(components.iter().copied());
        let mut result = Vec::new();

        for arch in self.archetypes.iter() {
            if arch.set().contains_all(&component_set) {
                for entity in arch.entities() {
                    if self.is_alive(*entity) {
                        result.push(*entity);
                    }
                }
            }
        }

        result
    }

    /// Deletes all entities that have the given component indices.
    fn despawn_with_ids(&mut self, components: &[ComponentId]) {
        let entities = self.get_entities_with_ids(components);
        for entity in entities {
            self.despawn_immediate(entity);
        }
    }

    /// Deletes all entities that have the given components.
    pub fn despawn_with(&mut self, components: Vec<TypeId>) {
        self.despawn_with_immediate(components);
    }

    pub(crate) fn despawn_with_immediate(&mut self, components: Vec<TypeId>) {
        let Some(component_ids) = self.component_ids_from_type_ids(&components) else {
            return;
        };
        self.despawn_with_ids(&component_ids);
    }

    /// Registers a prefab with the given name and factory function.
    pub fn register_prefab(&mut self, name: &str, factory: crate::prefabs::PrefabFactory) {
        self.register_prefab_immediate(name, factory);
    }

    pub(crate) fn register_prefab_immediate(
        &mut self,
        name: &str,
        factory: crate::prefabs::PrefabFactory,
    ) {
        self.prefabs.register(name, factory);
    }

    /// Spawns a prefab with the given name.
    pub fn spawn_prefab(&mut self, name: &str) -> Option<Entity> {
        self.spawn_prefab_immediate(name)
    }

    pub(crate) fn spawn_prefab_immediate(&mut self, name: &str) -> Option<Entity> {
        if self.prefabs.has_prefab(name) {
            if let Some(factory) = self.prefabs.prefabs.get(&name.to_string()) {
                let factory = *factory;
                Some(factory(self))
            } else {
                None
            }
        } else {
            None
        }
    }

    /// Checks if a prefab with the given name exists.
    pub fn has_prefab(&self, name: &str) -> bool {
        self.prefabs.has_prefab(name)
    }

    pub(crate) fn archetypes(&self) -> &crate::archetypes::Archetypes {
        &self.archetypes
    }

    pub(crate) fn query_target_registry(&self) -> &QueryTargetRegistry {
        &self.query_target_registry
    }

    pub(crate) fn query_targets(&self, target_type: TypeId) -> &[QueryTarget] {
        self.query_target_registry.targets(target_type)
    }

    pub(crate) fn query_spawn_ticks(&self) -> &HashMap<Entity, Tick> {
        &self.entity_spawn_ticks
    }

    pub(crate) fn query_parts_mut(
        &mut self,
    ) -> (
        &mut crate::archetypes::Archetypes,
        &HashMap<Entity, Tick>,
        Tick,
        &QueryTargetRegistry,
    ) {
        (
            &mut self.archetypes,
            &self.entity_spawn_ticks,
            self.component_event_tick,
            &self.query_target_registry,
        )
    }

    pub fn try_spawn<B: Bundle>(&mut self, bundle: B) -> Result<Entity, EcsError> {
        bundle.try_spawn(self)
    }

    pub fn spawn<B: Bundle>(&mut self, bundle: B) -> Entity {
        bundle.spawn(self)
    }

    pub fn try_spawn_batch<B: Bundle + 'static>(
        &mut self,
        bundles: Vec<B>,
    ) -> Result<Vec<Entity>, EcsError> {
        let mut prepared = Vec::with_capacity(bundles.len());
        for bundle in bundles {
            bundle.ensure_registered(self);
            let mut components = bundle.into_components();
            self.expand_required_components(&mut components, std::iter::empty());
            let component_types = components
                .iter()
                .map(|component| component.type_id)
                .collect::<Vec<_>>();
            self.validate_unique_components(&component_types)?;
            let mut component_set = ComponentSet::new();
            for component in &components {
                component_set.insert(self.component_index[&component.type_id]);
            }
            self.validate_needed_components(&component_set)?;
            prepared.push(components);
        }
        Ok(prepared
            .into_iter()
            .map(|components| self.spawn_with_components_immediate(components))
            .collect())
    }

    pub fn spawn_batch<B: Bundle + 'static>(&mut self, bundles: Vec<B>) -> Vec<Entity> {
        if bundles.is_empty() {
            return Vec::new();
        }

        bundles[0].ensure_registered(self);
        let component_types = bundles[0].type_ids();
        self.assert_valid_bundle_components(&component_types);
        if self.__bundle_has_required_components(&component_types) {
            return bundles
                .into_iter()
                .map(|bundle| self.spawn_with_components_immediate(bundle.into_components()))
                .collect();
        }
        self.__spawn_bundle_typed_batch(
            TypeId::of::<B>(),
            &component_types,
            bundles,
            |columns, column_indices, row, components| {
                components.write_components_reserved(columns, column_indices, row);
            },
        )
    }

    pub(crate) fn add_with_components(
        &mut self,
        entity_id: Entity,
        components: Vec<ErasedComponent>,
    ) {
        self.add_with_components_immediate(entity_id, components);
    }

    pub(crate) fn add_with_components_immediate(
        &mut self,
        entity_id: Entity,
        mut components: Vec<ErasedComponent>,
    ) {
        if !self.is_alive(entity_id) || components.is_empty() {
            return;
        }
        for component in &components {
            (component.register_fn)(self);
        }
        let loc = match self.get_location(entity_id) {
            Some(loc) => loc,
            None => return,
        };
        let old_arch_id = loc.archetype;
        let existing_types = self.archetypes.get(old_arch_id).types().to_vec();
        self.expand_required_components(&mut components, existing_types);
        if !self.validate_components_registered(&components) {
            return;
        }
        let submitted_types: Vec<TypeId> = components
            .iter()
            .map(|component| component.type_id)
            .collect();
        if self.report_invalid_bundle_components(&submitted_types) {
            return;
        }
        let old_set = self.archetypes.get(old_arch_id).set().clone();
        let mut component_set = old_set.clone();
        for component in &components {
            let index = self
                .component_index
                .get(&component.type_id)
                .copied()
                .unwrap_or_else(|| panic!("Component {:?} missing index", component.type_id));
            component_set.insert(index);
        }
        if self.report_invalid_needed_components(&component_set) {
            return;
        }
        let new_arch_id = self.ensure_archetype(component_set);
        let old_len = self.archetypes.get(old_arch_id).len();
        if old_len == 0 {
            return;
        }

        if old_arch_id == new_arch_id {
            let arch = self.archetypes.get_mut(old_arch_id);
            for component in components.drain(..) {
                if let Some(col_idx) = arch.column_id(component.type_id) {
                    component.set(arch.column_mut(col_idx), loc.row);
                }
            }
            for type_id in submitted_types {
                self.mark_component_changed(entity_id, type_id);
            }
        } else {
            let mut existed_before_add = HashMap::with_capacity(submitted_types.len());
            for &type_id in &submitted_types {
                existed_before_add.entry(type_id).or_insert_with(|| {
                    self.archetypes
                        .get(old_arch_id)
                        .column_id(type_id)
                        .is_some()
                });
            }

            if loc.row != old_len - 1 {
                let swapped = {
                    let arch = self.archetypes.get_mut(old_arch_id);
                    arch.swap_rows(loc.row, old_len - 1);
                    arch.entities()[loc.row]
                };
                self.set_location(swapped, old_arch_id, loc.row);
            }

            let component_event_tick = self.component_event_tick;
            let (old_arch, new_arch) = self.get_two_archetypes_mut(old_arch_id, new_arch_id);
            let new_row = new_arch.push_entity(entity_id, component_event_tick);

            for new_idx in 0..new_arch.types().len() {
                let t = new_arch.types()[new_idx];
                if let Some(old_idx) = old_arch.column_id(t) {
                    let _ =
                        old_arch.move_last_component_to(old_idx, new_arch, ColumnId::new(new_idx));
                    if let Some(component) = Self::take_last_component_of_type(&mut components, t) {
                        component.set(&mut new_arch.columns_mut()[new_idx], new_row);
                    }
                    continue;
                }

                let component = Self::take_last_component_of_type(&mut components, t)
                    .unwrap_or_else(|| panic!("Bundle missing component {:?}", t));
                component.push(&mut new_arch.columns_mut()[new_idx]);
            }

            for old_idx in 0..old_arch.types().len() {
                let t = old_arch.types()[old_idx];
                if new_arch.column_id(t).is_none() {
                    let _ = old_arch.columns_mut()[old_idx].drop_last();
                }
            }

            old_arch.pop_entity();
            self.set_location(entity_id, new_arch_id, new_row);

            for type_id in submitted_types {
                if existed_before_add.get(&type_id).copied().unwrap_or(false) {
                    self.mark_component_changed(entity_id, type_id);
                } else {
                    self.mark_component_added_and_changed(entity_id, type_id);
                }
            }
        }
    }

    pub fn try_spawn_with_components(
        &mut self,
        mut components: Vec<ErasedComponent>,
    ) -> Result<Entity, EcsError> {
        if components.is_empty() {
            return Ok(self.new_entity_immediate());
        }
        for component in &components {
            (component.register_fn)(self);
        }
        self.expand_required_components(&mut components, std::iter::empty());
        let component_types = components
            .iter()
            .map(|component| component.type_id)
            .collect::<Vec<_>>();
        self.validate_unique_components(&component_types)?;
        let mut component_set = ComponentSet::new();
        for component in &components {
            component_set.insert(self.component_index[&component.type_id]);
        }
        self.validate_needed_components(&component_set)?;
        Ok(self.spawn_with_components_immediate(components))
    }

    /// Spawns an entity from erased components immediately.
    pub fn spawn_with_components(&mut self, components: Vec<ErasedComponent>) -> Entity {
        self.spawn_with_components_immediate(components)
    }

    pub(crate) fn spawn_with_components_immediate(
        &mut self,
        mut components: Vec<ErasedComponent>,
    ) -> Entity {
        if components.is_empty() {
            return self.new_entity_immediate();
        }
        for component in &components {
            (component.register_fn)(self);
        }
        self.expand_required_components(&mut components, std::iter::empty());
        let component_types = components
            .iter()
            .map(|component| component.type_id)
            .collect::<Vec<_>>();
        self.assert_valid_bundle_components(&component_types);
        if !self.validate_components_registered(&components) {
            return self.new_entity_immediate();
        }

        let mut component_set = ComponentSet::new();
        for component in &components {
            let index = self
                .component_index
                .get(&component.type_id)
                .copied()
                .unwrap_or_else(|| panic!("Component {:?} missing index", component.type_id));
            component_set.insert(index);
        }
        self.assert_valid_needed_components(&component_set);
        let archetype = self.ensure_archetype(component_set);
        let entity_id = self.allocate_entity_slot();
        let row = self.place_entity_in_archetype(entity_id, archetype);
        let mut inserted_types = Vec::new();
        let arch = self.archetypes.get_mut(archetype);
        for type_id in arch.types().to_vec() {
            let component = Self::take_last_component_of_type(&mut components, type_id)
                .unwrap_or_else(|| panic!("Bundle missing component {:?}", type_id));
            let col_idx = arch
                .column_id(type_id)
                .unwrap_or_else(|| panic!("Archetype missing column for {:?}", type_id));
            component.push(arch.column_mut(col_idx));
            inserted_types.push(type_id);
        }

        debug_assert!(
            arch.columns().iter().all(|col| col.len() == row + 1),
            "column length mismatch after spawn_with_components"
        );

        for type_id in inserted_types {
            self.mark_component_added_and_changed(entity_id, type_id);
        }

        entity_id
    }

    #[doc(hidden)]
    pub fn __try_spawn_bundle_typed<F>(
        &mut self,
        bundle_type: TypeId,
        component_types: &[TypeId],
        writer: F,
    ) -> Result<Entity, EcsError>
    where
        F: FnOnce(&mut [Column], &[usize], usize),
    {
        if component_types.is_empty() {
            return Ok(self.new_entity_immediate());
        }
        self.validate_unique_components(component_types)?;

        if !self.bundle_spawn_cache.contains_key(&bundle_type) {
            if !self.validate_type_ids_registered(component_types) {
                return Ok(self.new_entity_immediate());
            }

            let mut component_set = ComponentSet::new();
            for component_type in component_types {
                let index = self
                    .component_index
                    .get(component_type)
                    .copied()
                    .unwrap_or_else(|| panic!("Component {:?} missing index", component_type));
                component_set.insert(index);
            }

            self.validate_needed_components(&component_set)?;
            let archetype = self.ensure_archetype(component_set);
            let arch = self.archetypes.get(archetype);
            let mut column_indices = Vec::with_capacity(component_types.len());
            for component_type in component_types {
                let col_idx = arch
                    .column_id(*component_type)
                    .unwrap_or_else(|| panic!("Archetype missing column for {:?}", component_type));
                column_indices.push(col_idx.index());
            }

            self.bundle_spawn_cache.insert(
                bundle_type,
                BundleSpawnPlan {
                    archetype,
                    column_indices: Arc::from(column_indices),
                },
            );
        }

        let (archetype, column_indices_ptr, column_indices_len) = {
            let plan = self
                .bundle_spawn_cache
                .get(&bundle_type)
                .unwrap_or_else(|| panic!("bundle spawn plan unexpectedly missing"));
            (
                plan.archetype,
                plan.column_indices.as_ptr(),
                plan.column_indices.len(),
            )
        };

        let entity_id = self.allocate_entity_slot();
        let row = self.place_entity_in_archetype(entity_id, archetype);
        let arch = self.archetypes.get_mut(archetype);
        // SAFETY: bundle_spawn_cache is not mutated between pointer capture and use.
        let column_indices =
            unsafe { slice::from_raw_parts(column_indices_ptr, column_indices_len) };
        writer(arch.columns_mut(), column_indices, row);

        debug_assert!(
            arch.columns().iter().all(|col| col.len() == row + 1),
            "column length mismatch after __spawn_bundle_typed"
        );
        for type_id in component_types {
            self.mark_component_added_and_changed(entity_id, *type_id);
        }

        Ok(entity_id)
    }

    #[doc(hidden)]
    pub fn __spawn_bundle_typed_batch<T, F>(
        &mut self,
        bundle_type: TypeId,
        component_types: &[TypeId],
        bundles: Vec<T>,
        mut writer: F,
    ) -> Vec<Entity>
    where
        F: FnMut(&mut [Column], &[usize], usize, T),
    {
        if bundles.is_empty() {
            return Vec::new();
        }
        if component_types.is_empty() {
            return bundles
                .into_iter()
                .map(|_| self.new_entity_immediate())
                .collect();
        }
        self.assert_valid_bundle_components(component_types);

        if !self.bundle_spawn_cache.contains_key(&bundle_type) {
            if !self.validate_type_ids_registered(component_types) {
                return bundles
                    .into_iter()
                    .map(|_| self.new_entity_immediate())
                    .collect();
            }

            let mut component_set = ComponentSet::new();
            for component_type in component_types {
                let index = self
                    .component_index
                    .get(component_type)
                    .copied()
                    .unwrap_or_else(|| panic!("Component {:?} missing index", component_type));
                component_set.insert(index);
            }

            self.assert_valid_needed_components(&component_set);
            let archetype = self.ensure_archetype(component_set);
            let arch = self.archetypes.get(archetype);
            let mut column_indices = Vec::with_capacity(component_types.len());
            for component_type in component_types {
                let col_idx = arch
                    .column_id(*component_type)
                    .unwrap_or_else(|| panic!("Archetype missing column for {:?}", component_type));
                column_indices.push(col_idx.index());
            }

            self.bundle_spawn_cache.insert(
                bundle_type,
                BundleSpawnPlan {
                    archetype,
                    column_indices: Arc::from(column_indices),
                },
            );
        }

        let (archetype, column_indices_ptr, column_indices_len) = {
            let plan = self
                .bundle_spawn_cache
                .get(&bundle_type)
                .unwrap_or_else(|| panic!("bundle spawn plan unexpectedly missing"));
            (
                plan.archetype,
                plan.column_indices.as_ptr(),
                plan.column_indices.len(),
            )
        };

        let count = bundles.len();
        self.bump_population_generation();
        self.entities.reserve(count);
        self.generations.reserve(count);
        self.entity_locations.reserve(count);
        self.archetypes.get_mut(archetype).reserve_rows(count);

        let current_next_is_reusable = (self.next_id as usize) < self.entities.len()
            && self.entities[self.next_id as usize].is_none();
        let reusable_available =
            self.id_queue.size() as usize + usize::from(current_next_is_reusable);
        let reuse_count = reusable_available.min(count);

        let fresh_count = count - reuse_count;
        let fresh_start = self.entities.len() as u32;

        self.active_entities = self
            .active_entities
            .checked_add(count as u32)
            .expect("active_entities overflow");

        let fresh_end = fresh_start as usize + fresh_count;
        if fresh_end > self.generations.len() {
            self.generations.resize(fresh_end, 0);
        }
        if fresh_end > self.entity_locations.len() {
            self.entity_locations.resize(fresh_end, None);
        }

        let mut entities = Vec::with_capacity(count);
        let mut bundles = bundles.into_iter();
        // SAFETY: bundle_spawn_cache is not mutated between pointer capture and use.
        let column_indices =
            unsafe { slice::from_raw_parts(column_indices_ptr, column_indices_len) };
        let component_event_tick = self.component_event_tick;
        let arch = self.archetypes.get_mut(archetype);

        for _ in 0..reuse_count {
            let bundle = bundles
                .next()
                .unwrap_or_else(|| panic!("bundle iteration unexpectedly short"));
            let index = self.next_id;
            let slot = index as usize;
            let gen = self.generations[slot];
            let entity_id = Entity { index, gen };

            self.entities[slot] = Some(entity_id);
            let row = arch.push_entity(entity_id, component_event_tick);
            self.entity_locations[slot] = Some(EntityLocation {
                archetype,
                row,
                gen,
            });
            writer(arch.columns_mut(), column_indices, row, bundle);
            entities.push(entity_id);
            self.next_id = self
                .id_queue
                .dequeue()
                .unwrap_or_else(|| self.entities.len() as u32);
        }

        for i in 0..fresh_count {
            let bundle = bundles
                .next()
                .unwrap_or_else(|| panic!("bundle iteration unexpectedly short"));
            let index = fresh_start + i as u32;
            let slot = index as usize;
            let gen = self.generations[slot];
            let entity_id = Entity { index, gen };

            self.entities.push(Some(entity_id));
            let row = arch.push_entity(entity_id, component_event_tick);
            self.entity_locations[slot] = Some(EntityLocation {
                archetype,
                row,
                gen,
            });
            writer(arch.columns_mut(), column_indices, row, bundle);
            entities.push(entity_id);
        }

        if self.id_queue.is_empty() {
            self.next_id = self.entities.len() as u32;
        }

        for &entity in &entities {
            for type_id in component_types {
                self.mark_component_added_and_changed(entity, *type_id);
            }
        }

        entities
    }
}

#[cfg(test)]
mod tests {
    use super::Scene;
    use crate::{Component, ErasedComponent, RequiredComponents};
    use std::any::TypeId;

    #[derive(Component)]
    struct A;

    #[derive(Component)]
    struct B;

    #[derive(Component, PartialEq, Eq)]
    struct Value(i32);

    #[derive(Component)]
    struct Unregistered;

    #[derive(Component)]
    struct IncludeTag;

    #[derive(Component)]
    struct ExcludeTag;

    #[test]
    fn deregister_component_is_blocked_while_live_instances_exist() {
        let mut scene = Scene::new();
        scene.ensure_component::<A>();

        let e1 = scene.new_entity();
        scene.add_components(e1, A);

        scene.deregister_component::<A>();

        let e2 = scene.new_entity();
        scene.add_components(e2, A);

        assert!(scene.get_component::<A>(e1).is_some());
        assert!(scene.get_component::<A>(e2).is_some());
    }

    #[test]
    fn add_with_components_ignores_unregistered_components_without_panicking() {
        let mut scene = Scene::new();

        let entity = scene.new_entity();
        scene.add_with_components(entity, vec![ErasedComponent::new(Unregistered)]);

        assert!(scene.get_component::<Unregistered>(entity).is_none());
    }

    #[test]
    #[should_panic(expected = "query called with duplicate component types")]
    fn query_mut_pair_rejects_identical_component_types() {
        let mut scene = Scene::new();
        scene.ensure_component::<A>();

        let entity = scene.new_entity();
        scene.add_components(entity, A);

        let _ = scene.query_mut::<(&mut A, &mut A), ()>();
    }

    #[test]
    fn query_cache_budget_evicts_least_recently_used_plans() {
        use crate::query::QueryId;

        let mut scene = Scene::new();
        scene.spawn((A, B, Value(7)));
        let a = QueryId::of::<&A, ()>();
        let b = QueryId::of::<&B, ()>();
        let value = QueryId::of::<&Value, ()>();
        assert_eq!(scene.query::<&A, ()>().count(), 1);
        let one_plan = scene.query_cache_usage();
        assert!(one_plan > 0);
        scene.set_query_cache_budget(one_plan * 2);
        assert_eq!(scene.query::<&B, ()>().count(), 1);
        assert_eq!(scene.query_cache_usage(), one_plan * 2);
        assert_eq!(scene.query::<&A, ()>().count(), 1);
        assert_eq!(scene.query::<&Value, ()>().count(), 1);
        assert!(scene.cached_query(a).is_some());
        assert!(scene.cached_query(b).is_none());
        assert!(scene.cached_query(value).is_some());
        scene.set_query_cache_budget(one_plan - 1);
        assert_eq!(scene.query_cache_usage(), 0);
        assert_eq!(scene.query::<&A, ()>().count(), 1);
        assert_eq!(scene.query_cache_usage(), 0);
        scene.set_query_cache_budget(0);
        assert_eq!(scene.query::<&A, ()>().count(), 1);
        assert_eq!(scene.query_cache_usage(), 0);
        scene.set_query_cache_budget(one_plan);
        assert_eq!(scene.query::<&A, ()>().count(), 1);
        assert_eq!(scene.query_cache_usage(), one_plan);
    }

    #[test]
    fn query_state_refreshes_storage_and_remains_independent_of_scene_cache() {
        use crate::{QueryState, With};

        let mut scene = Scene::new();
        scene.set_query_cache_budget(0);
        let mut state = QueryState::<&Value, With<A>>::new(&scene);
        assert_eq!(state.query(&scene).count(), 0);
        let first = scene.spawn((Value(7), A));
        assert_eq!(state.query(&scene).map(|value| value.0).sum::<i32>(), 7);
        let second = scene.spawn((Value(11), A, B));
        assert_eq!(state.query(&scene).map(|value| value.0).sum::<i32>(), 18);
        scene.despawn(first);
        assert_eq!(state.query(&scene).map(|value| value.0).sum::<i32>(), 11);
        scene.despawn(second);
        scene.deregister_component::<Value>();
        assert_eq!(state.query(&scene).count(), 0);
        scene.spawn((A, Value(13)));
        assert_eq!(state.query(&scene).next().map(|value| value.0), Some(13));
        assert_eq!(scene.query_cache_usage(), 0);
    }

    #[test]
    fn query_count_cache_updates_after_population_changes() {
        use crate::{QueryState, With};

        let mut scene = Scene::new();
        let first = scene.spawn(Value(1));
        let second = scene.spawn((Value(2), A));
        let mut state = QueryState::<&Value, With<A>>::new(&scene);
        assert_eq!(state.query(&scene).count(), 1);
        assert_eq!(scene.query::<&Value, With<A>>().count(), 1);
        scene.add_components(first, A);
        assert_eq!(state.query(&scene).count(), 2);
        assert_eq!(scene.query::<&Value, With<A>>().count(), 2);
        scene.remove_component::<A>(second);
        assert_eq!(state.query(&scene).count(), 1);
        assert_eq!(scene.query::<&Value, With<A>>().count(), 1);
        scene.spawn_batch(vec![(Value(3), A), (Value(4), A)]);
        assert_eq!(state.query(&scene).count(), 3);
        scene.despawn(first);
        assert_eq!(state.query(&scene).count(), 2);
        assert_eq!(scene.query::<&Value, With<A>>().count(), 2);
        let mut query = state.query(&scene);
        assert!(query.next().is_some());
        assert_eq!(query.count(), 1);
    }

    #[test]
    fn query_direct_mutable_cursor_preserves_references_across_archetypes() {
        use crate::{Entity, QueryState};

        let mut scene = Scene::new();
        scene.set_component_event_tick(1);
        let first = scene.spawn(Value(1));
        let second = scene.spawn((Value(2), A));
        let mut state = QueryState::<(Entity, &mut Value)>::new(&scene);
        scene.set_component_event_tick(2);
        let mut query = state.query_mut(&mut scene);
        assert_eq!(query.size_hint(), (2, Some(2)));
        let (first_entity, first_value) = query.next().unwrap();
        let (second_entity, second_value) = query.next().unwrap();
        assert!(query.next().is_none());
        first_value.0 += 10;
        second_value.0 += 10;
        drop(query);
        assert_ne!(first_entity, second_entity);
        assert_eq!(scene.get_component::<Value>(first).unwrap().0, 11);
        assert_eq!(scene.get_component::<Value>(second).unwrap().0, 12);
        assert!(scene.component_changed_since::<Value>(first, 1));
        assert!(scene.component_changed_since::<Value>(second, 1));
    }

    #[test]
    fn query_direct_mutable_cursor_binds_optional_writes_and_amounts() {
        use crate::{Amount, Entity, QueryState};

        let mut scene = Scene::new();
        scene.set_component_event_tick(1);
        scene.ensure_component::<A>();
        let without = scene.spawn(Value(1));
        let with = scene.spawn((Value(2), A));
        let mut state = QueryState::<(Option<&mut A>, Amount<&A>, Entity, &mut Value)>::new(&scene);
        scene.set_component_event_tick(2);

        let count = state
            .query_mut(&mut scene)
            .fold(0, |count, (tag, amount, entity, value)| {
                assert_eq!(tag.is_some(), entity == with);
                assert_eq!(amount, usize::from(entity == with));
                value.0 += 10;
                count + 1
            });
        assert_eq!(count, 2);
        assert_eq!(scene.get_component::<Value>(without).unwrap().0, 11);
        assert_eq!(scene.get_component::<Value>(with).unwrap().0, 12);
        assert!(scene.component_changed_since::<A>(with, 1));
        assert!(scene.component_changed_since::<Value>(without, 1));
        assert!(scene.component_changed_since::<Value>(with, 1));
    }

    #[test]
    fn query_mutable_cursor_updates_only_visited_change_chunks() {
        use crate::{Changed, Modified, Range};

        let mut scene = Scene::new();
        scene.set_component_event_tick(1);
        scene.spawn_batch((0..600).map(Value).collect());

        scene.set_component_event_tick(2);
        assert_eq!(scene.query_mut::<&mut Value, ()>().take(300).count(), 300);
        assert_eq!(
            scene.query::<&Value, Changed<Value>>().baseline_tick(1).count(),
            300
        );

        scene.set_component_event_tick(3);
        assert_eq!(
            scene
                .query_mut::<Range<&mut Value, 260, 265>, ()>()
                .fold(0, |count, _| count + 1),
            5
        );
        assert_eq!(
            scene.query::<&Value, Modified<Value>>().baseline_tick(2).count(),
            5
        );
    }

    #[test]
    fn query_mutable_fold_marks_only_visited_rows_on_panic() {
        use crate::Changed;
        use std::panic::{catch_unwind, AssertUnwindSafe};

        let mut scene = Scene::new();
        scene.set_component_event_tick(1);
        scene.spawn_batch((0..600).map(Value).collect());
        scene.set_component_event_tick(2);

        let result = catch_unwind(AssertUnwindSafe(|| {
            let mut query = scene.query_mut::<&mut Value, ()>();
            for _ in 0..250 {
                query.next().unwrap();
            }
            query.fold(0, |count, _| {
                assert!(count < 12, "stop after entering the second chunk");
                count + 1
            });
        }));
        assert!(result.is_err());
        assert_eq!(
            scene.query::<&Value, Changed<Value>>().baseline_tick(1).count(),
            263
        );

        scene.set_component_event_tick(3);
        let mut query = scene.query_mut::<&mut Value, ()>();
        query.next().unwrap();
        assert_eq!(query.count(), 599);
        assert_eq!(
            scene.query::<&Value, Changed<Value>>().baseline_tick(2).count(),
            600
        );
    }

    #[test]
    fn query_state_rebuilds_for_another_scene_with_matching_generations() {
        use crate::QueryState;

        let mut first = Scene::new();
        first.spawn((Value(7), A));
        let mut second = Scene::new();
        second.spawn((B, A));
        assert_eq!(
            first.query_structure_state(),
            second.query_structure_state()
        );
        let mut state = QueryState::<&Value>::new(&first);
        assert_eq!(state.query(&first).next().map(|value| value.0), Some(7));
        assert_eq!(state.query(&second).count(), 0);
        assert_eq!(state.query(&first).next().map(|value| value.0), Some(7));
    }

    #[test]
    fn query_state_supports_mutable_fetches_and_temporal_filters() {
        use crate::{Changed, Entity, QueryState, Take};

        let mut scene = Scene::new();
        scene.set_component_event_tick(1);
        let first = scene.spawn((Value(7), A));
        scene.spawn(Value(11));
        let mut state = QueryState::<(Entity, &mut Value, Option<&A>)>::new(&scene);
        let mut changed = QueryState::<Take<&Value, 1>, Changed<Value>>::new(&scene);
        scene.set_component_event_tick(2);
        for (entity, value, tag) in state.query_mut(&mut scene) {
            if entity == first {
                assert!(tag.is_some());
                value.0 += 1;
            }
        }
        assert!(scene.component_changed_since::<Value>(first, 1));
        assert_eq!(changed.query(&scene).baseline_tick(1).count(), 1);
        assert_eq!(scene.get_component::<Value>(first).unwrap().0, 8);
    }

    #[test]
    fn query_includes_entity_id_for_read_tuples() {
        let mut scene = Scene::new();
        scene.ensure_component::<Value>();

        let e = scene.new_entity();
        scene.add_components(e, Value(42));

        let mut iter = scene.query::<(crate::Entity, &Value), ()>();
        let (entity, value) = iter.next().expect("expected one result");
        assert_eq!(entity, e);
        assert_eq!(value.0, 42);
        assert!(iter.next().is_none());
    }

    #[test]
    fn shared_query_preserves_cursor_across_archetypes() {
        let mut scene = Scene::new();
        let empty = scene.spawn((Value(0), IncludeTag));
        scene.spawn(Value(1));
        scene.spawn(Value(2));
        scene.spawn((Value(3), A));
        scene.despawn(empty);

        let expected: Vec<_> = scene
            .query_mut::<&Value, ()>()
            .map(|value| value.0)
            .collect();
        assert_eq!(expected.len(), 3);

        let mut query = scene.query::<&Value, ()>();
        assert_eq!(query.size_hint(), (3, Some(3)));
        assert_eq!(query.next().map(|value| value.0), Some(expected[0]));
        assert_eq!(query.size_hint(), (2, Some(2)));
        let rest = query.baseline_tick(10).fold(Vec::new(), |mut rows, value| {
            rows.push(value.0);
            rows
        });
        assert_eq!(rest, expected[1..]);

        let mut query = scene.query::<&Value, ()>();
        assert!(query.next().is_some());
        assert_eq!(query.count(), 2);

        let mut query = scene.query::<&Value, ()>();
        assert_eq!(
            query.by_ref().map(|value| value.0).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(query.size_hint(), (0, Some(0)));
        assert!(query.next().is_none());
    }

    #[test]
    fn shared_query_advances_zero_sized_and_optional_columns() {
        use crate::{Amount, Entity};

        let mut scene = Scene::new();
        let first = scene.spawn((A, Value(1)));
        let second = scene.spawn((A, Value(2)));
        let third = scene.spawn(A);
        let expected = [(first, Some(1), 1), (second, Some(2), 1), (third, None, 1)];

        let mut query = scene.query::<(Entity, &A, Option<&Value>, Amount<&A>), ()>();
        let collect = |(entity, _, value, amount): (Entity, &A, Option<&Value>, usize)| {
            (entity, value.map(|value| value.0), amount)
        };
        assert_eq!(query.size_hint(), (3, Some(3)));
        assert_eq!(query.next().map(collect), Some(expected[0]));
        assert_eq!(query.size_hint(), (2, Some(2)));
        assert_eq!(query.map(collect).collect::<Vec<_>>(), expected[1..]);

        let mut query = scene.query::<(Entity, &A, Option<&Value>, Amount<&A>), ()>();
        assert_eq!(
            std::iter::from_fn(|| query.next().map(collect)).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(query.size_hint(), (0, Some(0)));
    }

    #[test]
    fn query_mut_includes_entity_id_for_write_tuples() {
        let mut scene = Scene::new();
        scene.ensure_component::<Value>();

        let e = scene.new_entity();
        scene.add_components(e, Value(7));

        let mut iter = scene.query_mut::<(crate::Entity, &mut Value), ()>();
        let (entity, value) = iter.next().expect("expected one result");
        assert_eq!(entity, e);
        value.0 = 11;
        assert!(iter.next().is_none());

        assert_eq!(scene.get_component::<Value>(e).map(|v| v.0), Some(11));
    }

    #[test]
    fn add_component_moves_entity_between_archetypes_and_preserves_swapped_entity_location() {
        let mut scene = Scene::new();
        scene.ensure_component::<Value>();
        scene.ensure_component::<B>();

        let e1 = scene.new_entity();
        let e2 = scene.new_entity();
        scene.add_components(e1, Value(10));
        scene.add_components(e2, Value(20));

        scene.add_components(e1, B);

        assert_eq!(scene.get_component::<Value>(e1).map(|v| v.0), Some(10));
        assert!(scene.get_component::<B>(e1).is_some());
        assert_eq!(scene.get_component::<Value>(e2).map(|v| v.0), Some(20));
        assert!(scene.get_component::<B>(e2).is_none());
    }

    #[test]
    fn remove_components_moves_entity_between_archetypes_and_preserves_remaining_components() {
        let mut scene = Scene::new();
        scene.ensure_component::<A>();
        scene.ensure_component::<B>();
        scene.ensure_component::<Value>();

        let entity = scene.new_entity();
        scene.add_components(entity, (A, B, Value(10)));
        scene.add_components(entity, (B, Value(10)));

        scene.remove_components::<(A, B)>(entity);

        assert!(scene.get_component::<A>(entity).is_none());
        assert!(scene.get_component::<B>(entity).is_none());
        assert_eq!(
            scene.get_component::<Value>(entity).map(|value| value.0),
            Some(10)
        );
    }

    #[test]
    fn query_counts_duplicate_filter_targets_once() {
        let mut scene = Scene::new();
        let entity = scene.spawn((A, B));
        assert_eq!(
            scene
                .query::<crate::Entity, crate::ExactlyOf<(B, A, B, A), 2>>()
                .collect::<Vec<_>>(),
            vec![entity]
        );
    }

    #[test]
    fn query_rebase_keeps_unvisited_archetypes_and_recomputes_row_rank() {
        use crate::{Changed, Entity, Range};

        let mut scene = Scene::new();
        scene.set_component_event_tick(5);
        scene.spawn((Value(1), A));
        let current = scene.spawn((Value(2), A));
        let later = scene.spawn(Value(3));
        scene.set_component_event_tick(8);
        scene.get_component_mut::<Value>(current).unwrap().0 += 1;

        let mut all = scene.query::<Entity, Changed<Value>>().baseline_tick(6);
        assert_eq!(all.next(), Some(current));
        assert_eq!(all.baseline_tick(4).collect::<Vec<_>>(), [later]);

        let mut ranged = scene
            .query::<(Entity, Range<&Value, 0, 2>), Changed<Value>>()
            .baseline_tick(6);
        assert_eq!(ranged.next().map(|(entity, _)| entity), Some(current));
        assert!(ranged.baseline_tick(4).next().is_none());
    }

    #[test]
    fn temporal_row_selection_marks_only_fetched_rows() {
        use crate::{Changed, Entity, Range, Spawned};

        let mut scene = Scene::new();
        scene.set_component_event_tick(5);
        scene.spawn(Value(1));
        let selected = scene.spawn(Value(2));
        scene.spawn(Value(3));
        scene.set_component_event_tick(8);

        assert_eq!(
            scene
                .query_mut::<Range<&mut Value, 1, 2>, Spawned>()
                .baseline_tick(4)
                .count(),
            1
        );
        assert_eq!(
            scene
                .query::<Entity, Changed<Value>>()
                .baseline_tick(5)
                .collect::<Vec<_>>(),
            [selected]
        );
    }

    #[test]
    fn concrete_alias_membership_agrees_across_projection_and_filter_scopes() {
        use crate::{Amount, Entity, First, Last, QueryTargets, Take, With};

        struct Alias(Value, Option<Value>);

        impl Component for Alias {
            fn register_query_targets(targets: &mut QueryTargets) {
                unsafe fn cast_ref(value: *const u8, output: *mut ()) {
                    let alias = unsafe { &*value.cast::<Alias>() };
                    let value = alias.1.as_ref().unwrap_or(&alias.0);
                    unsafe { output.cast::<*const Value>().write(value) };
                }

                unsafe fn cast_mut(value: *mut u8, output: *mut ()) {
                    let alias = unsafe { &mut *value.cast::<Alias>() };
                    let value = alias.1.as_mut().unwrap_or(&mut alias.0);
                    unsafe { output.cast::<*mut Value>().write(value) };
                }

                targets.register::<Value>(cast_ref, cast_mut);
            }
        }

        let mut scene = Scene::new();
        let both = scene.spawn((Value(11), Alias(Value(22), None), A));
        scene.spawn((Value(33), A));
        assert_eq!(scene.query::<Entity, With<Value>>().count(), 2);
        let mut values: Vec<_> = scene
            .query::<(&A, &Value), ()>()
            .map(|(_, value)| value.0)
            .collect();
        values.sort_unstable();
        assert_eq!(values, [11, 22, 33]);
        assert_eq!(scene.query::<First<&Value>, ()>().count(), 2);
        assert_eq!(
            scene
                .query::<(Take<Entity, 1>, &Value, Last<Amount<&Value>>), ()>()
                .map(|(entity, value, amount)| (entity, value.0, amount))
                .collect::<Vec<_>>(),
            [(both, 22, 2)]
        );

        scene.spawn((Value(44), Alias(Value(55), Some(Value(66))), A));
        assert_eq!(
            scene.query::<&Value, ()>().map(|value| value.0).sum::<i32>(),
            11 + 22 + 33 + 44 + 66
        );

        trait Marker: Component {}

        #[derive(Component)]
        #[query_as(Marker)]
        struct Tagged;

        impl Marker for Tagged {}

        scene.spawn((Tagged, Alias(Value(70), None)));
        scene.spawn((Tagged, Alias(Value(80), Some(Value(90)))));
        let mut state = crate::QueryState::<(&dyn Marker, &Value)>::new(&scene);
        let mut query = state.query(&scene);
        assert_eq!(query.next().map(|(_, value)| value.0), Some(70));
        assert_eq!(query.map(|(_, value)| value.0).sum::<i32>(), 90);

        struct WideAlias {
            value: Value,
            _padding: [u64; 3],
        }

        impl Component for WideAlias {
            fn register_query_targets(targets: &mut QueryTargets) {
                unsafe fn cast_ref(value: *const u8, output: *mut ()) {
                    let alias = unsafe { &*value.cast::<WideAlias>() };
                    unsafe { output.cast::<*const Value>().write(&alias.value) };
                }

                unsafe fn cast_mut(value: *mut u8, output: *mut ()) {
                    let alias = unsafe { &mut *value.cast::<WideAlias>() };
                    unsafe { output.cast::<*mut Value>().write(&mut alias.value) };
                }

                unsafe { targets.register_contiguous::<Value>(cast_ref, cast_mut) };
            }
        }

        let mut scene = Scene::new();
        scene.spawn((Tagged, WideAlias { value: Value(7), _padding: [1, 2, 3] }));
        scene.spawn((Tagged, WideAlias { value: Value(11), _padding: [4, 5, 6] }));
        let mut state = crate::QueryState::<(&dyn Marker, &Value)>::new(&scene);
        assert_eq!(state.query(&scene).map(|(_, value)| value.0).sum::<i32>(), 18);
        let mut query = state.query(&scene);
        assert_eq!(query.next().map(|(_, value)| value.0), Some(7));
        assert_eq!(query.next().map(|(_, value)| value.0), Some(11));
        assert!(query.next().is_none());
    }

    #[test]
    fn query_trait_fold_preserves_order_and_marks_mutable_components() {
        use crate::QueryTargets;

        trait Counter: Component {
            fn value(&self) -> u64;
            fn increment(&mut self);
        }

        #[derive(Component)]
        #[query_as(Counter)]
        struct Small(u64);

        impl Counter for Small {
            fn value(&self) -> u64 {
                self.0
            }

            fn increment(&mut self) {
                self.0 += 1;
            }
        }

        #[derive(Component)]
        #[query_as(Counter)]
        struct Wide([u64; 3]);

        impl Counter for Wide {
            fn value(&self) -> u64 {
                self.0[2]
            }

            fn increment(&mut self) {
                self.0[2] += 1;
            }
        }

        let mut scene = Scene::new();
        scene.set_component_event_tick(1);
        let first = scene.spawn((Small(10), Wide([0, 0, 20])));
        let second = scene.spawn((Small(30), Wide([0, 0, 40])));
        let expected: Vec<_> = std::iter::from_fn({
            let mut query = scene.query::<&dyn Counter, ()>();
            move || query.next().map(Counter::value)
        })
        .collect();
        assert_eq!(expected.len(), 4);

        let mut retained = crate::QueryState::<&dyn Counter>::new(&scene);
        assert_eq!(
            retained
                .query(&scene)
                .map(Counter::value)
                .collect::<Vec<_>>(),
            expected
        );
        let mut query = scene.query::<&dyn Counter, ()>();
        assert_eq!(query.next().map(Counter::value), Some(expected[0]));
        assert_eq!(query.count(), 3);
        scene.set_component_event_tick(2);
        let mut query = scene.query_mut::<&mut dyn Counter, ()>();
        let prefix = query.next().unwrap();
        let mut visited = vec![prefix.value()];
        query.for_each(|counter| {
            visited.push(counter.value());
            counter.increment();
        });
        prefix.increment();

        assert_eq!(visited, expected);
        assert_eq!(
            scene
                .query::<&dyn Counter, ()>()
                .map(Counter::value)
                .sum::<u64>(),
            expected.iter().sum::<u64>() + 4
        );
        for entity in [first, second] {
            assert!(scene.component_changed_since::<Small>(entity, 1));
            assert!(scene.component_changed_since::<Wide>(entity, 1));
        }

        scene.remove_component::<Small>(first);
        scene.remove_component::<Small>(second);
        scene.deregister_component::<Small>();
        scene.spawn((A, Wide([0, 0, 50])));
        let mut values: Vec<_> = scene
            .query::<&dyn Counter, ()>()
            .map(Counter::value)
            .collect();
        values.sort_unstable();
        assert_eq!(values, [21, 41, 50]);
        let mut retained_values: Vec<_> = retained.query(&scene).map(Counter::value).collect();
        retained_values.sort_unstable();
        assert_eq!(retained_values, values);
    }

    #[test]
    fn query_intersects_concrete_projection_and_filter_requirements() {
        use crate::{Entity, Or, With, Without};

        struct Tag<const N: usize>;
        impl<const N: usize> Component for Tag<N> {}

        let mut scene = Scene::new();
        scene.ensure_component::<IncludeTag>();
        let first = scene.spawn((A, B, Value(1)));
        scene.spawn((A, Value(2)));
        scene.spawn((A, B, ExcludeTag, Value(3)));
        let second = scene.spawn((A, B, Value(4)));

        type Filters = (With<A>, With<B>, Without<ExcludeTag>);
        let entities = |scene: &Scene| scene.query::<Entity, Filters>().collect::<Vec<_>>();
        assert_eq!(entities(&scene), [first, second]);
        assert_eq!(
            scene
                .query::<&Value, Filters>()
                .map(|value| value.0)
                .collect::<Vec<_>>(),
            [1, 4]
        );
        assert_eq!(
            scene
                .query::<Entity, (
                    With<A>,
                    Without<ExcludeTag>,
                    Or<(With<B>, With<IncludeTag>)>
                )>()
                .collect::<Vec<_>>(),
            [first, second]
        );

        let make_tag: [fn() -> ErasedComponent; 7] = [
            || ErasedComponent::new(Tag::<0>),
            || ErasedComponent::new(Tag::<1>),
            || ErasedComponent::new(Tag::<2>),
            || ErasedComponent::new(Tag::<3>),
            || ErasedComponent::new(Tag::<4>),
            || ErasedComponent::new(Tag::<5>),
            || ErasedComponent::new(Tag::<6>),
        ];
        for mask in 1..128 {
            scene.spawn_with_components(
                make_tag
                    .iter()
                    .enumerate()
                    .filter(|(bit, _)| mask & (1 << bit) != 0)
                    .map(|(_, make)| make())
                    .collect(),
            );
        }
        let third = scene.spawn((A, B, Tag::<0>, Value(5)));
        assert_eq!(entities(&scene), [first, second, third]);
    }

    #[test]
    fn query_with_and_without_filters_entities() {
        let mut scene = Scene::new();
        scene.ensure_component::<Value>();
        scene.ensure_component::<IncludeTag>();
        scene.ensure_component::<ExcludeTag>();

        let keep = scene.new_entity();
        scene.add_components(keep, Value(10));
        scene.add_components(keep, IncludeTag);

        let filtered_out = scene.new_entity();
        scene.add_components(filtered_out, Value(20));
        scene.add_components(filtered_out, IncludeTag);
        scene.add_components(filtered_out, ExcludeTag);

        let values: Vec<i32> = scene
            .query::<&Value, (crate::With<IncludeTag>, crate::Without<ExcludeTag>)>()
            .map(|v| v.0)
            .collect();

        assert_eq!(values, vec![10]);
    }

    #[test]
    fn query_with_all_and_without_all_filters_entities() {
        let mut scene = Scene::new();
        scene.ensure_component::<Value>();
        scene.ensure_component::<IncludeTag>();
        scene.ensure_component::<ExcludeTag>();
        scene.ensure_component::<B>();

        let keep = scene.new_entity();
        scene.add_components(keep, Value(10));
        scene.add_components(keep, IncludeTag);

        let filtered_out = scene.new_entity();
        scene.add_components(filtered_out, Value(20));
        scene.add_components(filtered_out, IncludeTag);
        scene.add_components(filtered_out, ExcludeTag);
        scene.add_components(filtered_out, B);

        let values: Vec<i32> = scene
            .query::<&Value, (crate::With<IncludeTag>, crate::WithoutAny<(ExcludeTag, B)>)>()
            .map(|v| v.0)
            .collect();

        assert_eq!(values, vec![10]);
    }

    #[test]
    fn query_with_any_filters_entities() {
        let mut scene = Scene::new();
        scene.ensure_component::<Value>();
        scene.ensure_component::<IncludeTag>();
        scene.ensure_component::<B>();

        let include = scene.new_entity();
        scene.add_components(include, Value(10));
        scene.add_components(include, IncludeTag);

        let b_only = scene.new_entity();
        scene.add_components(b_only, Value(20));
        scene.add_components(b_only, B);

        let neither = scene.new_entity();
        scene.add_components(neither, Value(30));

        let values: Vec<i32> = scene
            .query::<&Value, crate::WithAny<(IncludeTag, B)>>()
            .map(|v| v.0)
            .collect();

        assert_eq!(values, vec![10, 20]);
    }

    #[test]
    fn query_without_any_filters_entities() {
        let mut scene = Scene::new();
        scene.ensure_component::<Value>();
        scene.ensure_component::<ExcludeTag>();
        scene.ensure_component::<B>();

        let keep = scene.new_entity();
        scene.add_components(keep, Value(10));

        let exclude_tag = scene.new_entity();
        scene.add_components(exclude_tag, Value(20));
        scene.add_components(exclude_tag, ExcludeTag);

        let exclude_b = scene.new_entity();
        scene.add_components(exclude_b, Value(30));
        scene.add_components(exclude_b, B);

        let values: Vec<i32> = scene
            .query::<&Value, crate::WithoutAny<(ExcludeTag, B)>>()
            .map(|v| v.0)
            .collect();

        assert_eq!(values, vec![10]);
    }

    #[test]
    fn query_with_and_without_same_tag_is_empty() {
        let mut scene = Scene::new();
        scene.ensure_component::<Value>();
        scene.ensure_component::<IncludeTag>();

        let entity = scene.new_entity();
        scene.add_components(entity, Value(1));
        scene.add_components(entity, IncludeTag);

        let mut iter =
            scene.query::<&Value, (crate::With<IncludeTag>, crate::Without<IncludeTag>)>();

        assert!(iter.next().is_none());
    }

    #[test]
    fn component_change_tracking_uses_component_event_tick() {
        let mut scene = Scene::new();
        scene.ensure_component::<Value>();

        scene.set_component_event_tick(10);
        let entity = scene.new_entity();
        scene.add_components(entity, Value(1));
        assert!(scene.component_added_since::<Value>(entity, 9));
        assert!(scene.component_changed_since::<Value>(entity, 9));
        assert!(!scene.component_changed_since::<Value>(entity, 10));

        scene.set_component_event_tick(15);
        if let Some(value) = scene.get_component_mut::<Value>(entity) {
            value.0 = 2;
        }
        assert!(scene.component_changed_since::<Value>(entity, 10));
    }

    #[test]
    fn removed_since_tracks_component_removals() {
        let mut scene = Scene::new();
        scene.ensure_component::<Value>();

        let entity = scene.new_entity();
        scene.set_component_event_tick(3);
        scene.add_components(entity, Value(1));
        scene.set_component_event_tick(7);
        scene.remove_component::<Value>(entity);

        let removed = scene.removed_since::<Value>(5);
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].entity, entity);
        assert_eq!(removed[0].component_type, TypeId::of::<Value>());
    }

    #[test]
    fn query_mut_marks_component_changed() {
        let mut scene = Scene::new();
        scene.ensure_component::<Value>();

        let entity = scene.new_entity();
        scene.set_component_event_tick(10);
        scene.add_components(entity, Value(1));

        scene.set_component_event_tick(20);
        {
            let mut iter = scene.query_mut::<&mut Value, ()>();
            let _ = iter.next();
        }

        assert!(scene.component_changed_since::<Value>(entity, 10));
    }

    #[test]
    fn query_mut_marks_only_mutable_fetches() {
        let mut scene = Scene::new();
        scene.ensure_component::<Value>();
        scene.ensure_component::<A>();

        let entity = scene.new_entity();
        scene.set_component_event_tick(10);
        scene.add_components(entity, Value(1));
        scene.add_components(entity, A);

        scene.set_component_event_tick(30);
        {
            let mut iter = scene.query_mut::<(&Value, &mut A), ()>();
            let _ = iter.next();
        }

        assert!(!scene.component_changed_since::<Value>(entity, 10));
        assert!(scene.component_changed_since::<A>(entity, 10));
    }

    #[test]
    fn temporal_query_filters_use_default_query_since_tick() {
        let mut scene = Scene::new();
        scene.ensure_component::<Value>();

        let entity = scene.new_entity();
        scene.set_component_event_tick(5);
        scene.add_components(entity, Value(1));

        scene.set_default_query_since_tick(4);
        let added_count = scene.query::<&Value, crate::Added<Value>>().count();
        assert_eq!(added_count, 1);

        scene.set_component_event_tick(9);
        if let Some(value) = scene.get_component_mut::<Value>(entity) {
            value.0 = 2;
        }

        let changed_count = scene.query::<&Value, crate::Changed<Value>>().count();
        assert_eq!(changed_count, 1);
    }

    #[test]
    fn query_optional_read_fetches_return_none_when_component_is_missing() {
        let mut scene = Scene::new();
        scene.ensure_component::<Value>();
        scene.ensure_component::<A>();

        let with_a = scene.new_entity();
        scene.add_components(with_a, Value(1));
        scene.add_components(with_a, A);

        let without_a = scene.new_entity();
        scene.add_components(without_a, Value(2));

        let results: Vec<(i32, bool)> = scene
            .query::<(&Value, Option<&A>), ()>()
            .map(|(value, maybe_a)| (value.0, maybe_a.is_some()))
            .collect();

        assert_eq!(results.len(), 2);
        assert!(results.contains(&(1, true)));
        assert!(results.contains(&(2, false)));
    }

    #[test]
    fn query_nested_optional_selectors_preserve_missing_values_and_later_slots() {
        let mut scene = Scene::new();
        scene.ensure_component::<A>();
        scene.ensure_component::<Value>();
        scene.spawn((A, Value(1)));
        scene.spawn(Value(2));

        let collect =
            |(a, value): (Option<Option<&A>>, &Value)| (value.0, a.map(|inner| inner.is_some()));
        let expected = [(1, Some(true)), (2, None)];

        let mut outside: Vec<_> = scene
            .query::<(crate::Take<Option<Option<&A>>, 2>, &Value), ()>()
            .map(collect)
            .collect();
        outside.sort_unstable();
        assert_eq!(outside, expected);

        let mut inside: Vec<_> = scene
            .query::<(Option<crate::Take<Option<&A>, 2>>, &Value), ()>()
            .map(collect)
            .collect();
        inside.sort_unstable();
        assert_eq!(inside, expected);
    }

    #[test]
    fn query_optional_write_fetches_do_not_mark_missing_components_as_changed() {
        let mut scene = Scene::new();
        scene.ensure_component::<Value>();
        scene.ensure_component::<A>();

        let with_a = scene.new_entity();
        scene.set_component_event_tick(1);
        scene.add_components(with_a, Value(1));
        scene.add_components(with_a, A);

        let without_a = scene.new_entity();
        scene.add_components(without_a, Value(2));

        scene.set_component_event_tick(10);
        scene
            .query_mut::<(&Value, Option<&mut A>), ()>()
            .for_each(|(_value, maybe_a)| {
                if let Some(a) = maybe_a {
                    *a = A;
                }
            });

        assert!(scene.component_changed_since::<A>(with_a, 1));
        assert!(!scene.component_changed_since::<A>(without_a, 1));
    }
}
