//! Accounts and privileges of MariaDB and MySQL: read from `SHOW GRANTS`,
//! changed with `CREATE USER`, `RENAME USER`, `ALTER USER`, `GRANT` and
//! `REVOKE`.

use sondasql_core::users::{Account, Grant, GrantScope, UserDesign, UserDialect};

use crate::design::{quote_text, unquote_ident, Tokens};
use crate::sql::quote_ident;

pub(crate) struct MySqlUsers;

const GLOBAL: &[&str] = &[
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "CREATE",
    "DROP",
    "RELOAD",
    "SHUTDOWN",
    "PROCESS",
    "FILE",
    "REFERENCES",
    "INDEX",
    "ALTER",
    "SHOW DATABASES",
    "SUPER",
    "CREATE TEMPORARY TABLES",
    "LOCK TABLES",
    "EXECUTE",
    "REPLICATION SLAVE",
    "REPLICATION CLIENT",
    "CREATE VIEW",
    "SHOW VIEW",
    "CREATE ROUTINE",
    "ALTER ROUTINE",
    "CREATE USER",
    "EVENT",
    "TRIGGER",
    "CREATE TABLESPACE",
];

const DATABASE: &[&str] = &[
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "CREATE",
    "DROP",
    "REFERENCES",
    "INDEX",
    "ALTER",
    "CREATE TEMPORARY TABLES",
    "LOCK TABLES",
    "EXECUTE",
    "CREATE VIEW",
    "SHOW VIEW",
    "CREATE ROUTINE",
    "ALTER ROUTINE",
    "EVENT",
    "TRIGGER",
];

const TABLE: &[&str] = &[
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "CREATE",
    "DROP",
    "REFERENCES",
    "INDEX",
    "ALTER",
    "CREATE VIEW",
    "SHOW VIEW",
    "TRIGGER",
];

/// `'user'@'host'`.
fn account_text(account: &Account) -> String {
    format!(
        "{}@{}",
        quote_text(&account.user),
        quote_text(&account.host)
    )
}

fn scope_text(scope: &GrantScope) -> String {
    match scope {
        GrantScope::Global => "*.*".into(),
        GrantScope::Database { database } => format!("{}.*", quote_ident(database)),
        GrantScope::Table { database, table } => {
            format!("{}.{}", quote_ident(database), quote_ident(table))
        }
    }
}

/// `*.*`, `` `db`.* `` or `` `db`.`t` `` as a scope; `None` for anything
/// else (an account of a proxy grant, a routine).
fn read_scope(text: &str) -> Option<GrantScope> {
    // Split at the dot outside backticks.
    let mut quoted = false;
    let mut dot = None;
    for (k, c) in text.char_indices() {
        match c {
            '`' => quoted = !quoted,
            '.' if !quoted => {
                dot = Some(k);
                break;
            }
            '@' | '\'' if !quoted => return None,
            _ => {}
        }
    }
    let dot = dot?;
    let (database, table) = (text[..dot].trim(), text[dot + 1..].trim());
    match (database, table) {
        ("*", "*") => Some(GrantScope::Global),
        ("*", _) => None,
        (database, "*") => Some(GrantScope::Database {
            database: unquote_ident(database),
        }),
        (database, table) => Some(GrantScope::Table {
            database: unquote_ident(database),
            table: unquote_ident(table),
        }),
    }
}

/// Words with single spaces, upper case: `CREATE  view` → `CREATE VIEW`.
fn normalized(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_uppercase()
}

