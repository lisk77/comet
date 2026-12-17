use crate::component_changes::{ComponentChangeColumn, ComponentChangeState};
use crate::component_set::ComponentSet;
use crate::query_target_registry::QueryTargetRegistry;
use crate::structural_id::{ArchetypeId, ColumnId, ComponentId, TraitId, TraitImplId};
use crate::{Entity, Tick};
use comet_structs::Column;
use std::alloc::Layout;
use std::any::TypeId;
use std::collections::HashMap;

const DEFAULT_ARCHETYPE_CAPACITY: usize = 64;

#[derive(Clone)]
pub struct ComponentInfo {
    pub type_id: TypeId,
    pub type_name: &'static str,
    pub layout: Layout,
    pub drop_fn: unsafe fn(*mut u8),
}

#[derive(Clone, Copy)]
pub(crate) struct TraitCandidate {
    pub(crate) column: ColumnId,
    pub(crate) implementation: TraitImplId,
}

pub struct Archetype {
    set: ComponentSet,
    types: Vec<TypeId>,
    trait_candidates: Vec<(TraitId, Box<[TraitCandidate]>)>,
    type_to_column: HashMap<TypeId, ColumnId>,
    add_edges: HashMap<TypeId, ArchetypeId>,
    remove_edges: HashMap<TypeId, ArchetypeId>,
    entities: Vec<Entity>,
    columns: Vec<Column>,
    component_change_state: Vec<ComponentChangeColumn>,
}

impl Archetype {
    pub fn new(
        set: ComponentSet,
        types: Vec<TypeId>,
        columns: Vec<Column>,
        trait_candidates: Vec<(TraitId, Box<[TraitCandidate]>)>,
    ) -> Self {
        let type_to_column = types
            .iter()
            .enumerate()
            .map(|(index, type_id)| (*type_id, ColumnId::new(index)))
            .collect();
        let component_change_state = columns
            .iter()
            .map(|_| ComponentChangeColumn::with_capacity(DEFAULT_ARCHETYPE_CAPACITY))
            .collect();
        Self {
            set,
            types,
            trait_candidates,
            type_to_column,
            add_edges: HashMap::new(),
            remove_edges: HashMap::new(),
            entities: Vec::with_capacity(DEFAULT_ARCHETYPE_CAPACITY),
            columns,
            component_change_state,
        }
    }

    pub fn set(&self) -> &ComponentSet {
        &self.set
    }

    pub fn types(&self) -> &[TypeId] {
        &self.types
    }

    pub(crate) fn trait_candidates(&self, trait_id: TraitId) -> &[TraitCandidate] {
        self.trait_candidates
            .binary_search_by_key(&trait_id, |(candidate_trait, _)| *candidate_trait)
            .ok()
            .map(|index| self.trait_candidates[index].1.as_ref())
            .unwrap_or_default()
    }

    pub(crate) fn trait_entries(&self) -> &[(TraitId, Box<[TraitCandidate]>)] {
        &self.trait_candidates
    }

    #[inline(always)]
    pub fn column_id(&self, type_id: TypeId) -> Option<ColumnId> {
        self.type_to_column.get(&type_id).copied()
    }

    #[inline(always)]
    pub(crate) fn component_column_id(&self, component_id: ComponentId) -> Option<ColumnId> {
        let index = self.set.ordinal(component_id)?;
        debug_assert!(index < self.types.len() && index < self.columns.len());
        Some(ColumnId::new(index))
    }

    pub fn column(&self, id: ColumnId) -> &Column {
        &self.columns[id.index()]
    }

    pub fn column_mut(&mut self, id: ColumnId) -> &mut Column {
        &mut self.columns[id.index()]
    }

    pub fn entities(&self) -> &[Entity] {
        &self.entities
    }

    pub fn columns_mut(&mut self) -> &mut [Column] {
        &mut self.columns
    }

    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    pub(crate) fn query_parts_mut(
        &mut self,
    ) -> (&[Entity], &mut [Column], &mut [ComponentChangeColumn]) {
        (
            &self.entities,
            &mut self.columns,
            &mut self.component_change_state,
        )
    }

