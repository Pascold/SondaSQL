//! Logins of SQL Server for the user manager. A login has server roles and
//! permissions of the server; in a database it is a user, made when it gets
//! its first permission there, with roles and permissions of the database,
//! of a schema (named by its namespace `database.schema`) and of a table.
//! `DENY`, roles of the database's own and permissions on other things stay
//! as they are.

use std::collections::BTreeMap;

use sondasql_core::namespace;
use sondasql_core::users::{Account, Grant, GrantScope, UserDesign, UserDialect};

use crate::sql::{qualified, quote, schema_of};

const SERVER_ROLES: [&str; 8] = [
    "SYSADMIN",
    "SERVERADMIN",
    "SECURITYADMIN",
    "PROCESSADMIN",
    "SETUPADMIN",
    "BULKADMIN",
    "DISKADMIN",
    "DBCREATOR",
];
const SERVER: [&str; 17] = [
    "SYSADMIN",
    "SERVERADMIN",
    "SECURITYADMIN",
    "PROCESSADMIN",
    "SETUPADMIN",
    "BULKADMIN",
    "DISKADMIN",
    "DBCREATOR",
    "CONNECT SQL",
    "CONTROL SERVER",
    "CREATE ANY DATABASE",
    "ALTER ANY DATABASE",
    "ALTER ANY LOGIN",
    "ALTER ANY CONNECTION",
    "VIEW ANY DATABASE",
    "VIEW ANY DEFINITION",
    "VIEW SERVER STATE",
];
const DATABASE_ROLES: [&str; 9] = [
    "DB_OWNER",
    "DB_DATAREADER",
    "DB_DATAWRITER",
    "DB_DDLADMIN",
    "DB_SECURITYADMIN",
    "DB_ACCESSADMIN",
    "DB_BACKUPOPERATOR",
    "DB_DENYDATAREADER",
    "DB_DENYDATAWRITER",
];
const DATABASE: [&str; 23] = [
    "DB_OWNER",
    "DB_DATAREADER",
    "DB_DATAWRITER",
    "DB_DDLADMIN",
    "DB_SECURITYADMIN",
    "DB_ACCESSADMIN",
    "DB_BACKUPOPERATOR",
    "DB_DENYDATAREADER",
    "DB_DENYDATAWRITER",
    "CONNECT",
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "EXECUTE",
    "REFERENCES",
    "ALTER",
    "CONTROL",
    "CREATE TABLE",
    "CREATE VIEW",
    "CREATE PROCEDURE",
    "CREATE FUNCTION",
    "VIEW DEFINITION",
];
const SCHEMA: [&str; 9] = [
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "EXECUTE",
    "REFERENCES",
    "ALTER",
    "CONTROL",
    "VIEW DEFINITION",
];
const TABLE: [&str; 8] = [
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "REFERENCES",
    "ALTER",
    "CONTROL",
    "VIEW DEFINITION",
];

/// Divides the fields of a line of [`SqlServerUsers::show_grants`].
const SEPARATOR: char = '\u{1f}';

#[derive(Debug, Default, Clone, Copy)]
pub struct SqlServerUsers;

/// A text as `CREATE LOGIN` and a batch in a batch take it: one literal.
fn plain(text: &str) -> String {
    format!("N'{}'", text.replace('\'', "''"))
}

/// Runs `sql` in `database`, and leaves the connection where it is.
fn inside(database: &str, sql: &str) -> String {
    format!("EXEC {}.sys.sp_executesql {}", quote(database), plain(sql))
}

