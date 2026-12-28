use std::fmt;

use pulse_store::StoreError;

pub type Result<T> = std::result::Result<T, LinkError>;

#[derive(Debug)]
pub enum LinkError {
    Store(StoreError),
    Sql { what: String, source: rusqlite::Error },
    /// A lock, a signature or a key failed. The text names the step, never a secret.
    Crypto(&'static str),
    /// A message would not fit in one envelope (section 5.4 splits it; that part is not built).
    TooBig(usize),
    /// Linking is not switched on for this person.
    NotLinked,
    /// A caller gave something that cannot be right.
    Bad(String),
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LinkError::Store(e) => write!(f, "{e}"),
            LinkError::Sql { what, source } => write!(f, "cannot {what}: {source}"),
            LinkError::Crypto(s) => write!(f, "crypto step failed: {s}"),
            LinkError::TooBig(n) => write!(f, "a message of {n} bytes does not fit in one envelope"),
            LinkError::NotLinked => write!(f, "linking is not switched on for this person"),
            LinkError::Bad(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for LinkError {}

impl From<StoreError> for LinkError {
    fn from(e: StoreError) -> Self {
        LinkError::Store(e)
    }
}

/// A SQL error inside a store transaction, as the store's error type.
pub(crate) fn q<T>(r: rusqlite::Result<T>, what: &str) -> pulse_store::Result<T> {
    r.map_err(|e| StoreError::Sql { what: what.to_string(), source: e })
}

/// A SQL error outside a transaction.
pub(crate) fn qe<T>(r: rusqlite::Result<T>, what: &str) -> Result<T> {
    r.map_err(|e| LinkError::Sql { what: what.to_string(), source: e })
}