    #[inline(always)]
    pub(crate) fn component_change_state(&self, id: ColumnId) -> &[ComponentChangeState] {
        &self.component_change_state[id.index()].states
    }

    #[inline(always)]
    pub(crate) fn component_change_tracking(&self) -> &[ComponentChangeColumn] {
        &self.component_change_state
    }

    #[inline(always)]
    pub(crate) fn mark_component_added_and_changed(
        &mut self,
        id: ColumnId,
        row: usize,
        tick: Tick,
    ) {
        let column = &mut self.component_change_state[id.index()];
        if let Some(state) = column.states.get_mut(row) {
            *state = ComponentChangeState {
                added_tick: tick,
                changed_tick: tick,
            };
            column.record_added(row, tick);
        }
    }

    #[inline(always)]
    pub(crate) fn mark_component_changed(&mut self, id: ColumnId, row: usize, tick: Tick) {
        let column = &mut self.component_change_state[id.index()];
        if let Some(state) = column.states.get_mut(row) {
            state.changed_tick = tick;
            column.record_changed(row, tick);
        }
    }

    #[inline(always)]
    pub fn len(&self) -> usize {
        self.entities.len()
    }

    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }

    #[inline(always)]
    pub fn push_entity(&mut self, entity: Entity, tick: Tick) -> usize {
        let row = self.entities.len();
        self.entities.push(entity);
        let state = ComponentChangeState {
            added_tick: tick,
            changed_tick: tick,
        };
        for column in &mut self.component_change_state {
            column.push_added(state);
        }
        row
    }

    pub fn reserve_rows(&mut self, additional: usize) {
        self.entities.reserve(additional);
        for column in &mut self.columns {
            column.reserve(additional);
        }
        for column in &mut self.component_change_state {
            column.reserve(additional);
        }
    }

    pub fn swap_rows(&mut self, a: usize, b: usize) {
        if a == b {
            return;
        }
        self.entities.swap(a, b);
        for column in &mut self.columns {
            column.swap(a, b);
        }
        for column in &mut self.component_change_state {
            column.states.swap(a, b);
            if a / crate::component_changes::CHANGE_CHUNK_LEN
                != b / crate::component_changes::CHANGE_CHUNK_LEN
            {
                let a_state = column.states[a];
                let b_state = column.states[b];
                column.record_state(a, a_state);
                column.record_state(b, b_state);
            }
        }
    }

    pub fn move_last_component_to(
        &mut self,
        source: ColumnId,
        target: &mut Archetype,
        target_column: ColumnId,
    ) -> Option<()> {
        let source_row = self.len().checked_sub(1)?;
        let target_row = target.len().checked_sub(1)?;
        let state = *self.component_change_state[source.index()]
            .states
            .get(source_row)?;
        self.column_mut(source)
            .move_last_to(target.column_mut(target_column))?;
        let target_change_state = &mut target.component_change_state[target_column.index()];
        target_change_state.states[target_row] = state;
        target_change_state.record_state(target_row, state);
        Some(())
    }

    pub fn pop_entity(&mut self) {
        let _ = self.entities.pop();
        for column in &mut self.component_change_state {
            let _ = column.states.pop();
        }
    }

    pub fn remove_edge(&self, type_id: TypeId) -> Option<ArchetypeId> {
        self.remove_edges.get(&type_id).copied()
    }

    pub fn set_add_edge(&mut self, type_id: TypeId, target: ArchetypeId) {
        self.add_edges.insert(type_id, target);
    }

    pub fn set_remove_edge(&mut self, type_id: TypeId, target: ArchetypeId) {
        self.remove_edges.insert(type_id, target);
    }

    fn remap_edges(&mut self, remap: &[Option<ArchetypeId>]) {
        self.add_edges.retain(|_, target| {
            if let Some(new) = remap[target.index()] {
                *target = new;
                true
            } else {
                false
            }
        });
        self.remove_edges.retain(|_, target| {
            if let Some(new) = remap[target.index()] {
                *target = new;
                true
            } else {
                false
            }
        });
    }
}

#[derive(Default)]
struct ComponentMembership {
    archetypes: Vec<ArchetypeId>,
    mask: u128,
}

