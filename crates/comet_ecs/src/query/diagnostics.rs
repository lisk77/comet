#[cfg(feature = "diagnostics")]
use super::{QueryAccess, QueryId, QueryLayout};

#[cfg(feature = "diagnostics")]
use comet_diagnostics::Diagnostics;

#[cfg(feature = "diagnostics")]
use serde::Serialize;

#[cfg(feature = "diagnostics")]
use std::{any::type_name, time::Instant};

#[cfg(feature = "diagnostics")]
pub(crate) struct QueryDiagnostics {
    output: Diagnostics,
    started: Instant,
    planning_started: Option<Instant>,
    record: QueryDiagnosticRecord,
}

#[cfg(feature = "diagnostics")]
#[derive(Serialize)]
struct QueryDiagnosticRecord {
    data: &'static str,
    filter: &'static str,
    mutable: bool,
    query_id: u64,
    capabilities: u16,
    predicate_scope: u8,
    concrete_eligible: bool,
    structural_filters: usize,
    backend: &'static str,
    fallback_reason: Option<&'static str>,
    construction_ns: u128,
    planning_ns: u128,
    execution_ns: u128,
    archetypes_total: usize,
    archetypes_inspected: usize,
    cache_hits: usize,
    cache_misses: usize,
    query_state_hits: usize,
    query_state_misses: usize,
    query_state_refreshes: usize,
    query_state_rebuilds: usize,
    query_state_evictions: usize,
    component_targets: usize,
    amount_targets: usize,
    entity_selectors: usize,
    row_selectors: usize,
    planned_combinations: usize,
    accesses: usize,
    planned_rows: usize,
    filtered_accesses: usize,
    entity_selection_rows: usize,
    row_selection_rows: usize,
    temporal_rows_evaluated: usize,
    temporal_component_lookups: usize,
    temporal_dense_lookups: usize,
    temporal_spawn_lookups: usize,
    temporal_accesses_skipped: usize,
    temporal_rows_skipped: usize,
    temporal_chunks_skipped: usize,
    temporal_chunk_rows_skipped: usize,
    rows_considered: usize,
    rows_rejected: usize,
    rows_yielded: usize,
}

#[cfg(feature = "diagnostics")]
impl QueryDiagnostics {
    pub(crate) fn new<Data, Filter>(
        mutable: bool,
        archetypes_total: usize,
        query_id: QueryId,
    ) -> Self {
        Self {
            output: Diagnostics::from_env(),
            started: Instant::now(),
            planning_started: None,
            record: QueryDiagnosticRecord {
                data: type_name::<Data>(),
                filter: type_name::<Filter>(),
                mutable,
                query_id: query_id.diagnostic_hash(),
                capabilities: 0,
                predicate_scope: 0,
                concrete_eligible: false,
                structural_filters: 0,
                backend: "unplanned",
                fallback_reason: None,
                construction_ns: 0,
                planning_ns: 0,
                execution_ns: 0,
                archetypes_total,
                archetypes_inspected: 0,
                cache_hits: 0,
                cache_misses: 0,
                query_state_hits: 0,
                query_state_misses: 0,
                query_state_refreshes: 0,
                query_state_rebuilds: 0,
                query_state_evictions: 0,
                component_targets: 0,
                amount_targets: 0,
                entity_selectors: 0,
                row_selectors: 0,
                planned_combinations: 0,
                accesses: 0,
                planned_rows: 0,
                filtered_accesses: 0,
                entity_selection_rows: 0,
                row_selection_rows: 0,
                temporal_rows_evaluated: 0,
                temporal_component_lookups: 0,
                temporal_dense_lookups: 0,
                temporal_spawn_lookups: 0,
                temporal_accesses_skipped: 0,
                temporal_rows_skipped: 0,
                temporal_chunks_skipped: 0,
                temporal_chunk_rows_skipped: 0,
                rows_considered: 0,
                rows_rejected: 0,
                rows_yielded: 0,
            },
        }
    }

    pub(crate) fn declaration(
        &mut self,
        query_id: QueryId,
        capabilities: u16,
        predicate_scope: u8,
        concrete_eligible: bool,
        structural_filters: usize,
    ) {
        debug_assert_eq!(self.record.query_id, query_id.diagnostic_hash());
        self.record.capabilities = capabilities;
        self.record.predicate_scope = predicate_scope;
        self.record.concrete_eligible = concrete_eligible;
        self.record.structural_filters = structural_filters;
    }

    pub(crate) fn route(&mut self, backend: &'static str, fallback_reason: Option<&'static str>) {
        self.record.backend = backend;
        self.record.fallback_reason = fallback_reason;
    }

    pub(crate) fn begin_planning(&mut self) {
        self.planning_started = Some(Instant::now());
    }

    pub(crate) fn finish_build(
        &mut self,
        layout: &QueryLayout,
        accesses: &[QueryAccess],
        row_selectors: usize,
    ) {
        self.record.planning_ns = self
            .planning_started
            .take()
            .map_or(0, |started| started.elapsed().as_nanos());
        self.record.construction_ns = self.started.elapsed().as_nanos();
        self.record.component_targets = layout.components.len();
        self.record.amount_targets = layout.amounts.len();
        self.record.entity_selectors = layout.entity_ranges.len();
        self.record.row_selectors = row_selectors;
        self.record.accesses = accesses.len();
        self.record.planned_rows = accesses.iter().map(|access| access.len).sum();
    }

