use super::*;

impl<B> BoundCursor<B> {
    #[inline(always)]
    pub(super) unsafe fn fetch<'a, Data: QueryData<'a, Bound = B>>(&self, row: usize) -> Data::Item {
        unsafe {
            if !Data::WIDE_FETCH {
                Data::fetch_cursor::<true>(&self.columns, row)
            } else {
                Data::fetch_cursor::<false>(&self.columns, row)
            }
        }
    }
}
