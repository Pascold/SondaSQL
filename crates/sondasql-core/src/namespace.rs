//! Namespaces: a schema of a database written as `database.schema`, where
//! SondaSQL asks for a database. A part with a dot or a double quote is
//! written in double quotes. The drivers of databases with schemas use them
//! (PostgreSQL and SQL Server).

fn part(name: &str) -> String {
    if name.is_empty() || name.contains(['.', '"']) {
        format!("\"{}\"", name.replace('"', "\"\""))
    } else {
        name.to_owned()
    }
}

/// A database alone.
pub fn whole(database: &str) -> String {
    part(database)
}

/// `database.schema`.
pub fn join(database: &str, schema: &str) -> String {
    format!("{}.{}", part(database), part(schema))
}

/// The database and the schema of a namespace; a plain database name has
/// no schema.
pub fn split(namespace: &str) -> (String, Option<String>) {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut chars = namespace.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                current.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            '.' if !quoted && parts.is_empty() => parts.push(std::mem::take(&mut current)),
            c => current.push(c),
        }
    }
    parts.push(current);
    let mut parts = parts.into_iter();
    let database = parts.next().unwrap_or_default();
    (database, parts.next())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namespaces_round_trip() {
        for (database, schema, written) in [
            ("shop", "public", "shop.public"),
            ("my.db", "sales", "\"my.db\".sales"),
            ("db", "we\"ird.one", "db.\"we\"\"ird.one\""),
        ] {
            assert_eq!(join(database, schema), written);
            assert_eq!(
                split(written),
                (database.to_owned(), Some(schema.to_owned()))
            );
        }
        assert_eq!(split("postgres"), ("postgres".to_owned(), None));
    }
}
