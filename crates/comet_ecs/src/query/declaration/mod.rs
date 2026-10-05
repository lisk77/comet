use super::{
    typed_filters, QueryData, QueryFilterSet, QueryFilterState, QueryLayout, StructuralPredicate,
    MAX_QUERY_COMPONENTS, MAX_QUERY_PROJECTIONS,
};
use crate::structural_id::ComponentId;
use crate::Scene;
use std::any::TypeId;

mod data;
mod filters;

pub(crate) use data::QueryDataDeclaration;
pub(crate) use filters::QueryFilterDeclaration;

const MAX_STRUCTURAL_FILTERS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct QueryId {
    data: TypeId,
    filter: TypeId,
}

impl QueryId {
    pub(crate) fn of<'a, Data, Filters>() -> Self
    where
        Data: QueryDataDeclaration<'a>,
        Filters: QueryFilterDeclaration,
    {
        Self {
            data: TypeId::of::<Data::Identity>(),
            filter: TypeId::of::<Filters>(),
        }
    }

    #[cfg(feature = "diagnostics")]
    pub(crate) fn diagnostic_hash(self) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let mut hasher = DefaultHasher::new();
        self.hash(&mut hasher);
        hasher.finish()
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct QueryCapabilities(u16);

impl QueryCapabilities {
    const WRITE: u16 = 1 << 0;
    const OPTIONAL: u16 = 1 << 1;
    const ENTITY: u16 = 1 << 2;
    const AGGREGATE: u16 = 1 << 3;
    const SELECTOR: u16 = 1 << 4;
    const TEMPORAL: u16 = 1 << 5;
    const BOOLEAN: u16 = 1 << 6;
    const CARDINALITY: u16 = 1 << 7;
    const TRAIT_EXPANSION: u16 = 1 << 8;
    const LIFECYCLE: u16 = 1 << 9;
    const COMPLEX_FILTER: u16 = 1 << 10;

    fn insert(&mut self, capability: u16) {
        self.0 |= capability;
    }

    pub(crate) fn bits(self) -> u16 {
        self.0
    }

