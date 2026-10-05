use super::declaration::ConcreteRequirement;
use super::QueryFilterExpr;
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

    pub(crate) fn matches(&self, set: &ComponentSet) -> bool {
        let mut stack = [false; MAX_STRUCTURAL_INSTRUCTIONS];
        let mut stack_len = 0;
        for instruction in self.instructions[..self.instruction_count].iter().flatten() {
            let value = match *instruction {
                StructuralInstruction::True => true,
                StructuralInstruction::False => false,
                StructuralInstruction::Count {
                    first,
                    len,
                    min,
                    max,
                } => {
                    let first = first as usize;
                    let count = self.components[first..first + len as usize]
                        .iter()
                        .flatten()
                        .filter(|component| set.contains(component.component_id))
                        .count();
                    count >= min && count <= max
                }
                StructuralInstruction::And(count) => {
                    let first = stack_len - count as usize;
                    let value = stack[first..stack_len].iter().all(|value| *value);
                    stack_len = first;
                    value
                }
                StructuralInstruction::Or(count) => {
                    let first = stack_len - count as usize;
                    let value = stack[first..stack_len].iter().any(|value| *value);
                    stack_len = first;
                    value
                }
                StructuralInstruction::Not => {
                    stack_len -= 1;
                    !stack[stack_len]
                }
            };
            stack[stack_len] = value;
            stack_len += 1;
        }
        debug_assert_eq!(stack_len, 1);
        stack[0]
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
                let first = self.component_count;
                for &type_id in type_ids.iter() {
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
                self.push_instruction(StructuralInstruction::Count {
                    first: first.try_into().ok()?,
                    len: (self.component_count - first).try_into().ok()?,
                    min: *min,
                    max: *max,
                })
            }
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
            QueryFilterExpr::TemporalCount(_, _, _, _, _)
            | QueryFilterExpr::Added(_, _)
            | QueryFilterExpr::Changed(_, _)
            | QueryFilterExpr::Modified(_, _)
            | QueryFilterExpr::Spawned(_) => None,
        }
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
