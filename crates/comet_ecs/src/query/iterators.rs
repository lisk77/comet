use super::binding::LazyShared;
use super::{query_types::Selection, *};
use std::ops::ControlFlow;

const QUERY_CHUNK_LEN: usize = crate::component_changes::CHANGE_CHUNK_LEN;

#[inline(never)]
fn advance_access<'s>(
    accesses: &'s mut Vec<QueryAccess>,
    idx: &mut usize,
    lazy_shared: Option<&mut LazyShared<'_>>,
) -> Option<&'s mut QueryAccess> {
    if let Some(lazy) = lazy_shared {
        while let Some(access) = lazy.bind_next() {
            if access.len != 0 {
                if let Some(current) = accesses.first_mut() {
                    *current = access;
                } else {
                    accesses.reserve_exact(1);
                    accesses.push(access);
                }
                return accesses.first_mut();
            }
        }
    } else {
        while *idx < accesses.len() {
            let access = &accesses[*idx];
            if access.row < access.len {
                return accesses.get_mut(*idx);
            }
            *idx += 1;
        }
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
) -> Option<(&'a mut QueryAccess, usize)> {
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
        return Some((access, row));
    }
    None
}

#[inline(always)]
fn matching_entity(
    access: &QueryAccess,
    row: usize,
    baseline_tick: Tick,
    diagnostics: &mut QueryDiagnostics,
) -> Option<Entity> {
    let entity = unsafe { access.entity(row) }?;
    let Some(filter) = access.filter.as_ref() else {
        return Some(entity);
    };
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
    diagnostics.temporal_evaluation(0, dense_lookups, spawn_lookups);
    matched.then_some(entity)
}

