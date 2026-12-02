//! The database drivers built into SondaSQL. This is the only place that
//! names driver crates; everything else works through `sondasql_core`.

use std::sync::{Arc, OnceLock};

use sondasql_core::drivers::Drivers;
use sondasql_core::Driver;

/// All drivers, in the order they are offered.
pub fn registry() -> &'static Drivers {
    static DRIVERS: OnceLock<Drivers> = OnceLock::new();
    DRIVERS.get_or_init(|| Drivers::new(vec![Arc::new(sondasql_mysql::MySqlDriver)]))
}

pub fn all() -> &'static [Arc<dyn Driver>] {
    registry().all()
}

pub fn find(id: &str) -> Option<Arc<dyn Driver>> {
    registry().find(id)
}

/// The driver new sessions start with.
pub fn default() -> Arc<dyn Driver> {
    registry().default_driver()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_drivers() {
        assert_eq!(find("mysql").unwrap().default_port(), 3306);
        assert!(find("nope").is_none());
        assert_eq!(
            default().id(),
            sondasql_core::config::Session::default().driver
        );
    }
}