    pub(crate) fn finish_concrete_build(
        &mut self,
        component_targets: usize,
        amount_targets: usize,
        entity_selectors: usize,
        row_selectors: usize,
        accesses: &[QueryAccess],
    ) {
        self.record.planning_ns = self
            .planning_started
            .take()
            .map_or(0, |started| started.elapsed().as_nanos());
        self.record.construction_ns = self.started.elapsed().as_nanos();
        self.record.component_targets = component_targets;
        self.record.amount_targets = amount_targets;
        self.record.entity_selectors = entity_selectors;
        self.record.row_selectors = row_selectors;
        self.record.accesses = accesses.len();
        self.record.planned_rows = accesses.iter().map(|access| access.len).sum();
    }

    pub(crate) fn inspect_archetype(&mut self) {
        self.record.archetypes_inspected += 1;
    }

    pub(crate) fn cache_hit(&mut self) {
        self.record.cache_hits += 1;
    }

    pub(crate) fn cache_miss(&mut self) {
        self.record.cache_misses += 1;
    }

    pub(crate) fn query_state_hit(&mut self) {
        self.record.query_state_hits += 1;
    }

    pub(crate) fn query_state_miss(&mut self) {
        self.record.query_state_misses += 1;
    }

    pub(crate) fn query_state_refresh(&mut self) {
        self.record.query_state_refreshes += 1;
    }

    pub(crate) fn query_state_rebuild(&mut self) {
        self.record.query_state_rebuilds += 1;
    }

    pub(crate) fn query_state_eviction(&mut self) {
        self.record.query_state_evictions += 1;
    }

    pub(crate) fn planned_combinations(&mut self, amount: usize) {
        self.record.planned_combinations += amount;
    }

    pub(crate) fn filtered_access(&mut self) {
        self.record.filtered_accesses += 1;
    }

    pub(crate) fn entity_selection_row(&mut self) {
        self.record.entity_selection_rows += 1;
    }

    pub(crate) fn row_selection_row(&mut self) {
        self.record.row_selection_rows += 1;
    }

    pub(crate) fn temporal_evaluation(
        &mut self,
        component_lookups: usize,
        dense_lookups: usize,
        spawn_lookups: usize,
    ) {
        self.record.temporal_rows_evaluated += 1;
        self.record.temporal_component_lookups += component_lookups;
        self.record.temporal_dense_lookups += dense_lookups;
        self.record.temporal_spawn_lookups += spawn_lookups;
    }

    pub(crate) fn temporal_skip(&mut self, accesses: usize, rows: usize) {
        self.record.temporal_accesses_skipped += accesses;
        self.record.temporal_rows_skipped += rows;
    }

    pub(crate) fn temporal_chunk_skip(&mut self, rows: usize) {
        self.record.temporal_chunks_skipped += 1;
        self.record.temporal_chunk_rows_skipped += rows;
    }

    pub(crate) fn direct_rows(&mut self, amount: usize) {
        self.record.rows_considered += amount;
        self.record.rows_yielded += amount;
    }

    pub(crate) fn row_considered(&mut self) {
        self.record.rows_considered += 1;
    }

    pub(crate) fn row_rejected(&mut self) {
        self.record.rows_rejected += 1;
    }

    pub(crate) fn row_yielded(&mut self) {
        self.record.rows_yielded += 1;
    }

    pub(crate) fn publish(&mut self) {
        self.record.execution_ns = self
            .started
            .elapsed()
            .as_nanos()
            .saturating_sub(self.record.construction_ns);
        self.output.publish("ecs", "query", &self.record);
    }
}

#[cfg(not(feature = "diagnostics"))]
use super::QueryId;

#[cfg(not(feature = "diagnostics"))]
#[derive(Default)]
pub(crate) struct QueryDiagnostics;

#[cfg(not(feature = "diagnostics"))]
impl QueryDiagnostics {
    pub(crate) fn new<Data, Filter>(_: bool, _: usize, _: QueryId) -> Self {
        Self
    }

    pub(crate) fn declaration(&mut self, _: QueryId, _: u16, _: u8, _: bool, _: usize) {}
    pub(crate) fn route(&mut self, _: &'static str, _: Option<&'static str>) {}
    pub(crate) fn begin_planning(&mut self) {}
    pub(crate) fn finish_build<T, U>(&mut self, _: &T, _: &[U], _: usize) {}
    pub(crate) fn finish_concrete_build<T>(
        &mut self,
        _: usize,
        _: usize,
        _: usize,
        _: usize,
        _: &[T],
    ) {
    }
    pub(crate) fn inspect_archetype(&mut self) {}
    pub(crate) fn cache_hit(&mut self) {}
    pub(crate) fn cache_miss(&mut self) {}
    pub(crate) fn query_state_hit(&mut self) {}
    pub(crate) fn query_state_miss(&mut self) {}
    pub(crate) fn query_state_refresh(&mut self) {}
    pub(crate) fn query_state_rebuild(&mut self) {}
    pub(crate) fn query_state_eviction(&mut self) {}
    pub(crate) fn planned_combinations(&mut self, _: usize) {}
    pub(crate) fn filtered_access(&mut self) {}
    pub(crate) fn entity_selection_row(&mut self) {}
    pub(crate) fn row_selection_row(&mut self) {}
    pub(crate) fn temporal_evaluation(&mut self, _: usize, _: usize, _: usize) {}
    pub(crate) fn temporal_skip(&mut self, _: usize, _: usize) {}
    pub(crate) fn temporal_chunk_skip(&mut self, _: usize) {}
    pub(crate) fn direct_rows(&mut self, _: usize) {}
    pub(crate) fn row_considered(&mut self) {}
    pub(crate) fn row_rejected(&mut self) {}
    pub(crate) fn row_yielded(&mut self) {}
    pub(crate) fn publish(&mut self) {}
}
