use super::*;

const QUERY_CHUNK_LEN: usize = crate::component_changes::CHANGE_CHUNK_LEN;

pub(super) fn next_access_row<'a>(
    accesses: &'a mut [QueryAccess],
    idx: &mut usize,
) -> Option<(usize, &'a mut QueryAccess, usize)> {
    while *idx < accesses.len() {
        let access_index = *idx;
        if accesses[access_index].row >= accesses[access_index].len {
            *idx += 1;
            continue;
        }
        let access = &mut accesses[access_index];
        let row = access.row;
        access.row += 1;
        return Some((access_index, access, row));
    }
    None
}

fn rejected_chunk_end(access: &QueryAccess, row: usize, baseline_tick: Tick) -> Option<usize> {
    if row % QUERY_CHUNK_LEN != 0 {
        return None;
    }
    let filter = access.filter.as_ref()?;
    let chunk = row / QUERY_CHUNK_LEN;
    let rejected =
        unsafe { !filter.may_match_chunk(&access.dense_change_state, baseline_tick, chunk) };
    rejected.then_some((row + QUERY_CHUNK_LEN).min(access.len))
}

fn next_candidate_row<'a>(
    accesses: &'a mut [QueryAccess],
    idx: &mut usize,
    baseline_tick: Tick,
    diagnostics: &mut QueryDiagnostics,
) -> Option<(usize, &'a mut QueryAccess, usize)> {
    while *idx < accesses.len() {
        let access_index = *idx;
        if accesses[access_index].row >= accesses[access_index].len {
            *idx += 1;
            continue;
        }
        let row = accesses[access_index].row;
        if let Some(end) = rejected_chunk_end(&accesses[access_index], row, baseline_tick) {
            diagnostics.temporal_chunk_skip(end - row);
            accesses[access_index].row = end;
            continue;
        }
        let access = &mut accesses[access_index];
        access.row += 1;
        return Some((access_index, access, row));
    }
    None
}

#[inline(always)]
pub(super) unsafe fn fetch_entity(
    entities: *const Entity,
    len: usize,
    row: usize,
) -> Option<Entity> {
    unsafe { <Entity as EntityFetch>::get(entities, len, row) }
}

#[inline(always)]
unsafe fn row_matches(
    access: &QueryAccess,
    entity: Entity,
    row: usize,
    baseline_tick: Tick,
) -> (bool, usize, usize, usize, bool) {
    let Some(filter) = access.filter.as_ref() else {
        return (true, 0, 0, 0, false);
    };
    let component_lookups = 0;
    let mut dense_lookups = 0;
    let mut spawn_lookups = 0;
    let matched = unsafe {
        filter.matches(
            &access.dense_change_state,
            access.spawn_ticks,
            entity,
            row,
            baseline_tick,
            &mut dense_lookups,
            &mut spawn_lookups,
        )
    };
    (
        matched,
        component_lookups,
        dense_lookups,
        spawn_lookups,
        true,
    )
}

impl<'a, Data, Filters> Query<'a, Data, Filters> {
    fn remaining_rows(&self) -> usize {
        self.accesses
            .iter()
            .map(|access| access.len.saturating_sub(access.row))
            .sum()
    }

    fn prepare_temporal_accesses(&mut self) {
        if self.temporal_prepared {
            return;
        }
        if self.direct {
            self.temporal_prepared = true;
            return;
        }

        let mut skipped_accesses = 0;
        let mut skipped_rows = 0;
        for access in &mut self.accesses {
            let rejected = access.filter.as_ref().is_some_and(|filter| unsafe {
                !filter.may_match(&access.dense_change_state, self.baseline_tick)
            });
            if rejected {
                skipped_accesses += 1;
                skipped_rows += access.len;
                access.len = 0;
            }
        }
        self.diagnostics
            .temporal_skip(skipped_accesses, skipped_rows);
        self.temporal_prepared = true;
    }

    fn prepare_entity_selection(&mut self)
    where
        Data: QueryData<'a>,
    {
        if self.entity_ranges.is_empty() || self.selected_entities.is_some() {
            return;
        }

        let mut seen = HashSet::new();
        let mut entities = Vec::new();
        for access in &self.accesses {
            let mut row = 0;
            while row < access.len {
                if let Some(end) = rejected_chunk_end(access, row, self.baseline_tick) {
                    self.diagnostics.temporal_chunk_skip(end - row);
                    row = end;
                    continue;
                }
                let current_row = row;
                row += 1;
                self.diagnostics.entity_selection_row();
                let Some(entity) =
                    (unsafe { fetch_entity(access.entities, access.len, current_row) })
                else {
                    continue;
                };
                let (matched, component_lookups, dense_lookups, spawn_lookups, temporal) =
                    unsafe { row_matches(access, entity, current_row, self.baseline_tick) };
                if temporal {
                    self.diagnostics.temporal_evaluation(
                        component_lookups,
                        dense_lookups,
                        spawn_lookups,
                    );
                }
                if matched && seen.insert(entity) {
                    entities.push(entity);
                }
            }
        }

        for range in &self.entity_ranges {
            entities = range.select(entities);
        }
        self.selected_entities = Some(entities.into_iter().collect());
    }

