//! The database drivers built into SondaSQL. This is the only place of
//! this crate that names driver crates.

use std::sync::{Arc, OnceLock};

use sondasql_core::drivers::Drivers;

/// All drivers, in the order they are offered.
pub fn registry() -> &'static Drivers {
    static DRIVERS: OnceLock<Drivers> = OnceLock::new();
    DRIVERS.get_or_init(|| {
        Drivers::new(vec![
            Arc::new(sondasql_mysql::MySqlDriver),
            Arc::new(sondasql_postgres::PostgresDriver),
            Arc::new(sondasql_sqlite::SqliteDriver),
            Arc::new(sondasql_mssql::SqlServerDriver),
        ])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_driver_matches_new_sessions() {
        assert_eq!(
            registry().default_driver().id(),
            sondasql_core::config::Session::default().driver
        );
    }
}
