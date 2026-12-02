//! The database drivers built into SondaSQL. This is the only place that
//! names driver crates; everything else works through `sondasql_core`.

use std::sync::{Arc, OnceLock};

use sondasql_core::Driver;

/// All drivers, in the order they are offered.
pub fn all() -> &'static [Arc<dyn Driver>] {
    static DRIVERS: OnceLock<Vec<Arc<dyn Driver>>> = OnceLock::new();
    DRIVERS.get_or_init(|| vec![Arc::new(sondasql_mysql::MySqlDriver)])
}

pub fn find(id: &str) -> Option<Arc<dyn Driver>> {
    all().iter().find(|driver| driver.id() == id).cloned()
}

/// The driver new sessions start with.
pub fn default() -> Arc<dyn Driver> {
    all()[0].clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drivers_have_unique_ids() {
        let ids: Vec<_> = all().iter().map(|d| d.id()).collect();
        let mut unique = ids.clone();
        unique.dedup();
        assert_eq!(ids, unique);
        assert_eq!(find("mysql").unwrap().default_port(), 3306);
        assert!(find("nope").is_none());
        assert_eq!(
            default().id(),
            sondasql_core::config::Session::default().driver
        );
    }
}
