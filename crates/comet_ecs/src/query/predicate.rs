use super::{QueryFilterExpr, ResolvedQueryFilter, TemporalFilterKind, MAX_QUERY_COMPONENTS};
use crate::archetypes::Archetype;
use crate::structural_id::{ColumnId, ComponentId, TraitId};
use crate::{RegisteredCaster, Scene};
use std::any::TypeId;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Concrete(ComponentId),
    Trait(TraitId, Option<ComponentId>),
    Missing,
}

impl Target {
    fn new(scene: &Scene, type_id: TypeId) -> Self {
        match scene.query_targets(type_id) {
            [] => Self::Missing,
            [target] if target.component_type == type_id => Self::Concrete(
                scene
                    .component_id(type_id)
                    .expect("registered component ID"),
            ),
            _ => Self::Trait(
                scene.query_trait_id(type_id).expect("registered trait ID"),
                scene.component_id(type_id),
            ),
        }
    }

    pub(super) fn count(self, archetype: &Archetype) -> usize {
        match self {
            Self::Concrete(component) => usize::from(archetype.set().contains(component)),
            Self::Trait(trait_id, concrete) => {
                archetype.trait_candidates(trait_id).len()
                    + usize::from(concrete.is_some_and(|id| archetype.set().contains(id)))
            }
            Self::Missing => 0,
        }
    }

    fn columns(self, archetype: &Archetype, columns: &mut Vec<ColumnId>) {
        match self {
            Self::Concrete(component) => columns.extend(archetype.component_column_id(component)),
            Self::Trait(trait_id, concrete) => {
                columns.extend(concrete.and_then(|id| archetype.component_column_id(id)));
                columns.extend(
                    archetype
                        .trait_candidates(trait_id)
                        .iter()
                        .map(|candidate| candidate.column),
                );
            }
            Self::Missing => {}
        }
    }

    pub(super) fn candidates(
        self,
        scene: &Scene,
        archetype: &Archetype,
        target_type: TypeId,
    ) -> Vec<Candidate> {
        match self {
            Self::Concrete(component) => archetype
                .component_column_id(component)
                .map(|column| Candidate {
                    column,
                    caster: None,
                })
                .into_iter()
                .collect(),
            Self::Trait(_, Some(_)) => scene
                .query_targets(target_type)
                .iter()
                .filter_map(|target| {
                    let component = scene.component_id(target.component_type)?;
                    let column = archetype.component_column_id(component)?;
                    let caster = (target.component_type != target_type).then_some(target.caster);
                    Some(Candidate { column, caster })
                })
                .collect(),
            Self::Trait(trait_id, None) => archetype
                .trait_candidates(trait_id)
                .iter()
                .map(|candidate| Candidate {
                    column: candidate.column,
                    caster: Some(scene.query_trait_caster(candidate.implementation)),
                })
                .collect(),
            Self::Missing => Vec::new(),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Candidate {
    pub(super) column: ColumnId,
    pub(super) caster: Option<RegisteredCaster>,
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
        archetype: &Archetype,
        projection: Option<&[Option<ColumnId>; MAX_QUERY_COMPONENTS]>,
    ) -> ResolvedQueryFilter {
        use ResolvedQueryFilter as Resolved;
        match self {
            Self::True => Resolved::True,
            Self::False => Resolved::False,
            Self::Count(targets, min, max, Some(kind)) => {
                Resolved::temporal(joined_columns(targets, archetype), *min, *max, *kind)
            }
            Self::Count(targets, min, max, None) => {
                let count = if targets.len() == 1
                    || targets
                        .iter()
                        .all(|target| !matches!(target, Target::Trait(..)))
                {
                    targets.iter().map(|target| target.count(archetype)).sum()
                } else {
                    joined_columns(targets, archetype).len()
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
                    target.columns(archetype, &mut columns);
                }
                Resolved::temporal(columns, 1, usize::MAX, *kind)
            }
            Self::Spawned => Resolved::Spawned,
            Self::And(filters) => Resolved::and(
                filters
                    .iter()
                    .map(|filter| filter.resolve(archetype, projection))
                    .collect(),
            ),
            Self::Or(filters) => Resolved::or(
                filters
                    .iter()
                    .map(|filter| filter.resolve(archetype, projection))
                    .collect(),
            ),
            Self::Not(filter) => Resolved::not(filter.resolve(archetype, projection)),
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

fn joined_columns(targets: &[Target], archetype: &Archetype) -> Vec<ColumnId> {
    let mut columns = Vec::new();
    for target in targets {
        target.columns(archetype, &mut columns);
    }
    if targets.len() > 1 {
        columns.sort_unstable();
        columns.dedup();
    }
    columns
}
