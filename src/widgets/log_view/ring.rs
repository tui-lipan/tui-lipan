use std::collections::VecDeque;
use std::sync::Arc;

const CHUNK: usize = crate::widgets::list::CHUNK_ROWS;

/// A queue in shared chunks. A clone copies the chunk list, and the first push after it copies
/// one chunk. Every chunk except the last holds exactly `CHUNK` values. Once a queue spans
/// several chunks, the first can hold up to `CHUNK - 1` values that were already removed.
#[derive(Clone, Debug)]
pub(super) struct Ring<T> {
    chunks: VecDeque<Arc<Vec<T>>>,
    /// Values already removed from the first chunk.
    skip: usize,
    len: usize,
}

impl<T> Default for Ring<T> {
    fn default() -> Self {
        Self {
            chunks: VecDeque::new(),
            skip: 0,
            len: 0,
        }
    }
}

impl<T: Clone> Ring<T> {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn get(&self, index: usize) -> Option<&T> {
        let at = self.skip.checked_add(index)?;
        self.chunks.get(at / CHUNK)?.get(at % CHUNK)
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.chunks.iter().flat_map(|c| c.iter()).skip(self.skip)
    }

    pub fn push(&mut self, value: T) {
        // Short queues never fill a chunk, so drop what they removed right away.
        if self.skip > 0 && self.chunks.len() == 1 {
            let live = self.iter().cloned().collect();
            self.chunks[0] = Arc::new(live);
            self.skip = 0;
        }
        match self.chunks.back_mut().filter(|c| c.len() < CHUNK) {
            Some(chunk) => Arc::make_mut(chunk).push(value),
            None => self.chunks.push_back(Arc::new(vec![value])),
        }
        self.len += 1;
    }

    pub fn pop_front(&mut self) {
        if self.len == 0 {
            return;
        }
        self.len -= 1;
        self.skip += 1;
        if self.len == 0 || self.skip == CHUNK {
            self.chunks.pop_front();
            self.skip = 0;
        }
    }

    pub fn skip(&self) -> usize {
        self.skip
    }

    pub fn chunks(&self) -> impl ExactSizeIterator<Item = &Arc<Vec<T>>> {
        self.chunks.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eviction_keeps_order_and_leaves_earlier_snapshots_intact() {
        let mut ring = Ring::default();
        let mut expected = VecDeque::new();
        for value in 0..CHUNK * 3 + 5 {
            if ring.len() == CHUNK + 7 {
                ring.pop_front();
                expected.pop_front();
            }
            ring.push(value);
            expected.push_back(value);
            assert_eq!(ring.get(0), expected.front());
            assert_eq!(ring.get(ring.len() - 1), Some(&value));
            assert_eq!(ring.get(ring.len()), None);
        }
        assert!(ring.iter().eq(&expected));
        let before = ring.clone();
        ring.pop_front();
        ring.push(0);
        assert!(before.iter().eq(&expected));
        while ring.len() > 0 {
            ring.pop_front();
        }
        ring.push(9);
        assert_eq!(ring.iter().collect::<Vec<_>>(), [&9]);
    }
}
