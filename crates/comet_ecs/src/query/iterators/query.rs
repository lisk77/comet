use super::*;

impl<'a, Data: QueryItem<'a>, Filters> Query<'a, Data, Filters> {
    fn remaining_rows(&self) -> usize {
        let remaining = match &self.state {
            Traversal::Direct { lazy, .. } => lazy.remaining_rows(),
            Traversal::DirectMut { lazy, .. } => lazy.remaining_rows(),
            Traversal::General(state) => state.remaining_rows(),
        };
        remaining + self.cursor.rows.len()
    }

    #[inline]
    fn fold_cursor_inline<const STATIC_STRIDES: bool, B, F>(
        columns: &Data::Bound,
        rows: std::ops::Range<usize>,
        mut value: B,
        f: &mut F,
        diagnostics: &mut QueryDiagnostics,
    ) -> B
    where
        Data: QueryData<'a>,
        F: FnMut(B, Data::Item) -> B,
    {
        for row in rows {
            diagnostics.row_considered();
            let item = unsafe { Data::fetch_cursor::<STATIC_STRIDES>(columns, row) };
            diagnostics.row_yielded();
            value = f(value, item);
        }
        value
    }

    #[inline(never)]
    fn fold_cursor<const STATIC_STRIDES: bool, B, F>(
        columns: &Data::Bound,
        rows: std::ops::Range<usize>,
        value: B,
        f: &mut F,
        diagnostics: &mut QueryDiagnostics,
    ) -> B
    where
        Data: QueryData<'a>,
        F: FnMut(B, Data::Item) -> B,
    {
        Self::fold_cursor_inline::<STATIC_STRIDES, _, _>(columns, rows, value, f, diagnostics)
    }

    #[inline(never)]
    fn fold_direct<const STATIC_STRIDES: bool, B, F>(
        mut cursor: BoundCursor<Data::Bound>,
        mut lazy: LazyShared<'a>,
        mut diagnostics: QueryDiagnostics,
        mut value: B,
        mut f: F,
    ) -> B
    where
        Data: QueryData<'a>,
        F: FnMut(B, Data::Item) -> B,
    {
        loop {
            let rows = std::mem::take(&mut cursor.rows);
            value = if Data::ALL_WIDE_FETCH {
                Self::fold_cursor::<false, _, _>(
                    &cursor.columns,
                    rows,
                    value,
                    &mut f,
                    &mut diagnostics,
                )
            } else {
                Self::fold_cursor_inline::<STATIC_STRIDES, _, _>(
                    &cursor.columns,
                    rows,
                    value,
                    &mut f,
                    &mut diagnostics,
                )
            };
            if lazy.bind_next_direct::<Data>(&mut cursor).is_none() {
                return value;
            }
        }
    }

    #[inline(never)]
    fn fold_unfiltered<B, F>(
        mut cursor: BoundCursor<Data::Bound>,
        mut state: QueryTraversal<'a>,
        mut value: B,
        mut f: F,
    ) -> B
    where
        Data: QueryData<'a>,
        F: FnMut(B, Data::Item) -> B,
    {
        for row in cursor.rows.by_ref() {
            state.diagnostics.row_considered();
            let item = unsafe {
                if Data::WIDE_FETCH {
                    Data::fetch_cursor::<false>(&cursor.columns, row)
                } else {
                    Data::fetch_cursor::<true>(&cursor.columns, row)
                }
            };
            state.diagnostics.row_yielded();
            value = f(value, item);
        }
        for access in &mut state.accesses[state.idx..] {
            match Self::fold_access(access, value, &mut f, &mut state.diagnostics) {
                ControlFlow::Continue(next) => value = next,
                ControlFlow::Break(result) => return result,
            }
        }
        if let Some(mut lazy) = state.lazy_shared {
            if Data::WIDE_FETCH || lazy.is_concrete() {
                while lazy
                    .bind_next_cursor::<Data>(&mut cursor, &mut state.accesses)
                    .is_some()
                {
                    if cursor.rows.is_empty() {
                        let access = state.accesses.first_mut().expect("fallback access");
                        match Self::fold_access(access, value, &mut f, &mut state.diagnostics) {
                            ControlFlow::Continue(next) => value = next,
                            ControlFlow::Break(result) => return result,
                        }
                    } else {
                        for row in cursor.rows.by_ref() {
                            state.diagnostics.row_considered();
                            let item = unsafe {
                                if Data::WIDE_FETCH {
                                    Data::fetch_cursor::<false>(&cursor.columns, row)
                                } else {
                                    Data::fetch_cursor::<true>(&cursor.columns, row)
                                }
                            };
                            state.diagnostics.row_yielded();
                            value = f(value, item);
                        }
                    }
                }
            } else {
                while let Some(mut access) = lazy.bind_next() {
                    match Self::fold_access(&mut access, value, &mut f, &mut state.diagnostics) {
                        ControlFlow::Continue(next) => value = next,
                        ControlFlow::Break(result) => return result,
                    }
                }
            }
        }
        value
    }

    #[inline]
    fn fold_access<B, F>(
        access: &mut QueryAccess,
        mut value: B,
        f: &mut F,
        diagnostics: &mut QueryDiagnostics,
    ) -> ControlFlow<B, B>
    where
        Data: QueryData<'a>,
        F: FnMut(B, Data::Item) -> B,
    {
        if access.row >= access.len {
            return ControlFlow::Continue(value);
        }
        if !access.per_row {
            let value = if access.has_casters {
                Self::fold_bound::<false, _, _>(access, value, f, diagnostics)
            } else {
                Self::fold_bound::<true, _, _>(access, value, f, diagnostics)
            };
            return ControlFlow::Continue(value);
        }
        for row in access.row..access.len {
            diagnostics.row_considered();
            let Some(item) = QueryTraversal::fetch::<Data>(access, row) else {
                return ControlFlow::Break(value);
            };
            diagnostics.row_yielded();
            value = f(value, item);
        }
        ControlFlow::Continue(value)
    }

    #[inline(never)]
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