impl ComponentMembership {
    fn push(&mut self, id: ArchetypeId) {
        self.archetypes.push(id);
        if id.index() < u128::BITS as usize {
            self.mask |= 1 << id.index();
        }
    }
}

pub struct Archetypes {
    archetypes: Vec<Archetype>,
    index: HashMap<ComponentSet, ArchetypeId>,
    component_membership: Vec<ComponentMembership>,
    trait_membership: Vec<Vec<ArchetypeId>>,
}

impl Archetypes {
    pub fn new() -> Self {
        Self {
            archetypes: Vec::new(),
            index: HashMap::new(),
            component_membership: Vec::new(),
            trait_membership: Vec::new(),
        }
    }

    pub fn get(&self, id: ArchetypeId) -> &Archetype {
        &self.archetypes[id.index()]
    }

    pub fn get_mut(&mut self, id: ArchetypeId) -> &mut Archetype {
        &mut self.archetypes[id.index()]
    }

    pub fn iter(&self) -> impl Iterator<Item = &Archetype> {
        self.archetypes.iter()
    }

    pub fn iter_with_ids(&self) -> impl Iterator<Item = (ArchetypeId, &Archetype)> {
        self.archetypes
            .iter()
            .enumerate()
            .map(|(index, archetype)| (ArchetypeId::new(index), archetype))
    }

    pub fn archetypes_with(&self, component: ComponentId) -> &[ArchetypeId] {
        self.component_membership
            .get(component.index())
            .map(|membership| membership.archetypes.as_slice())
            .unwrap_or(&[])
    }

    pub(crate) fn archetype_mask(&self, component: ComponentId) -> u128 {
        self.component_membership
            .get(component.index())
            .map_or(0, |membership| membership.mask)
    }