    fn intersects(self, mask: u16) -> bool {
        self.0 & mask != 0
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum PredicateScope {
    #[default]
    None,
    Archetype,
    Row,
}

#[derive(Clone, Copy)]
enum DeclaredStructuralFilter {
    With(TypeId),
    Without(TypeId),
}

#[derive(Clone, Copy)]
enum DeclaredProjection {
    Entity {
        selectors: usize,
    },
    Component {
        type_id: TypeId,
        required: bool,
        writes: bool,
        selectors: usize,
        row_order: usize,
    },
    Amount {
        type_id: TypeId,
        selectors: usize,
        row_order: usize,
    },
}

#[derive(Clone, Copy)]
pub(crate) struct ConcreteRequirement {
    pub(crate) type_id: TypeId,
    pub(crate) component_id: ComponentId,
}

#[derive(Clone, Copy)]
pub(crate) struct ConcreteProjection {
    pub(crate) requirement: ConcreteRequirement,
    pub(crate) required: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct ConcreteQuerySpec {
    pub(crate) components: [Option<ConcreteProjection>; MAX_QUERY_COMPONENTS],
    pub(crate) component_count: usize,
    pub(crate) amounts: [Option<ConcreteRequirement>; MAX_QUERY_PROJECTIONS],
    pub(crate) amount_count: usize,
    pub(crate) predicate: StructuralPredicate,
}

impl ConcreteQuerySpec {
    pub(crate) fn anchor(&self, scene: &Scene) -> Option<ComponentId> {
        self.components[..self.component_count]
            .iter()
            .flatten()
            .filter(|projection| projection.required)
            .map(|projection| projection.requirement.component_id)
            .min_by_key(|component| scene.archetypes().archetypes_with(*component).len())
    }

    pub(crate) fn requirements(&self) -> impl Iterator<Item = ConcreteRequirement> + '_ {
        self.components[..self.component_count]
            .iter()
            .flatten()
            .map(|projection| projection.requirement)
            .chain(self.amounts[..self.amount_count].iter().flatten().copied())
            .chain(self.predicate.requirements())
    }
}

pub(crate) struct QueryDeclaration {
    query_id: QueryId,
    capabilities: QueryCapabilities,
    predicate_scope: PredicateScope,
    projections: [Option<DeclaredProjection>; MAX_QUERY_PROJECTIONS],
    projection_count: usize,
    row_order: usize,
    structural_filters: [Option<DeclaredStructuralFilter>; MAX_STRUCTURAL_FILTERS],
    structural_filter_count: usize,
    layout: Option<QueryLayout>,
    filters: Option<QueryFilterState>,
}

impl QueryDeclaration {
    pub(crate) fn preflight<'a, Data, Filters>(query_id: QueryId, scene: &Scene) -> Self
    where
        Data: QueryDataDeclaration<'a>,
        Filters: QueryFilterDeclaration,
    {
        debug_assert_eq!(query_id, QueryId::of::<Data, Filters>());
        let mut declaration = Self {
            query_id,
            capabilities: QueryCapabilities::default(),
            predicate_scope: PredicateScope::None,
            projections: [None; MAX_QUERY_PROJECTIONS],
            projection_count: 0,
            row_order: 0,
            structural_filters: [None; MAX_STRUCTURAL_FILTERS],
            structural_filter_count: 0,
            layout: None,
            filters: None,
        };
        Data::declare(scene, &mut declaration);
        Filters::declare(scene, &mut declaration);
        declaration
    }

    pub(crate) fn materialize_legacy<'a, Data, Filters>(&mut self, scene: &Scene)
    where
        Data: QueryData<'a>,
        Filters: QueryFilterSet,
    {
        let layout = Data::layout();
        self.validate_layout(&layout);
        let filters = typed_filters::<Filters>(scene);
        self.validate_structural_filters(&filters);
        self.layout = Some(layout);
        self.filters = Some(filters);
    }

    pub(crate) fn into_legacy(self) -> (QueryLayout, QueryFilterState) {
        (
            self.layout.expect("query layout was not materialized"),
            self.filters.expect("query filters were not materialized"),
        )
    }

    pub(crate) fn query_id(&self) -> QueryId {
        self.query_id
    }

    pub(crate) fn capabilities(&self) -> QueryCapabilities {
        self.capabilities
    }

    pub(crate) fn concrete_eligible(&self) -> bool {
        let unsupported = QueryCapabilities::TEMPORAL
            | QueryCapabilities::TRAIT_EXPANSION
            | QueryCapabilities::LIFECYCLE
            | QueryCapabilities::COMPLEX_FILTER;
        !self.capabilities.intersects(unsupported)
            && self.structural_filters[..self.structural_filter_count]
                .iter()
                .all(Option::is_some)
    }

    pub(crate) fn structural_filter_count(&self) -> usize {
        self.structural_filter_count
    }

    pub(crate) fn concrete_spec<Filters: QueryFilterSet>(
        &self,
        scene: &Scene,
    ) -> Option<ConcreteQuerySpec> {
        if !self.concrete_eligible() {
            return None;
        }
        let predicate = StructuralPredicate::compile(&Filters::expression(scene), scene)?;

        let mut components = [None; MAX_QUERY_COMPONENTS];
        let mut component_count = 0;
        for projection in self.projections[..self.projection_count].iter().flatten() {
            let DeclaredProjection::Component {
                type_id, required, ..
            } = projection
            else {
                continue;
            };
            let component_id = scene.component_id(*type_id)?;
            components[component_count] = Some(ConcreteProjection {
                requirement: ConcreteRequirement {
                    type_id: *type_id,
                    component_id,
                },
                required: *required,
            });
            component_count += 1;
        }

        let mut amounts = [None; MAX_QUERY_PROJECTIONS];
        let mut amount_count = 0;
        for projection in self.projections[..self.projection_count].iter().flatten() {
            let DeclaredProjection::Amount { type_id, .. } = projection else {
                continue;
            };
            amounts[amount_count] = Some(ConcreteRequirement {
                type_id: *type_id,
                component_id: scene.component_id(*type_id)?,
            });
            amount_count += 1;
        }

        Some(ConcreteQuerySpec {
            components,
            component_count,
            amounts,
            amount_count,
            predicate,
        })
    }

    pub(crate) fn fallback_reason(&self) -> Option<&'static str> {
        let capabilities = self.capabilities;
        if capabilities.intersects(QueryCapabilities::AGGREGATE) {
            Some("aggregate data")
        } else if capabilities.intersects(QueryCapabilities::SELECTOR) {
            Some("data selector")
        } else if capabilities.intersects(QueryCapabilities::LIFECYCLE) {
            Some("lifecycle predicate")
        } else if capabilities.intersects(QueryCapabilities::TEMPORAL) {
            Some("temporal predicate")
        } else if capabilities.intersects(QueryCapabilities::BOOLEAN) {
            Some("boolean predicate")
        } else if capabilities.intersects(QueryCapabilities::CARDINALITY) {
            Some("cardinality predicate")
        } else if capabilities.intersects(QueryCapabilities::TRAIT_EXPANSION) {
            Some("trait expansion")
        } else if capabilities.intersects(QueryCapabilities::COMPLEX_FILTER) {
            Some("complex structural predicate")
        } else {
            None
        }
    }

    pub(crate) fn predicate_scope(&self) -> u8 {
        self.predicate_scope as u8
    }

    pub(crate) fn validate_layout(&self, layout: &QueryLayout) {
        let mut component_index = 0;
        let mut amount_index = 0;
        let mut entity_selectors = 0;

        for projection in self.projections[..self.projection_count].iter().flatten() {
            match projection {
                DeclaredProjection::Entity { selectors } => {
                    entity_selectors += selectors;
                }
                DeclaredProjection::Component {
                    type_id,
                    required,
                    writes,
                    selectors,
                    row_order,
                } => {
                    let component = &layout.components[component_index];
                    assert_eq!(component.type_id, *type_id);
                    assert_eq!(component.required, *required);
                    assert_eq!(component.writes, *writes);
                    assert_eq!(component.ranges.len(), *selectors);
                    assert_eq!(component.row_order, *row_order);
                    component_index += 1;
                }
                DeclaredProjection::Amount {
                    type_id,
                    selectors,
                    row_order,
                } => {
                    let amount = &layout.amounts[amount_index];
                    assert_eq!(amount.type_id, *type_id);
                    assert_eq!(amount.ranges.len(), *selectors);
                    assert_eq!(amount.row_order, *row_order);
                    amount_index += 1;
                }
            }
        }

        assert_eq!(component_index, layout.components.len());
        assert_eq!(amount_index, layout.amounts.len());
        assert_eq!(entity_selectors, layout.entity_ranges.len());
    }

    fn validate_structural_filters(&self, filters: &QueryFilterState) {
        if self.capabilities.intersects(
            QueryCapabilities::BOOLEAN
                | QueryCapabilities::CARDINALITY
                | QueryCapabilities::TEMPORAL
                | QueryCapabilities::LIFECYCLE,
        ) {
            return;
        }
        let simple = filters
            .simple
            .as_ref()
            .expect("simple query declaration produced a non-structural filter");
        for filter in self.structural_filters[..self.structural_filter_count]
            .iter()
            .flatten()
        {
            match filter {
                DeclaredStructuralFilter::With(type_id) => {
                    assert!(simple.with_components.contains(type_id));
                }
                DeclaredStructuralFilter::Without(type_id) => {
                    assert!(simple.without_components.contains(type_id));
                }
            }
        }
    }

    fn push_projection(&mut self, projection: DeclaredProjection) {
        assert!(
            self.projection_count < MAX_QUERY_PROJECTIONS,
            "query fetches more than {MAX_QUERY_PROJECTIONS} values"
        );
        self.projections[self.projection_count] = Some(projection);
        self.projection_count += 1;
    }

    fn register_target(&mut self, scene: &Scene, type_id: TypeId) {
        let targets = scene.query_targets(type_id);
        if targets.is_empty()
            || targets
                .iter()
                .any(|target| target.component_type != type_id)
        {
            self.capabilities.insert(QueryCapabilities::TRAIT_EXPANSION);
        }
    }

    fn push_component(&mut self, scene: &Scene, type_id: TypeId, writes: bool) {
        let component_count = self.projections[..self.projection_count]
            .iter()
            .flatten()
            .filter(|projection| matches!(projection, DeclaredProjection::Component { .. }))
            .count();
        assert!(
            component_count < MAX_QUERY_COMPONENTS,
            "query fetches more than {MAX_QUERY_COMPONENTS} components"
        );

        for projection in self.projections[..self.projection_count].iter().flatten() {
            if let DeclaredProjection::Component {
                type_id: existing,
                writes: existing_writes,
                ..
            } = projection
            {
                assert!(
                    *existing != type_id || (!*existing_writes && !writes),
                    "query called with duplicate component types"
                );
            }
        }

        self.register_target(scene, type_id);
        if writes {
            self.capabilities.insert(QueryCapabilities::WRITE);
        }
        let row_order = self.row_order;
        self.row_order += 1;
        self.push_projection(DeclaredProjection::Component {
            type_id,
            required: true,
            writes,
            selectors: 0,
            row_order,
        });
    }

    fn push_entity(&mut self) {
        self.capabilities.insert(QueryCapabilities::ENTITY);
        self.push_projection(DeclaredProjection::Entity { selectors: 0 });
    }

    fn push_amount(&mut self, scene: &Scene, type_id: TypeId) {
        self.register_target(scene, type_id);
        self.capabilities.insert(QueryCapabilities::AGGREGATE);
        let row_order = self.row_order;
        self.row_order += 1;
        self.push_projection(DeclaredProjection::Amount {
            type_id,
            selectors: 0,
            row_order,
        });
    }

    fn make_last_optional(&mut self) {
        let projection = self.projections[..self.projection_count]
            .iter_mut()
            .rev()
            .flatten()
            .next()
            .expect("optional query data has no projection");
        match projection {
            DeclaredProjection::Component { required, .. } => *required = false,
            _ => panic!("only component projections can be optional"),
        }
        self.capabilities.insert(QueryCapabilities::OPTIONAL);
    }

    fn select_last(&mut self) {
        let projection = self.projections[..self.projection_count]
            .iter_mut()
            .rev()
            .flatten()
            .next()
            .expect("query selector has no projection");
        match projection {
            DeclaredProjection::Entity { selectors }
            | DeclaredProjection::Component { selectors, .. }
            | DeclaredProjection::Amount { selectors, .. } => *selectors += 1,
        }
        self.capabilities.insert(QueryCapabilities::SELECTOR);
    }

    fn mark_filter_target(&mut self, scene: &Scene, type_id: TypeId) {
        self.register_target(scene, type_id);
        self.predicate_scope = self.predicate_scope.max(PredicateScope::Archetype);
    }

    fn push_structural_filter(&mut self, filter: DeclaredStructuralFilter) {
        if self.structural_filter_count == MAX_STRUCTURAL_FILTERS {
            self.capabilities.insert(QueryCapabilities::COMPLEX_FILTER);
            return;
        }
        self.structural_filters[self.structural_filter_count] = Some(filter);
        self.structural_filter_count += 1;
    }

    fn mark_cardinality(&mut self) {
        self.capabilities.insert(QueryCapabilities::CARDINALITY);
    }

    fn mark_temporal(&mut self) {
        self.capabilities.insert(QueryCapabilities::TEMPORAL);
        self.predicate_scope = PredicateScope::Row;
    }

    fn mark_boolean(&mut self) {
        self.capabilities.insert(QueryCapabilities::BOOLEAN);
    }

    fn mark_lifecycle(&mut self) {
        self.capabilities.insert(QueryCapabilities::LIFECYCLE);
        self.mark_temporal();
    }
}
