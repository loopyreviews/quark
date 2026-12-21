//! The store's error type.

use std::path::PathBuf;

/// What can go wrong in the store. Callers branch on [`StoreError::Conflict`] and
/// [`StoreError::NotFound`]; the rest are failures to log and report as internal errors.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// A uniqueness rule refused the write. `field` is the column that clashed, like `username`,
    /// `email` or `name`.
    #[error("the {field} is already taken")]
    Conflict { field: String },
    /// The row to change does not exist (any more).
    #[error("there is no such {0}")]
    NotFound(&'static str),
    /// A row refers to something that does not exist, or something still refers to the row being
    /// deleted.
    #[error("a reference between records does not hold: {0}")]
    Reference(String),
    /// The database holds a value this version cannot read.
    #[error("the database holds a value that cannot be read: {0}")]
    Corrupt(String),
    #[error("cannot open the database at {path}: {message}")]
    Open { path: PathBuf, message: String },
    #[error("cannot bring the database schema up to date: {0}")]
    Migrate(#[source] sqlx::migrate::MigrateError),
    #[error("database error: {0}")]
    Database(#[source] sqlx::Error),
}

impl StoreError {
    /// The field of a uniqueness conflict, if this is one.
    pub fn conflict_field(&self) -> Option<&str> {
        match self {
            StoreError::Conflict { field } => Some(field),
            _ => None,
        }
    }
}

impl From<sqlx::Error> for StoreError {
    fn from(e: sqlx::Error) -> StoreError {
        if let sqlx::Error::Database(db) = &e {
            match db.kind() {
                sqlx::error::ErrorKind::UniqueViolation => {
                    return StoreError::Conflict {
                        field: conflict_field(db.message()),
                    };
                }
                sqlx::error::ErrorKind::ForeignKeyViolation => {
                    return StoreError::Reference(db.message().to_string());
                }
                _ => {}
            }
        }
        StoreError::Database(e)
    }
}

/// SQLite reports `UNIQUE constraint failed: api_tokens.user_id, api_tokens.name`. The field that
/// people chose is the last column; the leading ones scope it (to a user, for instance).
fn conflict_field(message: &str) -> String {
    message
        .rsplit(',')
        .next()
        .and_then(|col| col.trim().rsplit('.').next())
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty() && !c.contains(' '))
        .unwrap_or_else(|| "value".into())
}

pub type Result<T, E = StoreError> = std::result::Result<T, E>;

#[cfg(test)]
mod tests {
    use super::conflict_field;

    #[test]
    fn names_the_last_column() {
        assert_eq!(
            conflict_field("UNIQUE constraint failed: users.username"),
            "username"
        );
        assert_eq!(
            conflict_field("UNIQUE constraint failed: api_tokens.user_id, api_tokens.name"),
            "name"
        );
        assert_eq!(conflict_field("something else entirely"), "value");
    }
}