impl UserDialect for MySqlUsers {
    fn list_accounts(&self) -> &'static str {
        // Roles of MariaDB have no host.
        "SELECT User, Host FROM mysql.user WHERE Host <> '' ORDER BY User, Host"
    }

    fn show_grants(&self, account: &Account) -> String {
        format!("SHOW GRANTS FOR {}", account_text(account))
    }

    fn parse_grants(&self, account: &Account, lines: &[String]) -> UserDesign {
        let mut design = UserDesign {
            original: Some(account.clone()),
            user: account.user.clone(),
            host: account.host.clone(),
            ..UserDesign::default()
        };
        for line in lines {
            let t = Tokens::new(line);
            let on = (1..t.len()).find(|&k| t.upper(k) == "ON");
            let to = on.and_then(|on| (on + 1..t.len()).find(|&k| t.upper(k) == "TO"));
            let scope = match (t.upper(0).as_str(), on, to) {
                // Grants on a routine stay as they are.
                ("GRANT", Some(on), Some(to))
                    if !matches!(
                        t.upper(on + 1).as_str(),
                        "PROCEDURE" | "FUNCTION" | "PACKAGE"
                    ) =>
                {
                    read_scope(t.raw(on + 1, to))
                }
                _ => None,
            };
            let (Some(scope), Some(on), Some(to)) = (scope, on, to) else {
                design.other.push(line.clone());
                continue;
            };
            let known = self.privileges(&scope);
            let mut privileges: Vec<String> = Vec::new();
            let mut kept: Vec<String> = Vec::new();
            for (from, until) in t.split_commas(1, on) {
                let text = t.raw(from, until);
                let name = normalized(text);
                if text.contains('(') {
                    kept.push(text.to_owned());
                } else if name == "ALL" || name == "ALL PRIVILEGES" {
                    privileges.extend(known.iter().map(|p| (*p).to_owned()));
                } else if name == "USAGE" {
                } else if known.contains(&name.as_str()) {
                    privileges.push(name);
                } else {
                    kept.push(text.to_owned());
                }
            }
            let grant_option =
                (to + 1..t.len()).any(|k| t.upper(k) == "GRANT" && t.upper(k + 1) == "OPTION");
            if privileges.is_empty() && kept.is_empty() && !grant_option {
                continue;
            }
            match design.grants.iter_mut().find(|g| g.scope == scope) {
                Some(grant) => {
                    for p in privileges {
                        if !grant.privileges.contains(&p) {
                            grant.privileges.push(p);
                        }
                    }
                    grant.kept.extend(kept);
                    grant.grant_option |= grant_option;
                }
                None => design.grants.push(Grant {
                    scope,
                    privileges,
                    grant_option,
                    kept,
                }),
            }
        }
        // The privileges in the order the manager shows them.
        for grant in &mut design.grants {
            let known = self.privileges(&grant.scope);
            grant
                .privileges
                .sort_by_key(|p| known.iter().position(|k| k == p));
        }
        design
    }

    fn privileges(&self, scope: &GrantScope) -> &'static [&'static str] {
        match scope {
            GrantScope::Global => GLOBAL,
            GrantScope::Database { .. } => DATABASE,
            GrantScope::Table { .. } => TABLE,
        }
    }

    fn create_user(&self, account: &Account, password: Option<&str>) -> String {
        match password {
            Some(password) => format!(
                "CREATE USER {} IDENTIFIED BY {}",
                account_text(account),
                quote_text(password)
            ),
            None => format!("CREATE USER {}", account_text(account)),
        }
    }

    fn rename_user(&self, from: &Account, to: &Account) -> String {
        format!("RENAME USER {} TO {}", account_text(from), account_text(to))
    }

    fn set_password(&self, account: &Account, password: &str) -> String {
        format!(
            "ALTER USER {} IDENTIFIED BY {}",
            account_text(account),
            quote_text(password)
        )
    }

    fn drop_user(&self, account: &Account) -> String {
        format!("DROP USER {}", account_text(account))
    }

    fn grant(
        &self,
        privileges: &[String],
        scope: &GrantScope,
        account: &Account,
        grant_option: bool,
    ) -> String {
        let list = if privileges.is_empty() {
            "USAGE".to_owned()
        } else {
            privileges.join(", ")
        };
        format!(
            "GRANT {list} ON {} TO {}{}",
            scope_text(scope),
            account_text(account),
            if grant_option {
                " WITH GRANT OPTION"
            } else {
                ""
            }
        )
    }

    fn revoke(&self, privileges: &[String], scope: &GrantScope, account: &Account) -> String {
        format!(
            "REVOKE {} ON {} FROM {}",
            privileges.join(", "),
            scope_text(scope),
            account_text(account)
        )
    }
}

