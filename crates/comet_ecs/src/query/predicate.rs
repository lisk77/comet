use super::planner::PlannedColumn;
use super::{QueryFilterExpr, ResolvedQueryFilter, TemporalFilterKind, MAX_QUERY_COMPONENTS};
use crate::archetypes::Archetype;
use crate::structural_id::{ColumnId, ComponentId};
use crate::Scene;
use std::any::TypeId;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Concrete(ComponentId),
    Trait(TypeId, Option<ComponentId>),
    Missing,
}

impl Target {
    fn new(scene: &Scene, type_id: TypeId) -> Self {
        match scene.query_targets(type_id) {
            [] => Self::Missing,
            [target] if target.component_type == type_id => Self::Concrete(target.component),
            _ => Self::Trait(type_id, scene.component_id(type_id)),
        }
    }

    pub(super) fn count(self, scene: &Scene, archetype: &Archetype) -> usize {
        match self {
            Self::Concrete(component) => usize::from(archetype.set().contains(component)),
            Self::Trait(type_id, _) => scene
                .query_targets(type_id)
                .iter()
                .filter(|target| archetype.set().contains(target.component))
                .count(),
            Self::Missing => 0,
        }
    }

    fn columns(self, scene: &Scene, archetype: &Archetype, columns: &mut Vec<ColumnId>) {
        match self {
            Self::Concrete(component) => columns.extend(archetype.component_column_id(component)),
            Self::Trait(type_id, concrete) => {
                columns.extend(concrete.and_then(|id| archetype.component_column_id(id)));
                columns.extend(
                    scene
                        .query_targets(type_id)
                        .iter()
                        .filter(|target| target.component_type != type_id)
                        .filter_map(|target| archetype.component_column_id(target.component)),
                );
            }
            Self::Missing => {}
        }
    }

    pub(super) fn candidates(self, scene: &Scene, archetype: &Archetype) -> Vec<PlannedColumn> {
        match self {
            Self::Concrete(component) => archetype
                .component_column_id(component)
                .map(|column| PlannedColumn::new(column, None))
                .into_iter()
                .collect(),
            Self::Trait(target_type, _) => scene
                .query_targets(target_type)
                .iter()
                .filter_map(|target| {
                    archetype
                        .component_column_id(target.component)
                        .map(|column| PlannedColumn::new(column, target.caster))
                })
                .collect(),
            Self::Missing => Vec::new(),
        }
    }
}

#[derive(Default)]
pub(super) struct Targets(HashMap<TypeId, Target>);

impl Targets {
    pub(super) fn get(&mut self, scene: &Scene, type_id: TypeId) -> Target {
        *self
            .0
            .entry(type_id)
            .or_insert_with(|| Target::new(scene, type_id))
    }

    pub(super) fn fallback_reason(&self) -> Option<&'static str> {
        if self
            .0
            .values()
            .any(|target| matches!(target, Target::Trait(..)))
        {
            Some("trait expansion")
        } else if self
            .0
            .values()
            .any(|target| matches!(target, Target::Missing))
        {
            Some("unregistered target")
        } else {
            None
        }
    }

    pub(super) fn concrete_dependencies(self) -> Option<Vec<(TypeId, ComponentId)>> {
        self.0
            .into_iter()
            .map(|(type_id, target)| match target {
                Target::Concrete(component) => Some((type_id, component)),
                _ => None,
            })
            .collect()
    }
}

pub(super) enum Predicate {
    True,
    False,
    Count(Box<[Target]>, usize, usize, Option<TemporalFilterKind>),
    Change(Target, u8, TemporalFilterKind),
    Spawned,
    And(Vec<Self>),
    Or(Vec<Self>),
    Not(Box<Self>),
}

impl Predicate {
    pub(super) fn retained_bytes(&self) -> usize {
        use std::mem::{size_of, size_of_val};
        match self {
            Self::Count(targets, ..) => size_of_val(targets.as_ref()),
            Self::And(filters) | Self::Or(filters) => {
                filters.capacity() * size_of::<Self>()
                    + filters.iter().map(Self::retained_bytes).sum::<usize>()
            }
            Self::Not(filter) => size_of::<Self>() + filter.retained_bytes(),
            _ => 0,
        }
    }