/// `ON …` of a scope in its database, and what finds its permissions.
fn on(scope: &GrantScope) -> (String, String) {
    match scope {
        GrantScope::Global => Default::default(),
        GrantScope::Database { database } => match namespace::split(database).1 {
            None => (String::new(), "class = 0".into()),
            Some(schema) => (
                format!(" ON SCHEMA::{}", quote(&schema)),
                format!("class = 3 AND major_id = SCHEMA_ID({})", plain(&schema)),
            ),
        },
        GrantScope::Table { database, table } => {
            let name = qualified(&schema_of(database), table);
            (
                format!(" ON OBJECT::{name}"),
                format!(
                    "class = 1 AND minor_id = 0 AND major_id = OBJECT_ID({})",
                    plain(&name)
                ),
            )
        }
    }
}

fn database_of(scope: &GrantScope) -> String {
    match scope {
        GrantScope::Global => "master".into(),
        GrantScope::Database { database } | GrantScope::Table { database, .. } => {
            namespace::split(database).0
        }
    }
}

/// Roles among `privileges`, and the rest without `GRANT OPTION`.
fn divide<'a>(privileges: &'a [String], roles: &[&str]) -> (Vec<&'a str>, Vec<&'a str>) {
    privileges
        .iter()
        .map(String::as_str)
        .filter(|p| *p != "GRANT OPTION")
        .partition(|p| roles.contains(p))
}

/// A statement for the user a login is in a database, whose name may be
/// another one. Each part is text, then the name follows, then text.
fn for_user(login: &str, parts: &[(String, &str)], more: &str, make: bool) -> String {
    let name = plain(login);
    let missing = if make {
        format!(
            "IF @user IS NULL BEGIN CREATE USER {} FOR LOGIN {}; SET @user = {name}; END;\n",
            quote(login),
            quote(login)
        )
    } else {
        String::new()
    };
    let steps: String = parts
        .iter()
        .map(|(before, after)| {
            format!(
                "SET @sql += {} + QUOTENAME(@user) + {};\n",
                plain(before),
                plain(&format!("{after}; "))
            )
        })
        .collect();
    format!(
        "DECLARE @user sysname, @sql nvarchar(max) = N'';\n\
         SELECT @user = name FROM sys.database_principals WHERE sid = SUSER_SID({name});\n\
         {missing}{steps}{more}EXEC (@sql)"
    )
}