impl<'a, Data: QueryItem<'a>, Filters> Query<'a, Data, Filters> {
    fn remaining_rows(&self) -> usize {
        let bound_rows: usize = self
            .accesses
            .iter()
            .skip(self.idx)
            .map(|access| access.len.saturating_sub(access.row))
            .sum();
        bound_rows
            + self.cursor.as_ref().map_or(0, |cursor| cursor.rows.len())
            + self
                .lazy_shared
                .as_ref()
                .map_or(0, |lazy| lazy.remaining_rows())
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

    pub(super) fn rebase_selection(&mut self) {
        match &mut self.selection {
            Selection::All => {}
            Selection::Buffered { rows, .. } => *rows = None,
            Selection::Stream { .. } => {
                self.prepare_temporal_accesses();
                let limit = (
                    self.idx,
                    self.accesses.get(self.idx).map_or(0, |access| access.row),
                );
                let mut prefix = 0;
                self.scan_matches(limit, false, false, |_, _, _| prefix += 1);
                if let Selection::Stream { rank, .. } = &mut self.selection {
                    *rank = prefix;
                }
            }
        }
    }

    fn scan_matches(
        &mut self,
        limit: (usize, usize),
        entity_selection: bool,
        row_selection: bool,
        mut visit: impl FnMut(usize, usize, Entity),
    ) {
        for (index, access) in self
            .accesses
            .iter()
            .enumerate()
            .take(limit.0.saturating_add(1))
        {
            let end = if index == limit.0 {
                access.len.min(limit.1)
            } else {
                access.len
            };
            let mut row = 0;
            while row < end {
                if let Some(chunk_end) = rejected_chunk_end(access, row, self.baseline_tick) {
                    let chunk_end = chunk_end.min(end);
                    self.diagnostics.temporal_chunk_skip(chunk_end - row);
                    row = chunk_end;
                    continue;
                }
                if entity_selection {
                    self.diagnostics.entity_selection_row();
                }
                if row_selection {
                    self.diagnostics.row_selection_row();
                }
                if let Some(entity) =
                    matching_entity(access, row, self.baseline_tick, &mut self.diagnostics)
                {
                    visit(index, row, entity);
                }
                row += 1;
            }
        }
    }

    fn prepare_filtered(&mut self) {
        self.prepare_temporal_accesses();
        let Selection::Buffered {
            selectors,
            rows: None,
            ..
        } = &self.selection
        else {
            return;
        };
        let by_entity = !selectors.entities.is_empty();
        let by_row = !selectors.results.is_empty();
        let entity_tail = selectors.entities.iter().any(|range| range.needs_length());
        let entity_window = Selector::window(&selectors.entities, usize::MAX);
        let mut rows = Vec::new();
        let mut ranks = HashMap::new();
        self.scan_matches(
            (self.accesses.len(), 0),
            by_entity,
            by_row,
            |index, row, entity| {
                if by_entity {
                    let next_rank = ranks.len();
                    let rank = if let Some(&rank) = ranks.get(&entity) {
                        rank
                    } else if entity_tail || next_rank < entity_window.end {
                        ranks.insert(entity, next_rank);
                        next_rank
                    } else {
                        return;
                    };
                    if !entity_tail && !entity_window.contains(&rank) {
                        return;
                    }
                }
                rows.push((index, row, entity));
            },
        );

        let Selection::Buffered {
            selectors,
            rows: selected,
            ..
        } = &mut self.selection
        else {
            unreachable!();
        };
        if entity_tail {
            let window = Selector::window(&selectors.entities, ranks.len());
            rows.retain(|(_, _, entity)| window.contains(&ranks[entity]));
        }
        let window = Selector::window(&selectors.results, rows.len());
        rows.truncate(window.end);
        let cursor = (
            self.idx,
            self.accesses.get(self.idx).map_or(0, |access| access.row),
        );
        let start = window
            .start
            .max(rows.partition_point(|&(index, row, _)| (index, row) < cursor));
        rows.drain(..start);
        *selected = Some(rows.into_iter());
    }

    #[inline(always)]
    fn next_unfiltered(&mut self) -> Option<Data::Item>
    where
        Data: QueryData<'a>,
    {
        let access = match self.accesses.get_mut(self.idx) {
            Some(access) if access.row < access.len => access,
            _ => advance_access(&mut self.accesses, &mut self.idx, self.lazy_shared.as_mut())?,
        };
        let row = access.row;
        access.row += 1;
        self.diagnostics.row_considered();
        let item = Self::fetch(access, row);
        if item.is_some() {
            self.diagnostics.row_yielded();
        }
        item
    }

    #[cold]
    #[inline(never)]
    fn bind_next_result(&mut self) -> Option<Data::Item>
    where
        Data: QueryData<'a>,
    {
        if self
            .accesses
            .first()
            .is_some_and(|access| access.row < access.len)
        {
            return self.next_unfiltered();
        }
        match self.lazy_shared.as_mut()?.bind_next_cursor::<Data>()? {
            Ok(mut cursor) => {
                let row = cursor
                    .rows
                    .next()
                    .expect("bound cursor starts with a live row");
                self.diagnostics.row_considered();
                self.diagnostics.row_yielded();
                let item = unsafe { Data::fetch_cursor(&cursor.columns, row) };
                self.cursor = Some(cursor);
                Some(item)
            }
            Err(access) => {
                if let Some(current) = self.accesses.first_mut() {
                    *current = access;
                } else {
                    self.accesses.push(access);
                }
                self.next_unfiltered()
            }
        }
    }

    fn fold_unfiltered<B, F>(mut self, mut value: B, mut f: F) -> B
    where
        Data: QueryData<'a>,
        F: FnMut(B, Data::Item) -> B,
    {
        if let Some(cursor) = self.cursor.take() {
            for row in cursor.rows {
                self.diagnostics.row_considered();
                let item = unsafe { Data::fetch_cursor(&cursor.columns, row) };
                self.diagnostics.row_yielded();
                value = f(value, item);
            }
        }
        let mut fold_access = |access: &mut QueryAccess, mut value| {
            if access.row >= access.len {
                return ControlFlow::Continue(value);
            }
            if !access.per_row {
                let value = if access.has_casters {
                    Self::fold_bound::<false, _, _>(access, value, &mut f, &mut self.diagnostics)
                } else {
                    Self::fold_bound::<true, _, _>(access, value, &mut f, &mut self.diagnostics)
                };
                return ControlFlow::Continue(value);
            }
            for row in access.row..access.len {
                self.diagnostics.row_considered();
                let Some(item) = Self::fetch(access, row) else {
                    return ControlFlow::Break(value);
                };
                self.diagnostics.row_yielded();
                value = f(value, item);
            }
            ControlFlow::Continue(value)
        };
        for access in &mut self.accesses[self.idx..] {
            match fold_access(access, value) {
                ControlFlow::Continue(next) => value = next,
                ControlFlow::Break(result) => return result,
            }
        }
        if let Some(mut lazy) = self.lazy_shared {
            while let Some(mut access) = lazy.bind_next() {
                match fold_access(&mut access, value) {
                    ControlFlow::Continue(next) => value = next,
                    ControlFlow::Break(result) => return result,
                }
            }
        }
        value
    }

    #[inline]
    fn fold_bound<const DIRECT: bool, B, F>(
        access: &mut QueryAccess,
        mut value: B,
        f: &mut F,
        diagnostics: &mut QueryDiagnostics,
    ) -> B
    where
        Data: QueryData<'a>,
        F: FnMut(B, Data::Item) -> B,
    {
        let bound = unsafe { Data::bind::<DIRECT>(&mut RowFetch::new(access, 0)) };
        for row in access.row..access.len {
            diagnostics.row_considered();
            let item = unsafe { Data::fetch_bound(&bound, access, row) };
            diagnostics.row_yielded();
            value = f(value, item);
        }
        value
    }
}

