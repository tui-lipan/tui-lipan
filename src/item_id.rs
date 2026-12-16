use std::fmt;
use std::sync::Arc;

/// Stable application identity within a collection, independent of order,
/// reconciliation keys and automation IDs. Numeric and text IDs are distinct.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum ItemId {
    /// An application-defined string, shared across views.
    Text(Arc<str>),
    /// An unsigned numeric identifier.
    Number(u64),
}

impl From<Arc<str>> for ItemId {
    fn from(value: Arc<str>) -> Self {
        Self::Text(value)
    }
}

impl From<&str> for ItemId {
    fn from(value: &str) -> Self {
        Self::Text(value.into())
    }
}

impl From<String> for ItemId {
    fn from(value: String) -> Self {
        Self::Text(value.into())
    }
}

impl From<u64> for ItemId {
    fn from(value: u64) -> Self {
        Self::Number(value)
    }
}

impl From<usize> for ItemId {
    fn from(value: usize) -> Self {
        Self::Number(value as u64)
    }
}

impl fmt::Display for ItemId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(value) => fmt::Display::fmt(value, f),
            Self::Number(value) => fmt::Display::fmt(value, f),
        }
    }
}
