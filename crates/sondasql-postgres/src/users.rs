//! Roles of PostgreSQL for the user manager. A role has no host; its
//! attributes (`LOGIN`, `SUPERUSER`, …) are its server-wide privileges, a
//! database has `CONNECT`, `CREATE` and `TEMPORARY`, a schema (named by its
//! namespace `database.schema`) `USAGE` and `CREATE`, and a table the usual
//! ones. Grants of the roles it is a member of stay as they are.

use sondasql_core::users::{Account, Grant, GrantScope, UserDesign, UserDialect};

use crate::namespace;
use crate::sql::{quote_ident, quote_text};

const ATTRIBUTES: [&str; 7] = [
    "LOGIN",
    "SUPERUSER",
    "CREATEDB",
    "CREATEROLE",
    "INHERIT",
    "REPLICATION",
    "BYPASSRLS",
];
const DATABASE: [&str; 3] = ["CONNECT", "CREATE", "TEMPORARY"];
const SCHEMA: [&str; 2] = ["USAGE", "CREATE"];
const TABLE: [&str; 7] = [
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "TRUNCATE",
    "REFERENCES",
    "TRIGGER",
];

/// Fields of a line of [`PgUsers::show_grants`].
const SEPARATOR: char = '\u{1f}';

/// SQL that writes a namespace of the current database for `schema`.
fn namespace_sql(schema: &str) -> String {
    let part = |x: &str| {
        format!("CASE WHEN {x} ~ '[.\"]' OR {x} = '' THEN '\"' || replace({x}, '\"', '\"\"') || '\"' ELSE {x} END")
    };
    format!(
        "{} || '.' || {}",
        part("current_database()::text"),
        part(schema)
    )
}

#[derive(Debug, Default, Clone, Copy)]
pub struct PgUsers;

fn role(account: &Account) -> String {
    quote_ident(&account.user)
}

fn scope_sql(scope: &GrantScope) -> Option<String> {
    match scope {
        GrantScope::Global => None,
        GrantScope::Database { database } => Some(match namespace::split(database) {
            (_, Some(schema)) => format!("SCHEMA {}", quote_ident(&schema)),
            (database, None) => format!("DATABASE {}", quote_ident(&database)),
        }),
        GrantScope::Table { database, table } => Some(format!(
            "TABLE {}.{}",
            quote_ident(
                &namespace::split(database)
                    .1
                    .unwrap_or_else(|| "public".into())
            ),
            quote_ident(table)
        )),
    }
}

