//! Some F# constructs require a minimum number of items. For example,
//! a qualified name needs at least one identifier ([`Vec1`]) and a tuple
//! needs at least two elements ([`Vec2`]).

/// A vector with at least one element.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Vec1<T>(Vec<T>);

impl<T> Vec1<T> {
    /// Puts `first` before the elements of `rest`. Pass an empty `rest` for a single item.
    pub fn new(first: T, rest: Vec<T>) -> Self {
        let mut v = Vec::with_capacity(1 + rest.len());
        v.push(first);
        v.extend(rest);
        Vec1(v)
    }

    /// Wraps an existing vector. Returns `None` if it is empty.
    pub fn from_vec(items: Vec<T>) -> Option<Self> {
        if items.is_empty() {
            None
        } else {
            Some(Vec1(items))
        }
    }

    /// Borrows all the elements in order.
    pub fn as_slice(&self) -> &[T] {
        &self.0
    }

    /// Returns the underlying vector without copying its elements.
    pub fn into_vec(self) -> Vec<T> {
        self.0
    }
}

/// A vector with at least two elements.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Vec2<T>(Vec<T>);

impl<T> Vec2<T> {
    /// Puts `first` and `second` before the elements of `rest`.
    pub fn new(first: T, second: T, rest: Vec<T>) -> Self {
        let mut v = Vec::with_capacity(2 + rest.len());
        v.push(first);
        v.push(second);
        v.extend(rest);
        Vec2(v)
    }

    /// Wraps an existing vector. Returns `None` if it has fewer than two elements.
    pub fn from_vec(items: Vec<T>) -> Option<Self> {
        if items.len() < 2 {
            None
        } else {
            Some(Vec2(items))
        }
    }

    /// Borrows all the elements in order.
    pub fn as_slice(&self) -> &[T] {
        &self.0
    }

    /// Returns the underlying vector without copying its elements.
    pub fn into_vec(self) -> Vec<T> {
        self.0
    }
}