impl<'a, Data: QueryItem<'a>, Filters> Query<'a, Data, Filters> {
    #[inline]
    fn next_filtered<Item>(
        &mut self,
        fetch: impl FnOnce(&mut QueryAccess, usize) -> Option<Item>,
    ) -> Option<Item> {
        let baseline = self.baseline_tick;
        let (access, row) = if let Selection::Buffered {
            rows: Some(rows),
            recheck,
            ..
        } = &mut self.selection
        {
            loop {
                let (index, row, _) = rows.next()?;
                self.idx = index;
                let access = &mut self.accesses[index];
                access.row = row + 1;
                self.diagnostics.row_considered();
                if !*recheck
                    || matching_entity(access, row, baseline, &mut self.diagnostics).is_some()
                {
                    break (access, row);
                }
                self.diagnostics.row_rejected();
            }
        } else {
            loop {
                if matches!(&self.selection, Selection::Stream { window, rank } if *rank >= window.end)
                {
                    return None;
                }
                let (access, row) = next_candidate_row(
                    &mut self.accesses,
                    &mut self.idx,
                    baseline,
                    &mut self.diagnostics,
                )?;
                self.diagnostics.row_considered();
                if matching_entity(access, row, baseline, &mut self.diagnostics).is_some() {
                    if let Selection::Stream { window, rank } = &mut self.selection {
                        self.diagnostics.row_selection_row();
                        *rank += 1;
                        if *rank <= window.start {
                            self.diagnostics.row_rejected();
                            continue;
                        }
                    }
                    break (access, row);
                }
                self.diagnostics.row_rejected();
            }
        };
        let item = fetch(access, row);
        if item.is_some() {
            self.diagnostics.row_yielded();
        }
        item
    }

    #[inline]
    fn fetch(access: &mut QueryAccess, row: usize) -> Option<Data::Item>
    where
        Data: QueryData<'a>,
    {
        unsafe { Data::fetch(&mut RowFetch::new(access, row)) }
    }
}

impl<'a, Data: QueryData<'a>, Filters> Iterator for Query<'a, Data, Filters> {
    type Item = Data::Item;

    fn next(&mut self) -> Option<Self::Item> {
        if Data::WIDE_FETCH {
            if let Some(cursor) = &mut self.cursor {
                if let Some(row) = cursor.rows.next() {
                    self.diagnostics.row_considered();
                    self.diagnostics.row_yielded();
                    return Some(unsafe { Data::fetch_cursor(&cursor.columns, row) });
                }
            }
            if self.retain_binding {
                return self.bind_next_result();
            }
        }
        if self.direct {
            return self.next_unfiltered();
        }
        if !self.temporal_prepared {
            self.prepare_filtered();
        }
        self.next_filtered(Self::fetch)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.remaining_rows();
        if self.direct {
            (remaining, Some(remaining))
        } else {
            (0, Some(remaining))
        }
    }

    fn for_each<F>(self, mut f: F)
    where
        F: FnMut(Self::Item),
    {
        self.fold((), |(), item| f(item));
    }

    fn fold<B, F>(mut self, mut value: B, mut f: F) -> B
    where
        F: FnMut(B, Self::Item) -> B,
    {
        if self.direct {
            return self.fold_unfiltered(value, f);
        }

        self.prepare_filtered();
        while let Some(item) = self.next_filtered(Self::fetch) {
            value = f(value, item);
        }
        value
    }

    fn count(mut self) -> usize {
        if self.direct {
            if !Data::WRITES {
                let remaining = self.remaining_rows();
                self.diagnostics.direct_rows(remaining);
                return remaining;
            }
            return std::iter::from_fn(|| self.next_unfiltered()).count();
        }

        self.prepare_filtered();
        if !Data::WRITES {
            std::iter::from_fn(|| self.next_filtered(|_, _| Some(()))).count()
        } else {
            std::iter::from_fn(|| self.next_filtered(Self::fetch)).count()
        }
    }
}
