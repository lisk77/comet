use super::*;

// component registry generation, query generation, archetype rebuild generation, archetype count
pub(super) type PlanVersion = (usize, usize, usize, usize);


pub(super) struct ConcreteRefresh {
    pub(super) descriptor: Descriptor,
    pub(super) dependencies: Vec<(TypeId, ComponentId)>,
}

pub(super) struct ResolvedComponentProjection {
    type_id: TypeId,
    target: Target,
    required: bool,
    writes: bool,
    pub(super) candidate_ranges: Vec<Selector>,
}

pub(super) struct Descriptor {
    pub(super) components: Vec<ResolvedComponentProjection>,
    pub(super) amounts: Vec<Target>,
    pub(super) predicate: Predicate,
    pub(super) required_by_filter: Vec<ComponentId>,
    pub(super) excluded_by_filter: Vec<ComponentId>,
    projected_filter: bool,
    has_writes: bool,
}

impl Descriptor {
    pub(super) fn new<Filters: QueryFilterSet>(
        scene: &Scene,
        projections: impl IntoIterator<Item = Projection>,
    ) -> (
        Self,
        QueryPlan,
        Option<Vec<(TypeId, ComponentId)>>,
        Option<&'static str>,
    ) {
        let mut targets = Targets::default();
        let mut components = Vec::new();
        let mut amounts = Vec::new();
        let mut entity_ranges = Vec::new();
        let mut row_ranges = Vec::new();
        let mut static_strides = true;

        for Projection { kind, ranges } in projections {
            match kind {
                ProjectionKind::Entity if !ranges.is_empty() => {
                    assert!(
                        entity_ranges.is_empty(),
                        "query cannot contain multiple ranged entity fetches"
                    );
                    entity_ranges = ranges;
                }
                ProjectionKind::Entity => {}
                ProjectionKind::Component {
                    target: type_id,
                    required,
                    writes,
                    wide,
                } => {
                    let target = targets.get(scene, type_id);
                    static_strides &= wide || !matches!(target, Target::Trait(..));
                    let candidate_ranges = if matches!(target, Target::Concrete(_)) {
                        row_ranges.extend(ranges);
                        Vec::new()
                    } else {
                        ranges
                    };
                    components.push(ResolvedComponentProjection {
                        type_id,
                        target,
                        required,
                        writes,
                        candidate_ranges,
                    });
                }
                ProjectionKind::Amount { target } => {
                    amounts.push(targets.get(scene, target));
                    row_ranges.extend(ranges);
                }
            }
        }

        assert!(
            components.len() <= MAX_QUERY_COMPONENTS,
            "query fetches more than {MAX_QUERY_COMPONENTS} components"
        );
        for (index, component) in components.iter().enumerate() {
            assert!(
                !components[..index].iter().any(|previous| {
                    previous.type_id == component.type_id && (previous.writes || component.writes)
                }),
                "query called with duplicate component types"
            );
        }

        let mut projected_filter = false;
        let mut predicate = Predicate::compile(
            Filters::expression(),
            &mut |id| targets.get(scene, id),
            &mut |id| {
                let mut slots = 0;
                for (slot, component) in components.iter().enumerate() {
                    if component.type_id == id && matches!(component.target, Target::Trait(..)) {
                        slots |= 1 << slot;
                    }
                }
                projected_filter |= slots != 0;
                slots
            },
        );
        let fallback_reason = targets.fallback_reason();
        let dependencies = targets.concrete_dependencies();
        let mut required_by_filter = Vec::new();
        let mut excluded_by_filter = Vec::new();
        if dependencies.is_some() {
            predicate
                .extract_concrete_requirements(&mut required_by_filter, &mut excluded_by_filter);
            required_by_filter.retain(|&id| {
                !components
                    .iter()
                    .any(|component| component.required && component.target == Target::Concrete(id))
            });
        }
        let has_writes = components.iter().any(|component| component.writes);
        let contiguous = components.iter().all(|component| match component.target {
            Target::Trait(target, _) => scene.query_targets(target).iter().all(|target| {
                target
                    .caster
                    .is_none_or(|id| scene.query_target_registry().caster(id).contiguous)
            }),
            _ => true,
        });
        let plan = QueryPlan {
            count_generation: AtomicU64::new(0),
            count: AtomicUsize::new(0),
            contiguous,
            static_strides,
            entries: Vec::new(),
            selectors: Selectors {
                entities: entity_ranges,
                results: row_ranges,
            },
        };
        (
            Self {
                components,
                amounts,
                predicate,
                required_by_filter,
                excluded_by_filter,
                projected_filter,
                has_writes,
            },
            plan,
            dependencies,
            fallback_reason,
        )
    }

    fn amount_values(&self, scene: &Scene, archetype: &Archetype) -> Box<[usize]> {
        if self.amounts.is_empty() {
            return Box::new([]);
        }
        self.amounts
            .iter()
            .map(|target| target.count(scene, archetype))
            .collect()
    }