impl UserDialect for SqlServerUsers {
    fn list_accounts(&self) -> &'static str {
        "SELECT name, N'' FROM sys.server_principals WHERE type IN ('S', 'U', 'G') \
         AND name NOT LIKE N'##%' AND name NOT LIKE N'NT SERVICE\\%' \
         AND name NOT LIKE N'NT AUTHORITY\\%' ORDER BY name"
    }

    fn hosts(&self) -> bool {
        false
    }

    /// One line for each permission and role, from every database that can
    /// be opened.
    fn show_grants(&self, account: &Account) -> String {
        let sep = format!("NCHAR({})", SEPARATOR as u32);
        let line = |parts: &[&str]| {
            let parts: Vec<String> = parts
                .iter()
                .map(|p| format!("CAST({p} AS nvarchar(300)) COLLATE DATABASE_DEFAULT"))
                .collect();
            parts.join(&format!(" + {sep} + "))
        };
        let server = format!(
            "SELECT {} FROM sys.server_principals u \
             JOIN sys.server_role_members m ON m.member_principal_id = u.principal_id \
             JOIN sys.server_principals r ON r.principal_id = m.role_principal_id WHERE u.name = @login \
             UNION ALL SELECT {} FROM sys.server_principals u \
             JOIN sys.server_permissions p ON p.grantee_principal_id = u.principal_id \
             WHERE u.name = @login \
             UNION ALL SELECT {} FROM sys.server_principals WHERE name = @login AND is_disabled = 1",
            line(&["N'SERVER ROLE'", "r.name"]),
            line(&["N'SERVER'", "p.class_desc", "p.state", "p.permission_name"]),
            line(&["N'DISABLED'", "N''"]),
        );
        // `{db}` and `{name}` are the database, as a name and as a text.
        let database = format!(
            " UNION ALL SELECT {} FROM {{db}}.sys.database_principals u \
             JOIN {{db}}.sys.database_role_members m ON m.member_principal_id = u.principal_id \
             JOIN {{db}}.sys.database_principals r ON r.principal_id = m.role_principal_id \
             WHERE u.sid = SUSER_SID(@login) \
             UNION ALL SELECT {} FROM {{db}}.sys.database_principals u \
             JOIN {{db}}.sys.database_permissions p ON p.grantee_principal_id = u.principal_id \
             LEFT JOIN {{db}}.sys.objects o ON p.class = 1 AND o.object_id = p.major_id \
             LEFT JOIN {{db}}.sys.schemas s ON s.schema_id = CASE p.class WHEN 1 THEN o.schema_id \
             WHEN 3 THEN p.major_id END \
             LEFT JOIN {{db}}.sys.columns c ON p.class = 1 AND p.minor_id > 0 \
             AND c.object_id = p.major_id AND c.column_id = p.minor_id \
             WHERE u.sid = SUSER_SID(@login)",
            line(&["N'ROLE'", "{name}", "r.name"]),
            line(&[
                "N'DATABASE'",
                "{name}",
                "p.class",
                "COALESCE(s.name, N'')",
                "COALESCE(o.name, N'')",
                "COALESCE(o.type, '')",
                "COALESCE(c.name, N'')",
                "p.state",
                "p.permission_name",
            ]),
        );
        let database = plain(&database)
            .replace("{db}", "' + QUOTENAME(name) + N'")
            .replace("{name}", "N' + QUOTENAME(name, '''') + N'");
        format!(
            "DECLARE @sql nvarchar(max) = {};\n\
             SELECT @sql += CAST(N'' AS nvarchar(max)) + {database} FROM sys.databases \
             WHERE state = 0 AND HAS_DBACCESS(name) = 1;\n\
             EXEC sys.sp_executesql @sql, N'@login sysname', @login = {}",
            plain(&server),
            plain(&account.user)
        )
    }

    fn parse_grants(&self, account: &Account, lines: &[String]) -> UserDesign {
        let mut design = UserDesign {
            original: Some(account.clone()),
            user: account.user.clone(),
            host: account.host.clone(),
            ..UserDesign::default()
        };
        let mut grants: BTreeMap<GrantScope, Grant> = BTreeMap::new();
        let mut give = |scope: GrantScope, privilege: &str, known: &[&str], option: bool| {
            let grant = grants.entry(scope.clone()).or_insert_with(|| Grant {
                scope,
                privileges: Vec::new(),
                grant_option: false,
                kept: Vec::new(),
            });
            grant.grant_option |= option;
            if known.contains(&privilege) {
                grant.privileges.push(privilege.to_owned());
            } else {
                grant.kept.push(privilege.to_owned());
            }
        };
        let who = quote(&account.user);
        for line in lines {
            let fields: Vec<&str> = line.split(SEPARATOR).map(str::trim_end).collect();
            match fields.as_slice() {
                ["SERVER ROLE", role] => {
                    let name = role.to_ascii_uppercase();
                    if SERVER_ROLES.contains(&name.as_str()) {
                        give(GrantScope::Global, &name, &SERVER, false);
                    } else {
                        design.other.push(format!(
                            "ALTER SERVER ROLE {} ADD MEMBER {who}",
                            quote(role)
                        ));
                    }
                }
                ["SERVER", "SERVER", state @ ("G" | "W"), privilege] => {
                    give(GrantScope::Global, privilege, &SERVER, *state == "W");
                }
                ["SERVER", class, state, privilege] => design.other.push(format!(
                    "{} {privilege} ON {class} TO {who}",
                    if *state == "D" { "DENY" } else { "GRANT" }
                )),
                ["DISABLED", _] => design.other.push(format!("ALTER LOGIN {who} DISABLE")),
                ["ROLE", database, role] => {
                    let name = role.to_ascii_uppercase();
                    if DATABASE_ROLES.contains(&name.as_str()) {
                        let scope = GrantScope::Database {
                            database: namespace::whole(database),
                        };
                        give(scope, &name, &DATABASE, false);
                    } else {
                        design.other.push(format!(
                            "{}: ALTER ROLE {} ADD MEMBER {who}",
                            quote(database),
                            quote(role)
                        ));
                    }
                }
                ["DATABASE", database, class, schema, object, kind, column, state, privilege] => {
                    let whole = || namespace::whole(database);
                    let inner = || namespace::join(database, schema);
                    let granted = matches!(*state, "G" | "W");
                    let option = *state == "W";
                    match (*class, *kind, granted) {
                        ("0", _, true) => {
                            let scope = GrantScope::Database { database: whole() };
                            give(scope, privilege, &DATABASE, option);
                        }
                        ("3", _, true) => {
                            let scope = GrantScope::Database { database: inner() };
                            give(scope, privilege, &SCHEMA, option);
                        }
                        ("1", "U" | "V", true) => {
                            let scope = GrantScope::Table {
                                database: inner(),
                                table: (*object).to_owned(),
                            };
                            if column.is_empty() {
                                give(scope, privilege, &TABLE, option);
                            } else {
                                let one = format!("{privilege} ({})", quote(column));
                                give(scope, &one, &TABLE, false);
                            }
                        }
                        _ => {
                            let target = match (schema.is_empty(), object.is_empty()) {
                                (false, false) => format!(" ON {}", qualified(schema, object)),
                                (false, true) => format!(" ON SCHEMA::{}", quote(schema)),
                                _ => String::new(),
                            };
                            design.other.push(format!(
                                "{}: {} {privilege}{target} TO {who}",
                                quote(database),
                                if *state == "D" { "DENY" } else { "GRANT" }
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
        design.grants = grants.into_values().collect();
        design
    }

    fn privileges(&self, scope: &GrantScope) -> &'static [&'static str] {
        match scope {
            GrantScope::Global => &SERVER,
            GrantScope::Database { database } if namespace::split(database).1.is_some() => &SCHEMA,
            GrantScope::Database { .. } => &DATABASE,
            GrantScope::Table { .. } => &TABLE,
        }
    }

    /// Accounts of Windows have a backslash and no password here.
    fn create_user(&self, account: &Account, password: Option<&str>) -> String {
        let name = quote(&account.user);
        match password {
            None if account.user.contains('\\') => format!("CREATE LOGIN {name} FROM WINDOWS"),
            password => format!(
                "CREATE LOGIN {name} WITH PASSWORD = {}",
                plain(password.unwrap_or_default())
            ),
        }
    }

    fn rename_user(&self, from: &Account, to: &Account) -> String {
        format!(
            "ALTER LOGIN {} WITH NAME = {}",
            quote(&from.user),
            quote(&to.user)
        )
    }

    fn set_password(&self, account: &Account, password: &str) -> String {
        format!(
            "ALTER LOGIN {} WITH PASSWORD = {}",
            quote(&account.user),
            plain(password)
        )
    }

    /// The login goes with its users. Schemas a user owns go to `dbo`.
    fn drop_user(&self, account: &Account) -> String {
        let name = plain(&account.user);
        let users = format!(
            "DECLARE @sql nvarchar(max) = N'', @user sysname;\n\
             SELECT @user = name FROM sys.database_principals WHERE sid = SUSER_SID({name}) AND name <> N'dbo';\n\
             SELECT @sql += N'ALTER AUTHORIZATION ON SCHEMA::' + QUOTENAME(name) + N' TO dbo; ' \
             FROM sys.schemas WHERE principal_id = USER_ID(@user);\n\
             IF @user IS NOT NULL SET @sql += N'DROP USER ' + QUOTENAME(@user);\n\
             EXEC (@sql)"
        );
        format!(
            "DECLARE @drop nvarchar(max) = N'', @in nvarchar(max) = {};\n\
             SELECT @drop += N'EXEC ' + QUOTENAME(name) + N'.sys.sp_executesql @in; ' \
             FROM sys.databases WHERE state = 0 AND HAS_DBACCESS(name) = 1 AND is_read_only = 0;\n\
             EXEC sys.sp_executesql @drop, N'@in nvarchar(max)', @in;\n\
             DROP LOGIN {}",
            plain(&users),
            quote(&account.user)
        )
    }

    fn grant(
        &self,
        privileges: &[String],
        scope: &GrantScope,
        account: &Account,
        grant_option: bool,
    ) -> String {
        let login = quote(&account.user);
        let option = if grant_option {
            " WITH GRANT OPTION"
        } else {
            ""
        };
        if *scope == GrantScope::Global {
            let (roles, permissions) = divide(privileges, &SERVER_ROLES);
            let mut out: Vec<String> = roles
                .iter()
                .map(|r| {
                    format!(
                        "ALTER SERVER ROLE {} ADD MEMBER {login}",
                        r.to_ascii_lowercase()
                    )
                })
                .collect();
            if !permissions.is_empty() {
                out.push(inside(
                    "master",
                    &format!("GRANT {} TO {login}{option}", permissions.join(", ")),
                ));
            }
            return out.join(";\n");
        }
        let (on, held) = on(scope);
        let (roles, permissions) = divide(privileges, &DATABASE_ROLES);
        let mut parts: Vec<(String, &str)> = roles
            .iter()
            .map(|r| {
                (
                    format!("ALTER ROLE {} ADD MEMBER ", r.to_ascii_lowercase()),
                    "",
                )
            })
            .collect();
        if !permissions.is_empty() {
            parts.push((format!("GRANT {}{on} TO ", permissions.join(", ")), option));
        }
        // What the user has already gets the option too.
        let more = if grant_option {
            format!(
                "SELECT @sql += N'GRANT ' + permission_name + {} + QUOTENAME(@user) + N' WITH GRANT OPTION; ' \
                 FROM sys.database_permissions WHERE grantee_principal_id = USER_ID(@user) AND state = 'G' AND {held};\n",
                plain(&format!("{on} TO "))
            )
        } else {
            String::new()
        };
        inside(
            &database_of(scope),
            &for_user(&account.user, &parts, &more, true),
        )
    }

    fn revoke(&self, privileges: &[String], scope: &GrantScope, account: &Account) -> String {
        let login = quote(&account.user);
        let option = privileges.iter().any(|p| p == "GRANT OPTION");
        if *scope == GrantScope::Global {
            let (roles, permissions) = divide(privileges, &SERVER_ROLES);
            let mut out: Vec<String> = roles
                .iter()
                .map(|r| {
                    format!(
                        "ALTER SERVER ROLE {} DROP MEMBER {login}",
                        r.to_ascii_lowercase()
                    )
                })
                .collect();
            if !permissions.is_empty() {
                out.push(inside(
                    "master",
                    &format!("REVOKE {} FROM {login} CASCADE", permissions.join(", ")),
                ));
            }
            if option {
                out.push(inside(
                    "master",
                    &format!(
                        "DECLARE @sql nvarchar(max) = N'';\n\
                         SELECT @sql += N'REVOKE GRANT OPTION FOR ' + permission_name + {} \
                         FROM sys.server_permissions WHERE class = 100 AND state = 'W' \
                         AND grantee_principal_id = SUSER_ID({});\nEXEC (@sql)",
                        plain(&format!(" FROM {login} CASCADE; ")),
                        plain(&account.user)
                    ),
                ));
            }
            return out.join(";\n");
        }
        let (on, held) = on(scope);
        let (roles, permissions) = divide(privileges, &DATABASE_ROLES);
        let mut parts: Vec<(String, &str)> = roles
            .iter()
            .map(|r| {
                (
                    format!("ALTER ROLE {} DROP MEMBER ", r.to_ascii_lowercase()),
                    "",
                )
            })
            .collect();
        if !permissions.is_empty() {
            let list = permissions.join(", ");
            parts.push((format!("REVOKE {list}{on} FROM "), " CASCADE"));
        }
        let more = if option {
            format!(
                "SELECT @sql += N'REVOKE GRANT OPTION FOR ' + permission_name + {} + QUOTENAME(@user) + N' CASCADE; ' \
                 FROM sys.database_permissions WHERE grantee_principal_id = USER_ID(@user) AND state = 'W' AND {held};\n",
                plain(&format!("{on} FROM "))
            )
        } else {
            String::new()
        };
        inside(
            &database_of(scope),
            &for_user(&account.user, &parts, &more, false),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account() -> Account {
        Account {
            user: "o'app".into(),
            host: String::new(),
        }
    }

    #[test]
    fn grants_are_read() {
        let lines: Vec<String> = [
            "SERVER ROLE|dbcreator",
            "SERVER ROLE|##MS_LoginManager##",
            "SERVER|SERVER|G |CONNECT SQL",
            "DISABLED|",
            "ROLE|shop|db_datareader",
            "ROLE|shop|readers",
            "DATABASE|shop|0|||||G |CONNECT",
            "DATABASE|shop|3|sales||||W |SELECT",
            "DATABASE|shop|1|sales|orders|U ||G |INSERT",
            "DATABASE|shop|1|sales|orders|U |price|G |UPDATE",
            "DATABASE|shop|1|sales|total|FN||G |EXECUTE",
            "DATABASE|shop|1|sales|orders|U ||D |DELETE",
        ]
        .iter()
        .map(|l| l.replace('|', &SEPARATOR.to_string()))
        .collect();
        let design = SqlServerUsers.parse_grants(&account(), &lines);
        let shown: Vec<(Vec<&str>, bool)> = design
            .grants
            .iter()
            .map(|g| {
                (
                    g.privileges.iter().map(String::as_str).collect(),
                    g.grant_option,
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                (vec!["DBCREATOR", "CONNECT SQL"], false),
                (vec!["DB_DATAREADER", "CONNECT"], false),
                (vec!["SELECT"], true),
                (vec!["INSERT"], false),
            ]
        );
        assert_eq!(design.grants[3].kept, ["UPDATE ([price])"]);
        assert_eq!(design.other.len(), 5);
        assert!(design
            .other
            .iter()
            .any(|o| o == "[shop]: DENY DELETE ON [sales].[orders] TO [o'app]"));
    }

    #[test]
    fn passwords_and_names_are_quoted() {
        assert_eq!(
            SqlServerUsers.create_user(&account(), Some("a'b")),
            "CREATE LOGIN [o'app] WITH PASSWORD = N'a''b'"
        );
        let scope = GrantScope::Table {
            database: "shop.sales".into(),
            table: "or]ders".into(),
        };
        let sql = SqlServerUsers.grant(&["SELECT".into()], &scope, &account(), false);
        assert!(sql.starts_with("EXEC [shop].sys.sp_executesql N'"), "{sql}");
        assert!(
            sql.contains("GRANT SELECT ON OBJECT::[sales].[or]]ders] TO "),
            "{sql}"
        );
        assert!(sql.contains("N''o''''app''"), "{sql}");
    }

    #[test]
    fn roles_are_not_granted() {
        let sql = SqlServerUsers.grant(
            &["SYSADMIN".into(), "VIEW SERVER STATE".into()],
            &GrantScope::Global,
            &account(),
            false,
        );
        assert_eq!(
            sql,
            "ALTER SERVER ROLE sysadmin ADD MEMBER [o'app];\n\
             EXEC [master].sys.sp_executesql N'GRANT VIEW SERVER STATE TO [o''app]'"
        );
    }
}
