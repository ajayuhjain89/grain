//! Compact storage for entry names.

use serde::{Deserialize, Serialize};

/// All names of an index in one byte buffer, addressed by a dense `u32`
/// handle. Names are raw bytes: no UTF-8 validation or lossy conversion.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NameArena {
    data: Vec<u8>,
    /// `offsets[i]..offsets[i + 1]` is the byte range of name `i`.
    /// Always holds one more entry than there are names.
    offsets: Vec<u32>,
}

impl Default for NameArena {
    fn default() -> Self {
        NameArena {
            data: Vec::new(),
            offsets: vec![0],
        }
    }
}

impl NameArena {
    /// An empty arena.
    pub fn new() -> Self {
        Self::default()
    }

    /// Store `name` and return its handle.
    ///
    /// The arena addresses its bytes with `u32` offsets, so it holds at most
    /// 4 GiB of names. Past that limit (or after `u32::MAX - 1` names) a name
    /// is stored as empty rather than corrupting earlier offsets.
    pub fn push(&mut self, name: &[u8]) -> u32 {
        // `offsets` is never empty (see `Default`), and its length - 1 is the
        // number of names stored so far.
        let id = (self.offsets.len() - 1) as u32;
        let end = self.data.len().checked_add(name.len());
        match end.and_then(|e| u32::try_from(e).ok()) {
            Some(end) if id < u32::MAX - 1 => {
                self.data.extend_from_slice(name);
                self.offsets.push(end);
            }
            _ => {
                let last = self.offsets.last().copied().unwrap_or(0);
                self.offsets.push(last);
            }
        }
        id
    }

    /// The bytes of name `id`. Empty for a handle this arena never issued.
    pub fn get(&self, id: u32) -> &[u8] {
        let i = id as usize;
        match (self.offsets.get(i), self.offsets.get(i + 1)) {
            (Some(&s), Some(&e)) => self.data.get(s as usize..e as usize).unwrap_or(&[]),
            _ => &[],
        }
    }

    /// Number of names stored.
    pub fn len(&self) -> usize {
        self.offsets.len() - 1
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
