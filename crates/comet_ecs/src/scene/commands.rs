use super::*;

impl Scene {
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
}