    fn validate_expansion(&self) {
        if !self.has_writes {
            return;
        }
        let mut traits = self
            .components
            .iter()
            .enumerate()
            .filter(|(_, component)| matches!(component.target, Target::Trait(..)));
        if let Some((first, _)) = traits.next() {
            if traits.next().is_some() {
                assert!(
                    self.components.iter().all(|component| !component.writes),
                    "multiple flattened trait fetches must be immutable"
                );
            } else {
                assert!(
                    self.components
                        .iter()
                        .enumerate()
                        .all(|(slot, component)| slot == first || !component.writes),
                    "a flattened trait query cannot repeat mutable concrete query data"
                );
            }
        }
    }

    pub(super) fn concrete_entries(
        &self,
        scene: &Scene,
        first_archetype: usize,
        plan: &mut QueryPlan,
        diagnostics: &mut QueryDiagnostics,
    ) {
        let archetypes = scene.archetypes();
        let required = self
            .components
            .iter()
            .filter_map(|component| match component.target {
                Target::Concrete(id) if component.required => Some(id),
                _ => None,
            })
            .chain(self.required_by_filter.iter().copied());
        let matching_mask = (archetypes.len() <= u128::BITS as usize
            && (required.clone().nth(1).is_some() || !self.excluded_by_filter.is_empty()))
        .then(|| {
            let mut matching = u128::MAX
                .checked_shr(u128::BITS - archetypes.len() as u32)
                .unwrap_or(0);
            matching &= u128::MAX.checked_shl(first_archetype as u32).unwrap_or(0);
            for component in required.clone() {
                matching &= archetypes.archetype_mask(component);
            }
            for &component in &self.excluded_by_filter {
                matching &= !archetypes.archetype_mask(component);
            }
            matching
        });

        let before = plan.entries.len();
        let anchor = matching_mask
            .is_none()
            .then(|| {
                required
                    .map(|component| archetypes.archetypes_with(component))
                    .map(|ids| &ids[ids.partition_point(|id| id.index() < first_archetype)..])
                    .min_by_key(|ids| ids.len())
            })
            .flatten();
        plan.entries.reserve(match (matching_mask, anchor) {
            (Some(mask), _) => mask.count_ones() as usize,
            (None, Some(ids)) => ids.len(),
            (None, None) => archetypes.len() - first_archetype,
        });

        let mut emit = |id, archetype: &Archetype, matched: bool| {
            diagnostics.inspect_archetype();
            if !matched
                && (self
                    .required_by_filter
                    .iter()
                    .any(|&id| !archetype.set().contains(id))
                    || self
                        .excluded_by_filter
                        .iter()
                        .any(|&id| archetype.set().contains(id)))
            {
                diagnostics.filtered_access();
                return;
            }
            let mut columns = [None; MAX_QUERY_COMPONENTS];
            for (slot, component) in self.components.iter().enumerate() {
                let Target::Concrete(target) = component.target else {
                    unreachable!()
                };
                columns[slot] = archetype
                    .component_column_id(target)
                    .map(|column| PlannedColumn::new(column, None));
                if !matched && component.required && columns[slot].is_none() {
                    diagnostics.filtered_access();
                    return;
                }
            }

            let Some(filter) = resolve_entry(self.predicate.resolve(scene, archetype, None)) else {
                diagnostics.filtered_access();
                return;
            };
            plan.entries.push(QueryPlanEntry {
                archetype: id,
                columns,
                amounts: self.amount_values(scene, archetype),
                filter,
            });
        };

        if let Some(mut mask) = matching_mask {
            while mask != 0 {
                let id = ArchetypeId::new(mask.trailing_zeros() as usize);
                mask &= mask - 1;
                emit(id, archetypes.get(id), true);
            }
        } else if let Some(ids) = anchor {
            for &id in ids {
                emit(id, archetypes.get(id), false);
            }
        } else {
            for (id, archetype) in archetypes.iter_with_ids().skip(first_archetype) {
                emit(id, archetype, false);
            }
        }

        diagnostics.planned_combinations(plan.entries.len() - before);
    }