    pub(crate) fn archetypes_with_trait(&self, trait_id: TraitId) -> &[ArchetypeId] {
        self.trait_membership
            .get(trait_id.index())
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub fn len(&self) -> usize {
        self.archetypes.len()
    }

    pub fn get_two_mut(
        &mut self,
        a: ArchetypeId,
        b: ArchetypeId,
    ) -> (&mut Archetype, &mut Archetype) {
        let a = a.index();
        let b = b.index();
        assert!(a != b, "cannot mutably borrow the same archetype twice");
        if a < b {
            let (left, right) = self.archetypes.split_at_mut(b);
            (&mut left[a], &mut right[0])
        } else {
            let (left, right) = self.archetypes.split_at_mut(a);
            (&mut right[0], &mut left[b])
        }
    }

    pub fn get_or_create(
        &mut self,
        set: ComponentSet,
        component_info: &HashMap<TypeId, ComponentInfo>,
        component_registry: &[Option<TypeId>],
        query_targets: &QueryTargetRegistry,
    ) -> ArchetypeId {
        if let Some(&id) = self.index.get(&set) {
            return id;
        }

        let component_ids = set.iter().collect::<Vec<_>>();
        debug_assert_eq!(set.is_empty(), component_ids.is_empty());
        debug_assert_eq!(set.len(), component_ids.len());
        let mut types = Vec::with_capacity(component_ids.len());
        let mut columns = Vec::with_capacity(component_ids.len());
        for component_id in &component_ids {
            let type_id = component_registry
                .get(component_id.index())
                .and_then(|entry| *entry)
                .unwrap_or_else(|| panic!("Component ID {:?} not registered", component_id));
            let info = component_info.get(&type_id).unwrap_or_else(|| {
                panic!(
                    "Component with TypeId {:?} not registered before archetype creation",
                    type_id
                )
            });
            types.push(type_id);
            columns.push(Column::new_raw(
                info.type_id,
                info.layout,
                info.drop_fn,
                DEFAULT_ARCHETYPE_CAPACITY,
            ));
        }

        let mut trait_candidates = HashMap::<TraitId, Vec<TraitCandidate>>::new();
        for (column, component_id) in component_ids.iter().copied().enumerate() {
            for implementation_id in query_targets.implementations_for_component(component_id) {
                let implementation = query_targets
                    .implementation(*implementation_id)
                    .unwrap_or_else(|| {
                        panic!("archetype references a removed trait implementation")
                    });
                trait_candidates
                    .entry(implementation.trait_id)
                    .or_default()
                    .push(TraitCandidate {
                        column: ColumnId::new(column),
                        implementation: *implementation_id,
                    });
            }
        }
        let mut trait_candidates = trait_candidates
            .into_iter()
            .map(|(trait_id, mut candidates)| {
                candidates.sort_unstable_by_key(|candidate| candidate.implementation);
                (trait_id, candidates.into_boxed_slice())
            })
            .collect::<Vec<_>>();
        trait_candidates.sort_unstable_by_key(|(trait_id, _)| *trait_id);

        let archetype = Archetype::new(set.clone(), types, columns, trait_candidates);
        let id = ArchetypeId::new(self.archetypes.len());
        self.archetypes.push(archetype);
        self.index.insert(set, id);
        for component_id in component_ids {
            if self.component_membership.len() <= component_id.index() {
                self.component_membership
                    .resize_with(component_id.index() + 1, ComponentMembership::default);
            }
            self.component_membership[component_id.index()].push(id);
        }
        for (trait_id, _) in self.archetypes[id.index()].trait_entries() {
            if self.trait_membership.len() <= trait_id.index() {
                self.trait_membership
                    .resize_with(trait_id.index() + 1, Vec::new);
            }
            self.trait_membership[trait_id.index()].push(id);
        }
        id
    }

    pub fn get_or_create_remove_edge(
        &mut self,
        from: ArchetypeId,
        type_id: TypeId,
        component_info: &HashMap<TypeId, ComponentInfo>,
        component_ids: &HashMap<TypeId, ComponentId>,
        component_registry: &[Option<TypeId>],
        query_targets: &QueryTargetRegistry,
    ) -> ArchetypeId {
        if let Some(next) = self.archetypes[from.index()].remove_edge(type_id) {
            return next;
        }

        let component_id = component_ids
            .get(&type_id)
            .copied()
            .unwrap_or_else(|| panic!("Component {:?} missing ID", type_id));
        let mut next_set = self.archetypes[from.index()].set().clone();
        next_set.remove(component_id);
        let to = self.get_or_create(next_set, component_info, component_registry, query_targets);

        self.archetypes[from.index()].set_remove_edge(type_id, to);
        if from != to {
            self.archetypes[to.index()].set_add_edge(type_id, from);
        }
        to
    }

    pub fn remove_empty_with_component(
        &mut self,
        component: ComponentId,
    ) -> Vec<Option<ArchetypeId>> {
        let removed_set = ComponentSet::from_ids([component]);
        let mut remap = vec![None; self.archetypes.len()];
        let mut retained = Vec::with_capacity(self.archetypes.len());
        for (old_index, archetype) in self.archetypes.drain(..).enumerate() {
            if archetype.set().intersects(&removed_set) {
                assert_eq!(archetype.set().intersection_count(&removed_set), 1);
                assert!(archetype.is_empty(), "cannot remove a non-empty archetype");
                continue;
            }
            let new_id = ArchetypeId::new(retained.len());
            remap[old_index] = Some(new_id);
            retained.push(archetype);
        }
        for archetype in &mut retained {
            archetype.remap_edges(&remap);
        }
        self.archetypes = retained;
        self.rebuild_indexes();
        remap
    }

    fn rebuild_indexes(&mut self) {
        self.index.clear();
        self.component_membership.clear();
        self.trait_membership.clear();
        for (index, archetype) in self.archetypes.iter().enumerate() {
            let archetype_id = ArchetypeId::new(index);
            self.index.insert(archetype.set().clone(), archetype_id);
            for component_id in archetype.set().iter() {
                if self.component_membership.len() <= component_id.index() {
                    self.component_membership
                        .resize_with(component_id.index() + 1, ComponentMembership::default);
                }
                self.component_membership[component_id.index()].push(archetype_id);
            }
            for (trait_id, _) in archetype.trait_entries() {
                if self.trait_membership.len() <= trait_id.index() {
                    self.trait_membership
                        .resize_with(trait_id.index() + 1, Vec::new);
                }
                self.trait_membership[trait_id.index()].push(archetype_id);
            }
        }
    }
}
