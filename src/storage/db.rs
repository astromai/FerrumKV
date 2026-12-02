use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};

use super::wal::{Op, Wal, WalError};

/// Error returned by a database operation.
#[derive(Debug)]
pub enum DbError {
    Wal(WalError),
    InvalidInteger,
    InvalidWalHistory(String),
    PersistenceUnavailable,
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DbError::Wal(error) => write!(f, "{error}"),
            DbError::InvalidInteger => write!(f, "value is not an integer or out of range"),
            DbError::InvalidWalHistory(message) => write!(f, "invalid WAL history: {message}"),
            DbError::PersistenceUnavailable => {
                write!(
                    f,
                    "persistence unavailable; restart the server before writing again"
                )
            }
        }
    }
}

impl Error for DbError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            DbError::Wal(error) => Some(error),
            DbError::InvalidInteger
            | DbError::InvalidWalHistory(_)
            | DbError::PersistenceUnavailable => None,
        }
    }
}

impl From<WalError> for DbError {
    fn from(error: WalError) -> Self {
        Self::Wal(error)
    }
}

struct State {
    values: HashMap<String, String>,
    wal: Option<Wal>,
    persistence_failed: bool,
}

/// Shared database state. All mutations and WAL appends use the same mutex,
/// which keeps their order consistent across concurrent clients.
#[derive(Clone)]
pub struct Db {
    inner: Arc<Mutex<State>>,
}

impl Default for Db {
    fn default() -> Self {
        Self::new()
    }
}

impl Db {
    /// Creates an in-memory database, primarily useful for isolated tests.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(State {
                values: HashMap::new(),
                wal: None,
                persistence_failed: false,
            })),
        }
    }

    /// Opens a persistent database and replays its WAL before returning.
    /// The boolean indicates whether an incomplete final record was discarded.
    pub fn open(path: impl AsRef<Path>) -> Result<(Self, bool), DbError> {
        let (wal, discarded_tail) = Wal::open_recovering(path)?;
        let operations = wal.read_all()?;
        let mut values = HashMap::new();

        for operation in operations {
            replay(&mut values, operation)?;
        }

        Ok((
            Self {
                inner: Arc::new(Mutex::new(State {
                    values,
                    wal: Some(wal),
                    persistence_failed: false,
                })),
            },
            discarded_tail,
        ))
    }

    /// Number of stored keys.
    pub fn len(&self) -> Result<usize, DbError> {
        let state = self.inner.lock().unwrap();
        ensure_available(&state)?;
        Ok(state.values.len())
    }

    /// Returns the stored keys in a stable order for display.
    pub fn keys(&self) -> Result<Vec<String>, DbError> {
        let mut keys = {
            let state = self.inner.lock().unwrap();
            ensure_available(&state)?;
            state.values.keys().cloned().collect::<Vec<_>>()
        };
        keys.sort_unstable();
        Ok(keys)
    }

    pub fn is_empty(&self) -> Result<bool, DbError> {
        Ok(self.len()? == 0)
    }

    pub fn set(&self, key: &str, value: &str) -> Result<(), DbError> {
        let mut state = self.inner.lock().unwrap();
        let operation = Op::Set {
            key: key.to_string(),
            value: value.to_string(),
        };
        append(&mut state, &operation)?;
        state.values.insert(key.to_string(), value.to_string());
        Ok(())
    }

    /// Returns a copy so the database lock is released before network output.
    pub fn get(&self, key: &str) -> Result<Option<String>, DbError> {
        let state = self.inner.lock().unwrap();
        ensure_available(&state)?;
        Ok(state.values.get(key).cloned())
    }

    pub fn del(&self, key: &str) -> Result<bool, DbError> {
        let mut state = self.inner.lock().unwrap();
        let operation = Op::Del {
            key: key.to_string(),
        };
        append(&mut state, &operation)?;
        Ok(state.values.remove(key).is_some())
    }

    /// Increments under the shared lock; persistence is completed before memory changes.
    pub fn incr(&self, key: &str) -> Result<i64, DbError> {
        let mut state = self.inner.lock().unwrap();
        let value = match state.values.get(key) {
            Some(value) => value
                .parse::<i64>()
                .ok()
                .and_then(|number| number.checked_add(1)),
            None => Some(1),
        }
        .ok_or(DbError::InvalidInteger)?;

        let operation = Op::Incr {
            key: key.to_string(),
        };
        append(&mut state, &operation)?;
        state.values.insert(key.to_string(), value.to_string());
        Ok(value)
    }
}

fn ensure_available(state: &State) -> Result<(), DbError> {
    if state.persistence_failed {
        Err(DbError::PersistenceUnavailable)
    } else {
        Ok(())
    }
}

fn append(state: &mut State, operation: &Op) -> Result<(), DbError> {
    ensure_available(state)?;
    let result = state.wal.as_mut().map(|wal| wal.append(operation));
    if let Some(Err(error)) = result {
        if matches!(&error, WalError::Io(_)) {
            state.persistence_failed = true;
        }
        return Err(DbError::Wal(error));
    }
    Ok(())
}

fn replay(values: &mut HashMap<String, String>, operation: Op) -> Result<(), DbError> {
    match operation {
        Op::Set { key, value } => {
            values.insert(key, value);
        }
        Op::Del { key } => {
            values.remove(&key);
        }
        Op::Incr { key } => {
            let value = match values.get(&key) {
                Some(value) => value
                    .parse::<i64>()
                    .ok()
                    .and_then(|number| number.checked_add(1)),
                None => Some(1),
            }
            .ok_or_else(|| DbError::InvalidWalHistory(format!("INCR {key} cannot be applied")))?;
            values.insert(key, value.to_string());
        }
    }
    Ok(())
}
