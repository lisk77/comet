mod cursor;
mod query;
mod traversal;

use super::binding::{LazyMut, LazyShared};
use super::{
    query_types::{BoundCursor, QueryTraversal, Selection, Traversal},
    *,
};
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

#[inline(never)]
fn fold_mut<'a, Data: QueryData<'a>, B, F>(
    mut cursor: BoundCursor<Data::Bound>,
    mut lazy: LazyMut<'a>,
    mut diagnostics: QueryDiagnostics,
    mut value: B,
    mut f: F,
) -> B
where
    F: FnMut(B, Data::Item) -> B,
{
    loop {
        let mut rows = std::mem::take(&mut cursor.rows);
        while let Some(first) = rows.next() {
            let end = first
                .saturating_add(QUERY_CHUNK_LEN - first % QUERY_CHUNK_LEN)
                .min(rows.end);
            diagnostics.row_considered();
            let item = unsafe { Data::fetch_cursor::<true>(&cursor.columns, first) };
            diagnostics.row_yielded();
            value = f(value, item);

            for row in rows.start..end {
                diagnostics.row_considered();
                let item = unsafe { Data::fetch_in_chunk(&cursor.columns, row) };
                diagnostics.row_yielded();
                value = f(value, item);
            }
            rows.start = end;
        }
        if lazy.bind_next::<Data>(&mut cursor).is_none() {
            return value;
        }
    }
}