    pub(super) fn compile(
        expression: QueryFilterExpr,
        target: &mut impl FnMut(TypeId) -> Target,
        projection_slots: &mut impl FnMut(TypeId) -> u8,
    ) -> Self {
        match expression {
            QueryFilterExpr::True => Self::True,
            QueryFilterExpr::False => Self::False,
            QueryFilterExpr::Count(ids, min, max, kind) => {
                Self::Count(count_targets(&ids, target), min, max, kind)
            }
            QueryFilterExpr::Change(id, kind) => {
                Self::Change(target(id), projection_slots(id), kind)
            }
            QueryFilterExpr::Spawned => Self::Spawned,
            QueryFilterExpr::And(filters) => Self::And(
                filters
                    .into_iter()
                    .map(|filter| Self::compile(filter, target, projection_slots))
                    .collect(),
            ),
            QueryFilterExpr::Or(filters) => Self::Or(
                filters
                    .into_iter()
                    .map(|filter| Self::compile(filter, target, projection_slots))
                    .collect(),
            ),
            QueryFilterExpr::Not(filter) => {
                Self::Not(Box::new(Self::compile(*filter, target, projection_slots)))
            }
        }
    }

    pub(super) fn extract_concrete_requirements(
        &mut self,
        required: &mut Vec<ComponentId>,
        excluded: &mut Vec<ComponentId>,
    ) {
        match self {
            Self::Count(targets, min, max, None) => {
                let [Target::Concrete(id)] = targets.as_ref() else {
                    return;
                };
                match (*min, *max) {
                    (1, 1 | usize::MAX) => required.push(*id),
                    (0, 0) => excluded.push(*id),
                    _ => return,
                }
                *self = Self::True;
            }
            Self::And(filters) => {
                filters.retain_mut(|filter| {
                    filter.extract_concrete_requirements(required, excluded);
                    !matches!(filter, Self::True)
                });
                match filters.len() {
                    0 => *self = Self::True,
                    1 => *self = filters.pop().unwrap(),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub(super) fn resolve(
        &self,
        scene: &Scene,
        archetype: &Archetype,
        projection: Option<&[Option<ColumnId>; MAX_QUERY_COMPONENTS]>,
    ) -> ResolvedQueryFilter {
        use ResolvedQueryFilter as Resolved;
        match self {
            Self::True => Resolved::True,
            Self::False => Resolved::False,
            Self::Count(targets, min, max, Some(kind)) => {
                Resolved::temporal(joined_columns(targets, scene, archetype), *min, *max, *kind)
            }
            Self::Count(targets, min, max, None) => {
                let count = if targets.len() == 1
                    || targets
                        .iter()
                        .all(|target| !matches!(target, Target::Trait(..)))
                {
                    targets
                        .iter()
                        .map(|target| target.count(scene, archetype))
                        .sum()
                } else {
                    joined_columns(targets, scene, archetype).len()
                };
                if (*min..=*max).contains(&count) {
                    Resolved::True
                } else {
                    Resolved::False
                }
            }
            Self::Change(target, slots, kind) => {
                let mut columns = Vec::new();
                if let Some(projection) = projection.filter(|_| *slots != 0) {
                    columns.extend(projection.iter().enumerate().filter_map(|(slot, column)| {
                        if slots & (1 << slot) != 0 {
                            *column
                        } else {
                            None
                        }
                    }));
                } else {
                    target.columns(scene, archetype, &mut columns);
                }
                Resolved::temporal(columns, 1, usize::MAX, *kind)
            }
            Self::Spawned => Resolved::Spawned,
            Self::And(filters) => Resolved::and(
                filters
                    .iter()
                    .map(|filter| filter.resolve(scene, archetype, projection))
                    .collect(),
            ),
            Self::Or(filters) => Resolved::or(
                filters
                    .iter()
                    .map(|filter| filter.resolve(scene, archetype, projection))
                    .collect(),
            ),
            Self::Not(filter) => Resolved::not(filter.resolve(scene, archetype, projection)),
        }
    }
}

fn count_targets(ids: &[TypeId], target: &mut impl FnMut(TypeId) -> Target) -> Box<[Target]> {
    let mut targets = Vec::with_capacity(ids.len());
    for id in ids {
        let target = target(*id);
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    targets.into_boxed_slice()
}

fn joined_columns(targets: &[Target], scene: &Scene, archetype: &Archetype) -> Vec<ColumnId> {
    let mut columns = Vec::new();
    for target in targets {
        target.columns(scene, archetype, &mut columns);
    }
    if targets.len() > 1 {
        columns.sort_unstable();
        columns.dedup();
    }
    columns
}
