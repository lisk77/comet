use crate::structural_id::ComponentId;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ComponentSet {
    words: Vec<u64>,
}

impl ComponentSet {
    pub(crate) fn new() -> Self {
        Self { words: Vec::new() }
    }

    pub(crate) fn from_ids(ids: impl IntoIterator<Item = ComponentId>) -> Self {
        let mut set = Self::new();
        for id in ids {
            set.insert(id);
        }
        set
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    pub(crate) fn contains_all(&self, other: &Self) -> bool {
        other.words.iter().enumerate().all(|(index, other_word)| {
            self.words
                .get(index)
                .is_some_and(|word| word & other_word == *other_word)
        })
    }

    pub(crate) fn contains_any(&self, other: &Self) -> bool {
        self.words
            .iter()
            .zip(&other.words)
            .any(|(left, right)| left & right != 0)
    }

    pub(crate) fn intersects(&self, other: &Self) -> bool {
        self.contains_any(other)
    }

    pub(crate) fn intersection_count(&self, other: &Self) -> usize {
        self.words
            .iter()
            .zip(&other.words)
            .map(|(left, right)| (left & right).count_ones() as usize)
            .sum()
    }

    pub(crate) fn insert(&mut self, id: ComponentId) {
        let index = id.index();
        let word = index / 64;
        if self.words.len() <= word {
            self.words.resize(word + 1, 0);
        }
        self.words[word] |= 1u64 << (index % 64);
    }

    pub(crate) fn remove(&mut self, id: ComponentId) {
        let index = id.index();
        let word = index / 64;
        if let Some(slot) = self.words.get_mut(word) {
            *slot &= !(1u64 << (index % 64));
            while self.words.last().copied() == Some(0) {
                self.words.pop();
            }
        }
    }

    pub(crate) fn contains(&self, id: ComponentId) -> bool {
        let index = id.index();
        self.words
            .get(index / 64)
            .is_some_and(|word| word & (1u64 << (index % 64)) != 0)
    }

    pub(crate) fn ordinal(&self, id: ComponentId) -> Option<usize> {
        let index = id.index();
        let word_index = index / 64;
        let word = *self.words.get(word_index)?;
        let target = 1u64 << (index % 64);
        if word & target == 0 {
            return None;
        }
        Some(
            self.words[..word_index]
                .iter()
                .map(|word| word.count_ones() as usize)
                .sum::<usize>()
                + (word & (target - 1)).count_ones() as usize,
        )
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = ComponentId> + '_ {
        self.words
            .iter()
            .copied()
            .enumerate()
            .flat_map(|(word_index, word)| ComponentSetWordIter {
                word,
                offset: word_index * 64,
            })
    }

    pub(crate) fn len(&self) -> usize {
        self.words
            .iter()
            .map(|word| word.count_ones() as usize)
            .sum()
    }
}

struct ComponentSetWordIter {
    word: u64,
    offset: usize,
}

impl Iterator for ComponentSetWordIter {
    type Item = ComponentId;

    fn next(&mut self) -> Option<Self::Item> {
        if self.word == 0 {
            return None;
        }
        let bit = self.word.trailing_zeros() as usize;
        self.word &= self.word - 1;
        Some(ComponentId::new(self.offset + bit))
    }
}
