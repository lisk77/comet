use super::declaration::ConcreteRequirement;
use super::{
    QueryFilterExpr, ResolvedChangeFilter, ResolvedQueryFilter, ResolvedTemporalCountFilter,
    ResolvedTemporalTargets, TemporalFilterKind,
};
use crate::component_set::ComponentSet;
use crate::Scene;

const MAX_STRUCTURAL_INSTRUCTIONS: usize = 128;
const MAX_STRUCTURAL_COMPONENTS: usize = 64;

#[derive(Clone, Copy)]
enum StructuralInstruction {
    True,
    False,
    Count {
        first: u8,
        len: u8,
        min: usize,
        max: usize,
    },
    TemporalCount {
        first: u8,
        len: u8,
        min: usize,
        max: usize,
        kind: TemporalFilterKind,
    },
    Added(u8),
    Changed(u8),
    Modified(u8),
    Spawned,
    And(u8),
    Or(u8),
    Not,
}

#[derive(Clone, Copy)]
pub(crate) struct StructuralPredicate {
    instructions: [Option<StructuralInstruction>; MAX_STRUCTURAL_INSTRUCTIONS],
    instruction_count: usize,
    components: [Option<ConcreteRequirement>; MAX_STRUCTURAL_COMPONENTS],
    component_count: usize,
}

impl StructuralPredicate {
    pub(crate) fn compile(expression: &QueryFilterExpr, scene: &Scene) -> Option<Self> {
        let mut predicate = Self {
            instructions: [None; MAX_STRUCTURAL_INSTRUCTIONS],
            instruction_count: 0,
            components: [None; MAX_STRUCTURAL_COMPONENTS],
            component_count: 0,
        };
        predicate.compile_expression(expression, scene)?;
        Some(predicate)
    }

    pub(crate) fn resolve(&self, archetype: &crate::archetypes::Archetype) -> ResolvedQueryFilter {
        let set = archetype.set();
        let mut stack = Vec::with_capacity(self.instruction_count);
        for instruction in self.instructions[..self.instruction_count].iter().flatten() {
            let value = match *instruction {
                StructuralInstruction::True => ResolvedQueryFilter::True,
                StructuralInstruction::False => ResolvedQueryFilter::False,
                StructuralInstruction::Count {
                    first,
                    len,
                    min,
                    max,
                } => {
                    let count = self.present_components(set, first, len).count();
                    if count >= min && count <= max {
                        ResolvedQueryFilter::True
                    } else {
                        ResolvedQueryFilter::False
                    }
                }
                StructuralInstruction::TemporalCount {
                    first,
                    len,
                    min,
                    max,
                    kind,
                } => {
                    let columns = self
                        .present_components(set, first, len)
                        .map(|component| {
                            archetype
                                .component_column_id(component.component_id)
                                .expect(
                                    "concrete temporal component is missing its archetype column",
                                )
                        })
                        .collect::<Vec<_>>();
                    let candidate_count = columns.len();
                    if min > max || min > candidate_count {
                        ResolvedQueryFilter::False
                    } else if min == 0 && max >= candidate_count {
                        ResolvedQueryFilter::True
                    } else {
                        ResolvedQueryFilter::TemporalCount(ResolvedTemporalCountFilter {
                            targets: ResolvedTemporalTargets(columns.into()),
                            min,
                            max,
                            kind,
                        })
                    }
                }
                StructuralInstruction::Added(index) => {
                    self.resolve_change(archetype, index, |filter| {
                        ResolvedQueryFilter::Added(filter)
                    })
                }
                StructuralInstruction::Changed(index) => {
                    self.resolve_change(archetype, index, |filter| {
                        ResolvedQueryFilter::Changed(filter)
                    })
                }
                StructuralInstruction::Modified(index) => {
                    self.resolve_change(archetype, index, |filter| {
                        ResolvedQueryFilter::Modified(filter)
                    })
                }
                StructuralInstruction::Spawned => ResolvedQueryFilter::Spawned,
                StructuralInstruction::And(count) => {
                    let first = stack.len() - count as usize;
                    ResolvedQueryFilter::and(stack.split_off(first))
                }
                StructuralInstruction::Or(count) => {
                    let first = stack.len() - count as usize;
                    ResolvedQueryFilter::or(stack.split_off(first))
                }
                StructuralInstruction::Not => ResolvedQueryFilter::not(
                    stack.pop().expect("compiled predicate stack is empty"),
                ),
            };
            stack.push(value);
        }
        debug_assert_eq!(stack.len(), 1);
        stack.pop().expect("compiled predicate produced no value")
    }