    fn prepare_row_selection(&mut self)
    where
        Data: QueryData<'a>,
    {
        if self.row_ranges.is_empty() || self.selected_rows.is_some() {
            return;
        }

        let mut rows = Vec::new();
        for (access_index, access) in self.accesses.iter().enumerate() {
            let mut row = 0;
            while row < access.len {
                if let Some(end) = rejected_chunk_end(access, row, self.baseline_tick) {
                    self.diagnostics.temporal_chunk_skip(end - row);
                    row = end;
                    continue;
                }
                let current_row = row;
                row += 1;
                self.diagnostics.row_selection_row();
                let Some(entity) =
                    (unsafe { fetch_entity(access.entities, access.len, current_row) })
                else {
                    continue;
                };
                let (matched, component_lookups, dense_lookups, spawn_lookups, temporal) =
                    unsafe { row_matches(access, entity, current_row, self.baseline_tick) };
                if temporal {
                    self.diagnostics.temporal_evaluation(
                        component_lookups,
                        dense_lookups,
                        spawn_lookups,
                    );
                }
                if matched
                    && self
                        .selected_entities
                        .as_ref()
                        .is_none_or(|entities| entities.contains(&entity))
                {
                    rows.push((access_index, current_row));
                }
            }
        }

        for range in &self.row_ranges {
            rows = range.select(rows);
        }
        self.selected_rows = Some(rows.into_iter().collect());
    }

    fn next_concrete(&mut self) -> Option<Data::Item>
    where
        Data: QueryData<'a>,
    {
        let (_, access, row) = next_access_row(&mut self.accesses, &mut self.idx)?;
        self.diagnostics.row_considered();
        unsafe {
            let entity = fetch_entity(access.entities, access.len, row)?;
            Data::mark_changed(
                &mut access.dense_change_state,
                access.component_event_tick,
                row,
                &access.columns,
                &access.component_columns,
            );
            let item = Data::fetch(
                entity,
                &access.columns,
                &access.casters,
                &access.amounts[..access.amount_count],
                row,
            );
            if item.is_some() {
                self.diagnostics.row_yielded();
            }
            item
        }
    }

    fn for_each_concrete<F>(&mut self, f: &mut F)
    where
        Data: QueryData<'a>,
        F: FnMut(Data::Item),
    {
        for access in &mut self.accesses {
            while access.row < access.len {
                let row = access.row;
                access.row += 1;
                self.diagnostics.row_considered();
                unsafe {
                    let Some(entity) = fetch_entity(access.entities, access.len, row) else {
                        return;
                    };
                    Data::mark_changed(
                        &mut access.dense_change_state,
                        access.component_event_tick,
                        row,
                        &access.columns,
                        &access.component_columns,
                    );
                    let Some(item) = Data::fetch(
                        entity,
                        &access.columns,
                        &access.casters,
                        &access.amounts[..access.amount_count],
                        row,
                    ) else {
                        return;
                    };
                    self.diagnostics.row_yielded();
                    f(item);
                }
            }
        }
        self.idx = self.accesses.len();
    }
}

impl<'a, Data: QueryData<'a>, Filters> Iterator for Query<'a, Data, Filters> {
    type Item = Data::Item;

    fn next(&mut self) -> Option<Self::Item> {
        if self.direct {
            return self.next_concrete();
        }
        self.prepare_temporal_accesses();
        self.prepare_entity_selection();
        self.prepare_row_selection();
        loop {
            let baseline_tick = self.baseline_tick;
            let (access_index, access, row) = next_candidate_row(
                &mut self.accesses,
                &mut self.idx,
                baseline_tick,
                &mut self.diagnostics,
            )?;
            self.diagnostics.row_considered();
            unsafe {
                let entity = fetch_entity(access.entities, access.len, row)?;
                let (matched, component_lookups, dense_lookups, spawn_lookups, temporal) =
                    row_matches(access, entity, row, baseline_tick);
                if temporal {
                    self.diagnostics.temporal_evaluation(
                        component_lookups,
                        dense_lookups,
                        spawn_lookups,
                    );
                }
                if !matched
                    || self
                        .selected_entities
                        .as_ref()
                        .is_some_and(|entities| !entities.contains(&entity))
                    || self
                        .selected_rows
                        .as_ref()
                        .is_some_and(|rows| !rows.contains(&(access_index, row)))
                {
                    self.diagnostics.row_rejected();
                    continue;
                }
                Data::mark_changed(
                    &mut access.dense_change_state,
                    access.component_event_tick,
                    row,
                    &access.columns,
                    &access.component_columns,
                );
                let item = Data::fetch(
                    entity,
                    &access.columns,
                    &access.casters,
                    &access.amounts[..access.amount_count],
                    row,
                );
                if item.is_some() {
                    self.diagnostics.row_yielded();
                }
                return item;
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.remaining_rows();
        if self.direct {
            (remaining, Some(remaining))
        } else {
            (0, Some(remaining))
        }
    }

    fn for_each<F>(mut self, mut f: F)
    where
        Self: Sized,
        F: FnMut(Self::Item),
    {
        if self.direct {
            self.for_each_concrete(&mut f);
            return;
        }
        while let Some(item) = self.next() {
            f(item);
        }
    }

    fn count(mut self) -> usize {
        if self.direct
            && self
                .accesses
                .iter()
                .all(|access| !access.dense_change_state.writable())
        {
            let remaining = self.remaining_rows();
            self.diagnostics.direct_rows(remaining);
            return remaining;
        }

        let mut count = 0;
        while self.next().is_some() {
            count += 1;
        }
        count
    }
}