impl<'a, Data: QueryData<'a>, Filters> Iterator for Query<'a, Data, Filters> {
    type Item = Data::Item;

    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> {
        if let Some(row) = self.cursor.rows.next() {
            #[cfg(feature = "diagnostics")]
            {
                let diagnostics = match &mut self.state {
                    Traversal::Direct { diagnostics, .. }
                    | Traversal::DirectMut { diagnostics, .. } => diagnostics,
                    Traversal::General(state) => &mut state.diagnostics,
                };
                diagnostics.row_considered();
                diagnostics.row_yielded();
            }
            return Some(unsafe { self.cursor.fetch::<Data>(row) });
        }
        match &mut self.state {
            Traversal::Direct { lazy, diagnostics } => {
                if Data::WRITES {
                    unreachable!("direct read cursor");
                }
                lazy.bind_next_direct::<Data>(&mut self.cursor)?;
                self.cursor.rows.start = 1;
                diagnostics.row_considered();
                diagnostics.row_yielded();
                Some(unsafe { self.cursor.fetch::<Data>(0) })
            }
            Traversal::DirectMut { lazy, diagnostics } => {
                if !Data::WRITES {
                    unreachable!("direct mutable cursor");
                }
                lazy.bind_next::<Data>(&mut self.cursor)?;
                self.cursor.rows.start = 1;
                diagnostics.row_considered();
                diagnostics.row_yielded();
                Some(unsafe { Data::fetch_cursor::<true>(&self.cursor.columns, 0) })
            }
            Traversal::General(state) => {
                if !Data::WRITES && state.lazy_shared.is_some() {
                    return if Data::WIDE_FETCH {
                        state.refill_wide::<Data>(&mut self.cursor)
                    } else {
                        state.refill::<Data>(&mut self.cursor)
                    };
                }
                state.next_general::<Data>()
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.remaining_rows();
        let direct = match &self.state {
            Traversal::Direct { .. } | Traversal::DirectMut { .. } => true,
            Traversal::General(state) => state.direct,
        };
        if direct {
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

    fn fold<B, F>(self, mut value: B, mut f: F) -> B
    where
        F: FnMut(B, Self::Item) -> B,
    {
        match self.state {
            Traversal::Direct { lazy, diagnostics } => {
                if Data::WRITES {
                    unreachable!("direct read cursor");
                }
                if !Data::WIDE_FETCH || lazy.static_strides() {
                    Self::fold_direct::<true, _, _>(self.cursor, lazy, diagnostics, value, f)
                } else {
                    Self::fold_direct::<false, _, _>(self.cursor, lazy, diagnostics, value, f)
                }
            }
            Traversal::DirectMut { lazy, diagnostics } => {
                if !Data::WRITES {
                    unreachable!("direct mutable cursor");
                }
                fold_mut::<Data, _, _>(self.cursor, lazy, diagnostics, value, f)
            }
            Traversal::General(mut state) => {
                if state.direct {
                    return Self::fold_unfiltered(self.cursor, state, value, f);
                }
                state.prepare_filtered();
                while let Some(item) = state.next_filtered(QueryTraversal::fetch::<Data>) {
                    value = f(value, item);
                }
                value
            }
        }
    }

    fn count(mut self) -> usize {
        let cursor_rows = self.cursor.rows.len();
        match &mut self.state {
            Traversal::Direct { lazy, diagnostics } => {
                let remaining = lazy.remaining_rows() + cursor_rows;
                diagnostics.direct_rows(remaining);
                remaining
            }
            Traversal::DirectMut { .. } => self.fold(0, |count, _| count + 1),
            Traversal::General(state) => {
                if state.direct {
                    if !Data::WRITES {
                        let remaining = state.remaining_rows() + cursor_rows;
                        state.diagnostics.direct_rows(remaining);
                        return remaining;
                    }
                    return std::iter::from_fn(|| state.next_unfiltered::<Data>()).count();
                }
                state.prepare_filtered();
                if !Data::WRITES {
                    std::iter::from_fn(|| state.next_filtered(|_, _| Some(()))).count()
                } else {
                    std::iter::from_fn(|| state.next_filtered(QueryTraversal::fetch::<Data>))
                        .count()
                }
            }
        }
    }
}
