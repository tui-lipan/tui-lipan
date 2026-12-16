use std::sync::Arc;

use super::HexAreaEditEvent;

const PAGE: usize = 4096;

#[cfg(test)]
thread_local! {
    static SNAPSHOTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static COPIED_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// An immutable, cheaply cloned binary document for [`super::HexArea::on_delta`].
/// Keep the returned version in component state. Stream [`Self::chunks`] to
/// save it without assembling a contiguous copy.
#[derive(Clone, Default)]
pub struct HexBuffer {
    chunks: Arc<Vec<Chunk>>,
    len: usize,
}

// Starts are absolute in the document. Offsets refer to the backing allocation,
// so splitting the original input into pages never copies its contents.
#[derive(Clone)]
struct Chunk {
    start: usize,
    data: Arc<[u8]>,
    offset: usize,
    len: usize,
}

impl Chunk {
    fn bytes(&self) -> &[u8] {
        &self.data[self.offset..self.offset + self.len]
    }
}

impl std::fmt::Debug for HexBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HexBuffer")
            .field("len", &self.len)
            .finish_non_exhaustive()
    }
}

impl PartialEq for HexBuffer {
    fn eq(&self, other: &Self) -> bool {
        if self.len != other.len {
            return false;
        }
        if Arc::ptr_eq(&self.chunks, &other.chunks) {
            return true;
        }
        if let ([a], [b]) = (self.chunks.as_slice(), other.chunks.as_slice()) {
            return (Arc::ptr_eq(&a.data, &b.data) && a.offset == b.offset)
                || a.bytes() == b.bytes();
        }
        self.chunks().flatten().eq(other.chunks().flatten())
    }
}
impl Eq for HexBuffer {}

impl HexBuffer {
    /// Share a contiguous input. The first edit builds the page index lazily.
    pub fn new(bytes: impl Into<Arc<[u8]>>) -> Self {
        let data = bytes.into();
        let len = data.len();
        if len == 0 {
            return Self::default();
        }
        Self {
            chunks: Arc::new(vec![Chunk {
                start: 0,
                data,
                offset: 0,
                len,
            }]),
            len,
        }
    }

    /// Length in bytes.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether this document contains no bytes.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Look up a byte by its zero-based index.
    pub fn get(&self, index: usize) -> Option<&u8> {
        if index >= self.len {
            return None;
        }
        let chunk = &self.chunks[self.chunk_at(index)];
        chunk.bytes().get(index - chunk.start)
    }

    /// Borrow consecutive byte slices in document order.
    pub fn chunks(&self) -> impl Iterator<Item = &[u8]> {
        self.chunks.iter().map(Chunk::bytes)
    }

    /// Materialize a contiguous snapshot. Costs O(length) for a paged document.
    pub fn snapshot(&self) -> Arc<[u8]> {
        #[cfg(test)]
        SNAPSHOTS.set(SNAPSHOTS.get() + 1);
        if let [chunk] = self.chunks.as_slice()
            && chunk.len == chunk.data.len()
        {
            return chunk.data.clone();
        }
        #[cfg(test)]
        COPIED_BYTES.set(COPIED_BYTES.get() + 2 * self.len);
        let mut bytes = Vec::with_capacity(self.len);
        for chunk in self.chunks() {
            bytes.extend_from_slice(chunk);
        }
        bytes.into()
    }

    fn chunk_at(&self, index: usize) -> usize {
        self.chunks
            .partition_point(|c| c.start <= index)
            .saturating_sub(1)
    }

    pub(crate) fn edited(&self, edit: HexAreaEditEvent, contiguous: bool) -> Self {
        // For a contiguous-only listener replace in one copy. Structural
        // changes still use the same insertion/deletion path as paged edits.
        let replace = edit.before.is_some() && edit.after.is_some();
        let mut chunks = if let [single] = self.chunks.as_slice()
            && single.len > PAGE
            && !(contiguous && replace)
        {
            (0..single.len)
                .step_by(PAGE)
                .map(|start| Chunk {
                    start,
                    data: single.data.clone(),
                    offset: single.offset + start,
                    len: PAGE.min(single.len - start),
                })
                .collect()
        } else {
            self.chunks.as_ref().clone()
        };
        let i = chunks
            .partition_point(|c| c.start <= edit.index)
            .saturating_sub(1);
        let (start, old) = chunks.get(i).map_or((0, &[][..]), |c| (c.start, c.bytes()));
        let local = edit.index - start;
        let removed = usize::from(edit.before.is_some());
        let added = usize::from(edit.after.is_some());
        let len = self.len - removed + added;
        let size = old.len() - removed + added;
        let data = if let (Some(_), Some(byte)) = (edit.before, edit.after) {
            #[cfg(test)]
            COPIED_BYTES.set(COPIED_BYTES.get() + old.len());
            let mut page: Arc<[u8]> = Arc::from(old);
            Arc::make_mut(&mut page)[local] = byte;
            page
        } else {
            #[cfg(test)]
            COPIED_BYTES.set(COPIED_BYTES.get() + size - added + size);
            let mut page = Vec::with_capacity(size);
            page.extend_from_slice(&old[..local]);
            page.extend(edit.after);
            page.extend_from_slice(&old[local + removed..]);
            Arc::from(page)
        };
        if removed != added {
            for c in chunks.iter_mut().skip(i + 1) {
                c.start = c.start - removed + added;
            }
        }
        let first = if size > PAGE && !replace {
            size / 2
        } else {
            size
        };
        let chunk = Chunk {
            start,
            data: data.clone(),
            offset: 0,
            len: first,
        };
        if size == 0 {
            chunks.remove(i);
        } else if chunks.is_empty() {
            chunks.push(chunk);
        } else {
            chunks[i] = chunk;
            if first < size {
                chunks.insert(
                    i + 1,
                    Chunk {
                        start: start + first,
                        data,
                        offset: first,
                        len: size - first,
                    },
                );
            }
        }
        Self {
            chunks: Arc::new(chunks),
            len,
        }
    }
}

#[cfg(test)]
#[path = "editing_tests.rs"]
mod tests;