    pub(super) fn expanded_entries(
        &self,
        scene: &Scene,
        plan: &mut QueryPlan,
        diagnostics: &mut QueryDiagnostics,
    ) -> usize {
        self.validate_expansion();
        let mut combinations = 0;
        if let Some(first) = self
            .components
            .first()
            .filter(|first| first.required && first.candidate_ranges.is_empty())
        {
            let mut prepared = HashMap::new();
            for anchor in scene.query_targets(first.type_id) {
                let component = anchor.component;
                for &id in scene.archetypes().archetypes_with(component) {
                    let archetype = scene.archetypes().get(id);
                    let Some(prepared) = prepared.entry(id).or_insert_with(|| {
                        self.prepare_archetype(scene, archetype, true, diagnostics)
                    }) else {
                        continue;
                    };
                    let column = archetype
                        .component_column_id(component)
                        .expect("indexed component column");
                    Expansion {
                        scene,
                        descriptor: self,
                        archetype,
                        id,
                        prepared,
                        plan,
                        diagnostics,
                        combinations: &mut combinations,
                    }
                    .emit(
                        Some(PlannedColumn::new(column, anchor.caster)),
                        0,
                        &mut [None; MAX_QUERY_COMPONENTS],
                    );
                }
            }
        } else {
            let mut emit = |id, archetype: &Archetype| {
                if let Some(prepared) = self.prepare_archetype(scene, archetype, false, diagnostics)
                {
                    Expansion {
                        scene,
                        descriptor: self,
                        archetype,
                        id,
                        prepared: &prepared,
                        plan,
                        diagnostics,
                        combinations: &mut combinations,
                    }
                    .emit(None, 0, &mut [None; MAX_QUERY_COMPONENTS]);
                }
            };
            if let Some(Target::Trait(type_id, None)) = self
                .components
                .first()
                .filter(|component| component.required)
                .map(|component| &component.target)
            {
                let mut ids: Vec<_> = scene
                    .query_targets(*type_id)
                    .iter()
                    .flat_map(|target| scene.archetypes().archetypes_with(target.component))
                    .copied()
                    .collect();
                ids.sort_unstable();
                ids.dedup();
                for id in ids {
                    emit(id, scene.archetypes().get(id));
                }
            } else {
                for (id, archetype) in scene.archetypes().iter_with_ids() {
                    emit(id, archetype);
                }
            }
        }
        diagnostics.planned_combinations(combinations);
        combinations
    }

    fn prepare_archetype(
        &self,
        scene: &Scene,
        archetype: &Archetype,
        fixed_anchor: bool,
        diagnostics: &mut QueryDiagnostics,
    ) -> Option<PreparedArchetype> {
        diagnostics.inspect_archetype();
        let Some(filter) = resolve_entry(self.predicate.resolve(scene, archetype, None)) else {
            diagnostics.filtered_access();
            return None;
        };
        let mut candidates = Vec::with_capacity(self.components.len());
        for (slot, component) in self.components.iter().enumerate() {
            if fixed_anchor && slot == 0 {
                candidates.push(Vec::new());
                continue;
            }
            let mut values = component.target.candidates(scene, archetype);
            if !component.candidate_ranges.is_empty() {
                let range = Selector::window(&component.candidate_ranges, values.len());
                values.truncate(range.end);
                values.drain(..range.start);
            }
            if component.required && values.is_empty() {
                return None;
            }
            candidates.push(values);
        }
        Some(PreparedArchetype {
            candidates,
            amounts: self.amount_values(scene, archetype),
            filter,
        })
    }
}

struct PreparedArchetype {
    candidates: Vec<Vec<PlannedColumn>>,
    amounts: Box<[usize]>,
    filter: Option<Arc<ResolvedQueryFilter>>,
}

struct Expansion<'a> {
    scene: &'a Scene,
    descriptor: &'a Descriptor,
    archetype: &'a Archetype,
    id: ArchetypeId,
    prepared: &'a PreparedArchetype,
    plan: &'a mut QueryPlan,
    diagnostics: &'a mut QueryDiagnostics,
    combinations: &'a mut usize,
}

impl Expansion<'_> {
    fn emit(&mut self, anchor: Option<PlannedColumn>, slot: usize, columns: &mut Columns) {
        let Some(candidates) = self.prepared.candidates.get(slot) else {
            *self.combinations += 1;
            let filter = if self.descriptor.projected_filter {
                let Some(filter) = resolve_entry(self.descriptor.predicate.resolve(
                    self.scene,
                    self.archetype,
                    Some(&columns.map(|column| column.map(PlannedColumn::column))),
                )) else {
                    self.diagnostics.filtered_access();
                    return;
                };
                filter
            } else {
                self.prepared.filter.clone()
            };
            self.plan.entries.push(QueryPlanEntry {
                archetype: self.id,
                columns: *columns,
                amounts: self.prepared.amounts.clone(),
                filter,
            });
            return;
        };

        let candidates = anchor
            .as_ref()
            .map_or(candidates.as_slice(), std::slice::from_ref);
        if candidates.is_empty() {
            columns[slot] = None;
            self.emit(None, slot + 1, columns);
            return;
        }

        let writes = self.descriptor.components[slot].writes;
        for &candidate in candidates {
            if self.descriptor.has_writes
                && columns[..slot].iter().zip(&self.descriptor.components).any(
                    |(column, previous)| {
                        column.is_some_and(|column| column.column() == candidate.column())
                            && (writes || previous.writes)
                    },
                )
            {
                continue;
            }
            columns[slot] = Some(candidate);
            self.emit(None, slot + 1, columns);
        }
    }
}