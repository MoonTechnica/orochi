//! One statement, compiled once. `Connection::query_row` and `execute` compile their SQL at
//! every call, and with the activity store's views that was most of what a read cost: a host
//! looking at a conversation's members ten times a second spent its time in the SQL parser.
use rusqlite::{Connection, Params, Result, Row};

/// More than the store has of them; rusqlite keeps 16 otherwise, and one list would push
/// another's out.
pub const KEPT: usize = 256;

pub trait Prepared {
    /// `query_row`, with the statement kept for the next call.
    fn one<T, P: Params>(
        &self,
        sql: &str,
        params: P,
        read: impl FnOnce(&Row<'_>) -> Result<T>,
    ) -> Result<T>;
    /// `execute`, with the statement kept for the next call.
    fn run<P: Params>(&self, sql: &str, params: P) -> Result<usize>;
}
impl Prepared for Connection {
    fn one<T, P: Params>(
        &self,
        sql: &str,
        params: P,
        read: impl FnOnce(&Row<'_>) -> Result<T>,
    ) -> Result<T> {
        self.prepare_cached(sql)?.query_row(params, read)
    }
    fn run<P: Params>(&self, sql: &str, params: P) -> Result<usize> {
        self.prepare_cached(sql)?.execute(params)
    }
}