#[cfg(test)]
mod tests {
    use sondasql_core::users::statements;

    use super::*;

    fn account() -> Account {
        Account {
            user: "app".into(),
            host: "%".into(),
        }
    }

    fn lines(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn grants_are_read() {
        let design = MySqlUsers.parse_grants(
            &account(),
            &lines(&[
                "GRANT PROCESS, SHOW DATABASES ON *.* TO `app`@`%` IDENTIFIED BY PASSWORD '*AB'",
                "GRANT BACKUP_ADMIN,SYSTEM_VARIABLES_ADMIN ON *.* TO `app`@`%`",
                "GRANT ALL PRIVILEGES ON `shop`.* TO `app`@`%` WITH GRANT OPTION",
                "GRANT SELECT, UPDATE (`name`, `price`) ON `shop`.`items` TO 'app'@'%'",
                "GRANT USAGE ON `my\\_db`.* TO `app`@`%`",
                "GRANT EXECUTE ON PROCEDURE `shop`.`p` TO `app`@`%`",
                "GRANT `reader`@`%` TO `app`@`%`",
                "GRANT PROXY ON ''@'%' TO 'app'@'%' WITH GRANT OPTION",
            ]),
        );
        assert_eq!(design.original, Some(account()));
        assert_eq!(design.grants.len(), 3);
        let global = &design.grants[0];
        assert_eq!(global.scope, GrantScope::Global);
        assert_eq!(global.privileges, ["PROCESS", "SHOW DATABASES"]);
        assert_eq!(global.kept, ["BACKUP_ADMIN", "SYSTEM_VARIABLES_ADMIN"]);
        let shop = &design.grants[1];
        assert_eq!(shop.privileges.len(), DATABASE.len());
        assert!(shop.grant_option);
        let items = &design.grants[2];
        assert_eq!(
            items.scope,
            GrantScope::Table {
                database: "shop".into(),
                table: "items".into()
            }
        );
        assert_eq!(items.privileges, ["SELECT"]);
        assert_eq!(items.kept, ["UPDATE (`name`, `price`)"]);
        assert_eq!(design.other.len(), 3);
    }

    #[test]
    fn statements_are_written() {
        let original = MySqlUsers.parse_grants(
            &account(),
            &lines(&["GRANT SELECT, INSERT ON `shop`.* TO `app`@`%`"]),
        );
        let mut design = original.clone();
        design.host = "localhost".into();
        design.password = Some("it's".into());
        design.grants[0].privileges = vec!["SELECT".into(), "DELETE".into()];
        design.grants.push(Grant {
            scope: GrantScope::Global,
            privileges: vec!["PROCESS".into()],
            grant_option: false,
            kept: Vec::new(),
        });
        let done = statements(&MySqlUsers, Some(&original), &design);
        let runs: Vec<_> = done.iter().map(|s| s.run.as_str()).collect();
        assert_eq!(
            runs,
            [
                "RENAME USER 'app'@'%' TO 'app'@'localhost'",
                "ALTER USER 'app'@'localhost' IDENTIFIED BY 'it''s'",
                "REVOKE INSERT ON `shop`.* FROM 'app'@'localhost'",
                "GRANT PROCESS ON *.* TO 'app'@'localhost'",
                "GRANT DELETE ON `shop`.* TO 'app'@'localhost'",
            ]
        );
        assert_eq!(
            done[1].shown,
            "ALTER USER 'app'@'localhost' IDENTIFIED BY '********'"
        );
    }
}