impl UserDialect for PgUsers {
    fn list_accounts(&self) -> &'static str {
        "SELECT rolname::text, ''::text FROM pg_roles WHERE rolname NOT LIKE 'pg\\_%' ORDER BY rolname"
    }

    fn hosts(&self) -> bool {
        false
    }

    fn show_grants(&self, account: &Account) -> String {
        let name = quote_text(&account.user);
        let sep = format!("E'\\x{:02x}'", SEPARATOR as u32);
        format!(
            "SELECT 'GLOBAL' || {sep} || concat_ws(',', \
               CASE WHEN rolcanlogin THEN 'LOGIN' END, CASE WHEN rolsuper THEN 'SUPERUSER' END, \
               CASE WHEN rolcreatedb THEN 'CREATEDB' END, CASE WHEN rolcreaterole THEN 'CREATEROLE' END, \
               CASE WHEN rolinherit THEN 'INHERIT' END, CASE WHEN rolreplication THEN 'REPLICATION' END, \
               CASE WHEN rolbypassrls THEN 'BYPASSRLS' END) \
             FROM pg_roles WHERE rolname = {name} \
             UNION ALL \
             SELECT 'DATABASE' || {sep} || d.datname || {sep} || string_agg(a.privilege_type, ',' ORDER BY a.privilege_type) \
               || {sep} || bool_or(a.is_grantable)::text \
             FROM pg_database d, aclexplode(d.datacl) a \
             WHERE a.grantee = (SELECT oid FROM pg_roles WHERE rolname = {name}) GROUP BY d.datname \
             UNION ALL \
             SELECT 'SCHEMA' || {sep} || {} || {sep} || string_agg(a.privilege_type, ',' ORDER BY a.privilege_type) \
               || {sep} || bool_or(a.is_grantable)::text \
             FROM pg_namespace n, aclexplode(n.nspacl) a \
             WHERE a.grantee = (SELECT oid FROM pg_roles WHERE rolname = {name}) GROUP BY n.nspname \
             UNION ALL \
             SELECT 'TABLE' || {sep} || {} || {sep} || table_name::text || {sep} \
               || string_agg(privilege_type, ',' ORDER BY privilege_type) \
               || {sep} || bool_or(is_grantable = 'YES')::text \
             FROM information_schema.role_table_grants WHERE grantee = {name} \
             GROUP BY table_schema, table_name \
             UNION ALL \
             SELECT 'ROLE' || {sep} || r.rolname FROM pg_auth_members m \
             JOIN pg_roles r ON r.oid = m.roleid \
             WHERE m.member = (SELECT oid FROM pg_roles WHERE rolname = {name})",
            namespace_sql("n.nspname::text"),
            namespace_sql("table_schema::text"),
        )
    }

    fn parse_grants(&self, account: &Account, lines: &[String]) -> UserDesign {
        let mut design = UserDesign {
            original: Some(account.clone()),
            user: account.user.clone(),
            host: account.host.clone(),
            ..UserDesign::default()
        };
        let known = |list: &[&str], privileges: &str| -> (Vec<String>, Vec<String>) {
            privileges
                .split(',')
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .partition(|p| list.contains(&p.as_str()))
        };
        for line in lines {
            let fields: Vec<&str> = line.split(SEPARATOR).collect();
            match fields.as_slice() {
                ["GLOBAL", attributes] => {
                    let (privileges, _) = known(&ATTRIBUTES, attributes);
                    design.grants.push(Grant {
                        scope: GrantScope::Global,
                        privileges,
                        grant_option: false,
                        kept: Vec::new(),
                    });
                }
                ["DATABASE", database, privileges, grantable] => {
                    let (privileges, kept) = known(&DATABASE, privileges);
                    design.grants.push(Grant {
                        scope: GrantScope::Database {
                            database: (*database).to_owned(),
                        },
                        privileges,
                        grant_option: *grantable == "true",
                        kept,
                    });
                }
                ["SCHEMA", namespace, privileges, grantable] => {
                    let (privileges, kept) = known(&SCHEMA, privileges);
                    design.grants.push(Grant {
                        scope: GrantScope::Database {
                            database: (*namespace).to_owned(),
                        },
                        privileges,
                        grant_option: *grantable == "true",
                        kept,
                    });
                }
                ["TABLE", namespace, table, privileges, grantable] => {
                    let (privileges, kept) = known(&TABLE, privileges);
                    design.grants.push(Grant {
                        scope: GrantScope::Table {
                            database: (*namespace).to_owned(),
                            table: (*table).to_owned(),
                        },
                        privileges,
                        grant_option: *grantable == "true",
                        kept,
                    });
                }
                ["ROLE", member_of] => design.other.push(format!(
                    "GRANT {} TO {}",
                    quote_ident(member_of),
                    quote_ident(&account.user)
                )),
                _ => {}
            }
        }
        design
    }

    fn privileges(&self, scope: &GrantScope) -> &'static [&'static str] {
        match scope {
            GrantScope::Global => &ATTRIBUTES,
            GrantScope::Database { database } if namespace::split(database).1.is_some() => &SCHEMA,
            GrantScope::Database { .. } => &DATABASE,
            GrantScope::Table { .. } => &TABLE,
        }
    }

    fn create_user(&self, account: &Account, password: Option<&str>) -> String {
        match password {
            Some(password) => format!(
                "CREATE ROLE {} LOGIN PASSWORD {}",
                role(account),
                quote_text(password)
            ),
            None => format!("CREATE ROLE {} LOGIN", role(account)),
        }
    }

    fn rename_user(&self, from: &Account, to: &Account) -> String {
        format!("ALTER ROLE {} RENAME TO {}", role(from), role(to))
    }

    fn set_password(&self, account: &Account, password: &str) -> String {
        format!(
            "ALTER ROLE {} PASSWORD {}",
            role(account),
            quote_text(password)
        )
    }

    /// A role with privileges cannot be dropped: what it owns in the current
    /// database goes to the user who drops it, its privileges there and on
    /// databases are revoked, then it goes.
    fn drop_user(&self, account: &Account) -> String {
        let role = role(account);
        format!(
            "REASSIGN OWNED BY {role} TO CURRENT_USER;\nDROP OWNED BY {role};\nDROP ROLE {role}"
        )
    }

    fn grant(
        &self,
        privileges: &[String],
        scope: &GrantScope,
        account: &Account,
        grant_option: bool,
    ) -> String {
        let Some(on) = scope_sql(scope) else {
            return format!("ALTER ROLE {} WITH {}", role(account), privileges.join(" "));
        };
        let list = if privileges.is_empty() {
            // Only the grant option for what the role has.
            "ALL PRIVILEGES".to_owned()
        } else {
            privileges.join(", ")
        };
        let option = if grant_option {
            " WITH GRANT OPTION"
        } else {
            ""
        };
        format!("GRANT {list} ON {on} TO {}{option}", role(account))
    }

    fn revoke(&self, privileges: &[String], scope: &GrantScope, account: &Account) -> String {
        let Some(on) = scope_sql(scope) else {
            let negated: Vec<String> = privileges
                .iter()
                .filter(|p| p.as_str() != "GRANT OPTION")
                .map(|p| format!("NO{p}"))
                .collect();
            return format!("ALTER ROLE {} WITH {}", role(account), negated.join(" "));
        };
        let option = privileges.iter().any(|p| p == "GRANT OPTION");
        let rest: Vec<&str> = privileges
            .iter()
            .map(String::as_str)
            .filter(|p| *p != "GRANT OPTION")
            .collect();
        let who = role(account);
        match (option, rest.is_empty()) {
            (true, true) => format!("REVOKE GRANT OPTION FOR ALL PRIVILEGES ON {on} FROM {who}"),
            (true, false) => format!(
                "REVOKE GRANT OPTION FOR ALL PRIVILEGES ON {on} FROM {who};\nREVOKE {} ON {on} FROM {who}",
                rest.join(", ")
            ),
            _ => format!("REVOKE {} ON {on} FROM {who}", rest.join(", ")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grants_are_read_and_written() {
        let account = Account {
            user: "shop".into(),
            host: String::new(),
        };
        let s = SEPARATOR;
        let lines = [
            format!("GLOBAL{s}LOGIN,CREATEDB"),
            format!("DATABASE{s}testdb{s}CONNECT,TEMPORARY{s}false"),
            format!("SCHEMA{s}testdb.sales{s}USAGE{s}true"),
            format!("TABLE{s}testdb.sales{s}orders{s}INSERT,SELECT,MAINTAIN{s}false"),
            format!("ROLE{s}readers"),
        ];
        let design = PgUsers.parse_grants(&account, &lines);
        assert_eq!(design.grants[0].privileges, ["LOGIN", "CREATEDB"]);
        assert_eq!(design.grants[3].kept, ["MAINTAIN"]);
        assert!(design.grants[2].grant_option);
        assert_eq!(design.other, ["GRANT \"readers\" TO \"shop\""]);
        assert_eq!(PgUsers.privileges(&design.grants[2].scope), SCHEMA);
        assert_eq!(
            PgUsers.grant(&["SELECT".into()], &design.grants[3].scope, &account, true),
            "GRANT SELECT ON TABLE \"sales\".\"orders\" TO \"shop\" WITH GRANT OPTION"
        );
        assert_eq!(
            PgUsers.revoke(&["CREATEDB".into()], &GrantScope::Global, &account),
            "ALTER ROLE \"shop\" WITH NOCREATEDB"
        );
        assert_eq!(
            PgUsers.revoke(&["USAGE".into()], &design.grants[2].scope, &account),
            "REVOKE USAGE ON SCHEMA \"sales\" FROM \"shop\""
        );
    }
}
