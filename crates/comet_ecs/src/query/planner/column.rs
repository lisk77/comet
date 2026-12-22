use super::*;

pub(super) type Columns = [Option<PlannedColumn>; MAX_QUERY_COMPONENTS];

#[derive(Clone, Copy)]
pub(crate) struct PlannedColumn {
    column: NonZeroUsize,
    pub(in crate::query) caster: Option<NonZeroUsize>,
}

impl PlannedColumn {
    pub(in crate::query) fn new(column: ColumnId, caster: Option<NonZeroUsize>) -> Self {
        Self {
            column: NonZeroUsize::new(column.index() + 1).expect("planned column index"),
            caster,
        }
    }

    #[inline(always)]
    pub(in crate::query) fn column(self) -> ColumnId {
        ColumnId::new(self.column.get() - 1)
    }
}