    pub(crate) fn requirements(&self) -> impl Iterator<Item = ConcreteRequirement> + '_ {
        self.components[..self.component_count]
            .iter()
            .flatten()
            .copied()
    }

    fn compile_expression(&mut self, expression: &QueryFilterExpr, scene: &Scene) -> Option<()> {
        match expression {
            QueryFilterExpr::True => self.push_instruction(StructuralInstruction::True),
            QueryFilterExpr::False => self.push_instruction(StructuralInstruction::False),
            QueryFilterExpr::Count(type_ids, min, max) => {
                let (first, len) = self.compile_components(type_ids, scene)?;
                self.push_instruction(StructuralInstruction::Count {
                    first,
                    len,
                    min: *min,
                    max: *max,
                })
            }
            QueryFilterExpr::TemporalCount(type_ids, min, max, kind) => {
                let (first, len) = self.compile_components(type_ids, scene)?;
                self.push_instruction(StructuralInstruction::TemporalCount {
                    first,
                    len,
                    min: *min,
                    max: *max,
                    kind: *kind,
                })
            }
            QueryFilterExpr::Added(type_id) => {
                let index = self.compile_component(*type_id, scene)?;
                self.push_instruction(StructuralInstruction::Added(index))
            }
            QueryFilterExpr::Changed(type_id) => {
                let index = self.compile_component(*type_id, scene)?;
                self.push_instruction(StructuralInstruction::Changed(index))
            }
            QueryFilterExpr::Modified(type_id) => {
                let index = self.compile_component(*type_id, scene)?;
                self.push_instruction(StructuralInstruction::Modified(index))
            }
            QueryFilterExpr::Spawned => self.push_instruction(StructuralInstruction::Spawned),
            QueryFilterExpr::And(filters) => {
                for filter in filters {
                    self.compile_expression(filter, scene)?;
                }
                self.push_instruction(StructuralInstruction::And(filters.len().try_into().ok()?))
            }
            QueryFilterExpr::Or(filters) => {
                for filter in filters {
                    self.compile_expression(filter, scene)?;
                }
                self.push_instruction(StructuralInstruction::Or(filters.len().try_into().ok()?))
            }
            QueryFilterExpr::Not(filter) => {
                self.compile_expression(filter, scene)?;
                self.push_instruction(StructuralInstruction::Not)
            }
        }
    }

    fn present_components<'a>(
        &'a self,
        set: &'a ComponentSet,
        first: u8,
        len: u8,
    ) -> impl Iterator<Item = ConcreteRequirement> + 'a {
        let first = first as usize;
        self.components[first..first + len as usize]
            .iter()
            .flatten()
            .copied()
            .filter(|component| set.contains(component.component_id))
    }

    fn resolve_change(
        &self,
        archetype: &crate::archetypes::Archetype,
        index: u8,
        resolve: impl FnOnce(ResolvedChangeFilter) -> ResolvedQueryFilter,
    ) -> ResolvedQueryFilter {
        let component = self.components[index as usize]
            .expect("compiled temporal predicate is missing its component");
        if let Some(column) = archetype.component_column_id(component.component_id) {
            resolve(ResolvedChangeFilter {
                targets: ResolvedTemporalTargets(vec![column].into()),
            })
        } else {
            ResolvedQueryFilter::False
        }
    }

    fn compile_components(
        &mut self,
        type_ids: &[std::any::TypeId],
        scene: &Scene,
    ) -> Option<(u8, u8)> {
        let first = self.component_count;
        for &type_id in type_ids {
            let component_id = scene.component_id(type_id)?;
            if !matches!(
                scene.query_targets(type_id),
                [target] if target.component_type == type_id
            ) {
                return None;
            }
            if self.components[first..self.component_count]
                .iter()
                .flatten()
                .any(|component| component.component_id == component_id)
            {
                continue;
            }
            self.push_component(ConcreteRequirement {
                type_id,
                component_id,
            })?;
        }
        Some((
            first.try_into().ok()?,
            (self.component_count - first).try_into().ok()?,
        ))
    }

    fn compile_component(&mut self, type_id: std::any::TypeId, scene: &Scene) -> Option<u8> {
        let (first, len) = self.compile_components(std::slice::from_ref(&type_id), scene)?;
        (len == 1).then_some(first)
    }

    fn push_instruction(&mut self, instruction: StructuralInstruction) -> Option<()> {
        let slot = self.instructions.get_mut(self.instruction_count)?;
        *slot = Some(instruction);
        self.instruction_count += 1;
        Some(())
    }

    fn push_component(&mut self, component: ConcreteRequirement) -> Option<()> {
        let slot = self.components.get_mut(self.component_count)?;
        *slot = Some(component);
        self.component_count += 1;
        Some(())
    }
}
