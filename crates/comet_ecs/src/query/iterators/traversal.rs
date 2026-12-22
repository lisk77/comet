use super::*;

impl<'a> QueryTraversal<'a> {
    pub(super) fn remaining_rows(&self) -> usize {
        let bound_rows: usize = self
            .accesses
            .iter()
            .skip(self.idx)
            .map(|access| access.len.saturating_sub(access.row))
            .sum();
        bound_rows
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

    pub(in crate::query) fn rebase_selection(&mut self) {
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

    pub(super) fn prepare_filtered(&mut self) {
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
    pub(super) fn next_unfiltered<Data: QueryData<'a>>(&mut self) -> Option<Data::Item> {
        let access = match self.accesses.get_mut(self.idx) {
            Some(access) if access.row < access.len => access,
            _ => advance_access(&mut self.accesses, &mut self.idx, self.lazy_shared.as_mut())?,
        };
        let row = access.row;
        access.row += 1;
        self.diagnostics.row_considered();
        let item = Self::fetch::<Data>(access, row);
        if item.is_some() {
            self.diagnostics.row_yielded();
        }
        item
    }

    #[cold]
    #[inline(never)]
    pub(super) fn refill_wide<Data: QueryData<'a>>(
        &mut self,
        cursor: &mut BoundCursor<Data::Bound>,
    ) -> Option<Data::Item> {
        self.refill::<Data>(cursor)
    }

    #[inline(always)]
    pub(super) fn refill<Data: QueryData<'a>>(
        &mut self,
        cursor: &mut BoundCursor<Data::Bound>,
    ) -> Option<Data::Item> {
        if self
            .accesses
            .first()
            .is_some_and(|access| access.row < access.len)
        {
            return self.next_unfiltered::<Data>();
        }
        let lazy = self.lazy_shared.as_mut()?;
        if !Data::WIDE_FETCH && !lazy.is_concrete() {
            return self.next_unfiltered::<Data>();
        }
        lazy.bind_next_cursor::<Data>(cursor, &mut self.accesses)?;
        if let Some(row) = cursor.rows.next() {
            self.diagnostics.row_considered();
            self.diagnostics.row_yielded();
            return Some(unsafe { cursor.fetch::<Data>(row) });
        }
        self.next_unfiltered::<Data>()
    }

    #[inline]
    pub(super) fn next_filtered<Item>(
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
    pub(super) fn fetch<Data: QueryData<'a>>(access: &mut QueryAccess, row: usize) -> Option<Data::Item> {
        unsafe { Data::fetch(&mut RowFetch::new(access, row)) }
    }

    #[inline(never)]
    pub(super) fn next_general<Data: QueryData<'a>>(&mut self) -> Option<Data::Item> {
        if self.direct {
            return self.next_unfiltered::<Data>();
        }
        if !self.temporal_prepared {
            self.prepare_filtered();
        }
        self.next_filtered(Self::fetch::<Data>)
    }
}
