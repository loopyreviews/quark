//! Each query is written once, as a function over a connection, and offered both on [`Store`]
//! (on its own) and on [`Tx`] (inside a caller's transaction) by these macros.
//!
//! [`Store`]: crate::Store
//! [`Tx`]: crate::Tx

/// Functions that only read: on `Store` they run on a read-only connection.
macro_rules! reads {
    ($( $(#[$m:meta])* fn $name:ident($($arg:ident : $ty:ty),* $(,)?) -> $ret:ty = $f:path; )*) => {
        impl $crate::Store {
            $(
                $(#[$m])*
                pub async fn $name(&self, $($arg: $ty),*) -> $crate::Result<$ret> {
                    let mut c = self.reader().await?;
                    $f(&mut *c, $($arg),*).await
                }
            )*
        }
        impl $crate::Tx {
            $(
                $(#[$m])*
                pub async fn $name(&mut self, $($arg: $ty),*) -> $crate::Result<$ret> {
                    $f(self.conn(), $($arg),*).await
                }
            )*
        }
    };
}

/// Functions that write: on `Store` they run in a transaction of their own.
macro_rules! writes {
    ($( $(#[$m:meta])* fn $name:ident($($arg:ident : $ty:ty),* $(,)?) -> $ret:ty = $f:path; )*) => {
        impl $crate::Store {
            $(
                $(#[$m])*
                pub async fn $name(&self, $($arg: $ty),*) -> $crate::Result<$ret> {
                    let mut tx = self.begin().await?;
                    let out = $f(tx.conn(), $($arg),*).await?;
                    tx.commit().await?;
                    Ok(out)
                }
            )*
        }
        impl $crate::Tx {
            $(
                $(#[$m])*
                pub async fn $name(&mut self, $($arg: $ty),*) -> $crate::Result<$ret> {
                    $f(self.conn(), $($arg),*).await
                }
            )*
        }
    };
}

pub(crate) use {reads, writes};
