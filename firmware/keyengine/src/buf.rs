//! A fixed-capacity vector for `Copy` items (the engine has no heap).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Buf<T: Copy, const N: usize> {
    items: [Option<T>; N],
    len: usize,
}

impl<T: Copy, const N: usize> Default for Buf<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy, const N: usize> Buf<T, N> {
    pub const fn new() -> Self {
        Self {
            items: [None; N],
            len: 0,
        }
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub const fn is_full(&self) -> bool {
        self.len == N
    }

    /// Appends; false (and nothing changes) when full.
    pub const fn push(&mut self, v: T) -> bool {
        if self.len == N {
            return false;
        }
        self.items[self.len] = Some(v);
        self.len += 1;
        true
    }

    pub const fn get(&self, i: usize) -> Option<&T> {
        if i < self.len {
            self.items[i].as_ref()
        } else {
            None
        }
    }

    pub const fn get_mut(&mut self, i: usize) -> Option<&mut T> {
        if i < self.len {
            self.items[i].as_mut()
        } else {
            None
        }
    }

    pub const fn first(&self) -> Option<&T> {
        self.get(0)
    }

    /// Removes item `i`, keeping the order of the rest.
    pub fn remove(&mut self, i: usize) -> Option<T> {
        if i >= self.len {
            return None;
        }
        let v = self.items[i];
        for j in i..self.len - 1 {
            self.items[j] = self.items[j + 1];
        }
        self.len -= 1;
        self.items[self.len] = None;
        v
    }

    /// Inserts at `i` (0..=len), shifting the rest up; false when full.
    pub const fn insert(&mut self, i: usize, v: T) -> bool {
        if self.len == N || i > self.len {
            return false;
        }
        let mut j = self.len;
        while j > i {
            self.items[j] = self.items[j - 1];
            j -= 1;
        }
        self.items[i] = Some(v);
        self.len += 1;
        true
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&mut T) -> bool) {
        let mut w = 0;
        for r in 0..self.len {
            if let Some(mut v) = self.items[r]
                && keep(&mut v)
            {
                self.items[w] = Some(v);
                w += 1;
            }
        }
        for slot in &mut self.items[w..self.len] {
            *slot = None;
        }
        self.len = w;
    }

    pub fn position(&self, f: impl FnMut(&T) -> bool) -> Option<usize> {
        self.iter().position(f)
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &T> + '_ {
        self.items[..self.len].iter().flatten()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> + '_ {
        self.items[..self.len].iter_mut().flatten()
    }

    pub const fn clear(&mut self) {
        self.items = [None; N];
        self.len = 0;
    }
}
