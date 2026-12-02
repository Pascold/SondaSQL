//! The set of database drivers an application offers. The core cannot
//! name driver crates (they depend on it), so the application builds the
//! set and hands it to the [`crate::worker::Worker`].

use std::sync::Arc;

use crate::Driver;

/// Drivers in the order they are offered; the first is the default.
#[derive(Clone)]
pub struct Drivers(Arc<[Arc<dyn Driver>]>);

impl Drivers {
    /// # Panics
    ///
    /// If `drivers` is empty or two drivers share an id.
    pub fn new(drivers: Vec<Arc<dyn Driver>>) -> Self {
        assert!(!drivers.is_empty(), "at least one driver is needed");
        for (index, driver) in drivers.iter().enumerate() {
            assert!(
                drivers[..index].iter().all(|d| d.id() != driver.id()),
                "two drivers have the id {}",
                driver.id()
            );
        }
        Self(drivers.into())
    }

    pub fn all(&self) -> &[Arc<dyn Driver>] {
        &self.0
    }

    pub fn find(&self, id: &str) -> Option<Arc<dyn Driver>> {
        self.0.iter().find(|driver| driver.id() == id).cloned()
    }

    /// The driver new sessions start with.
    pub fn default_driver(&self) -> Arc<dyn Driver> {
        self.0[0].clone()
    }
}

impl std::fmt::Debug for Drivers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.0.iter().map(|d| d.id()))
            .finish()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::edit::Dialect;
    use crate::{BoxFuture, ConnectParams, Connection, Error, Value};

    /// A driver whose server can never be reached.
    pub(crate) struct Unreachable(pub &'static str);

    struct Plain;

    impl Dialect for Plain {
        fn quote_identifier(&self, name: &str) -> String {
            format!("\"{name}\"")
        }

        fn literal(&self, value: &Value) -> String {
            value.to_text()
        }
    }

    impl Driver for Unreachable {
        fn id(&self) -> &'static str {
            self.0
        }

        fn name(&self) -> &'static str {
            "Unreachable"
        }

        fn default_port(&self) -> u16 {
            1
        }

        fn connect<'a>(
            &'a self,
            params: &'a ConnectParams,
        ) -> BoxFuture<'a, Result<Box<dyn Connection>, Error>> {
            Box::pin(async move {
                Err(Error::Connect {
                    address: params.address(),
                    message: "refused".into(),
                })
            })
        }

        fn dialect(&self) -> &'static dyn Dialect {
            &Plain
        }

        fn cancel<'a>(
            &'a self,
            _params: &'a ConnectParams,
            _connection_id: u64,
        ) -> BoxFuture<'a, Result<(), Error>> {
            Box::pin(async { Err(Error::Other("not connected".into())) })
        }
    }

    pub(crate) fn drivers() -> Drivers {
        Drivers::new(vec![Arc::new(Unreachable("a")), Arc::new(Unreachable("b"))])
    }

    #[test]
    fn find_and_default() {
        let drivers = drivers();
        assert_eq!(drivers.all().len(), 2);
        assert_eq!(drivers.find("b").unwrap().id(), "b");
        assert!(drivers.find("nope").is_none());
        assert_eq!(drivers.default_driver().id(), "a");
        assert_eq!(format!("{drivers:?}"), r#"["a", "b"]"#);
    }

    #[test]
    #[should_panic(expected = "two drivers have the id a")]
    fn ids_are_unique() {
        Drivers::new(vec![Arc::new(Unreachable("a")), Arc::new(Unreachable("a"))]);
    }
}
