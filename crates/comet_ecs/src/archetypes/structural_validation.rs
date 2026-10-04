use super::{Archetypes, ComponentSet};
use crate::structural_id::{ArchetypeId, ColumnId, ComponentId};
use std::any::TypeId;

impl Archetypes {
    pub(crate) fn debug_validate(&self, component_registry: &[Option<TypeId>]) {
        debug_assert_eq!(self.index.len(), self.archetypes.len());

        for (index, archetype) in self.archetypes.iter().enumerate() {
            let archetype_id = ArchetypeId::new(index);
            debug_assert_eq!(self.index.get(archetype.set()), Some(&archetype_id));
            debug_assert_eq!(archetype.set().len(), archetype.types.len());
            debug_assert_eq!(archetype.types.len(), archetype.columns.len());
            debug_assert_eq!(archetype.type_to_column.len(), archetype.types.len());

            let expected_set = ComponentSet::from_ids(archetype.types.iter().map(|type_id| {
                let index = component_registry
                    .iter()
                    .position(|registered| *registered == Some(*type_id))
                    .unwrap_or_else(|| panic!("archetype contains an unregistered component"));
                ComponentId::new(index)
            }));
            debug_assert_eq!(
                archetype.set().intersection_count(&expected_set),
                expected_set.len()
            );
            debug_assert_eq!(archetype.set(), &expected_set);

            for (column_index, (type_id, column)) in
                archetype.types.iter().zip(&archetype.columns).enumerate()
            {
                debug_assert_eq!(
                    archetype.type_to_column.get(type_id),
                    Some(&ColumnId::new(column_index))
                );
                debug_assert_eq!(column.len(), archetype.entities.len());
            }

            for component_id in archetype.set().iter() {
                debug_assert!(self
                    .archetypes_with(component_id)
                    .binary_search(&archetype_id)
                    .is_ok());
            }

            for (type_id, target_id) in &archetype.add_edges {
                let component_id = component_registry
                    .iter()
                    .position(|registered| *registered == Some(*type_id))
                    .map(ComponentId::new)
                    .unwrap_or_else(|| panic!("add edge contains an unregistered component"));
                let mut expected = archetype.set().clone();
                expected.insert(component_id);
                debug_assert_eq!(self.get(*target_id).set(), &expected);
            }

            for (type_id, target_id) in &archetype.remove_edges {
                let component_id = component_registry
                    .iter()
                    .position(|registered| *registered == Some(*type_id))
                    .map(ComponentId::new)
                    .unwrap_or_else(|| panic!("remove edge contains an unregistered component"));
                let mut expected = archetype.set().clone();
                expected.remove(component_id);
                debug_assert_eq!(self.get(*target_id).set(), &expected);
            }
        }

        for (component_index, membership) in self.component_membership.iter().enumerate() {
            debug_assert!(membership.windows(2).all(|pair| pair[0] < pair[1]));
            let component_id = ComponentId::new(component_index);
            for archetype_id in membership {
                debug_assert!(self.get(*archetype_id).set().contains(component_id));
            }
        }
    }
}
