//! Accounts of a server and their privileges, as the user manager edits
//! them. A driver reads the grants of an account and writes the
//! statements; this module finds what changed.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::design::DesignProblem;

/// An account: user name and the host it connects from.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Account {
    pub user: String,
    pub host: String,
}

/// What a grant is on.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(
    tag = "level",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum GrantScope {
    /// The whole server.
    Global,
    Database {
        database: String,
    },
    Table {
        database: String,
        table: String,
    },
}

/// The privileges of an account on one scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub scope: GrantScope,
    /// Upper case, as in `GRANT`: `SELECT`, `CREATE VIEW`.
    pub privileges: Vec<String>,
    #[serde(default)]
    pub grant_option: bool,
    /// Privileges the manager does not edit, as the server wrote them
    /// (column privileges, privileges of newer servers); they stay.
    #[serde(default)]
    pub kept: Vec<String>,
}

/// An account with its grants. `original` is the account as loaded,
/// `None` for a new one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UserDesign {
    pub original: Option<Account>,
    pub user: String,
    pub host: String,
    /// A new password; `None` keeps the old one.
    pub password: Option<String>,
    pub grants: Vec<Grant>,
    /// Grants the manager does not edit (roles, proxies, routines), as
    /// the server wrote them.
    pub other: Vec<String>,
}

impl UserDesign {
    pub fn account(&self) -> Account {
        Account {
            user: self.user.clone(),
            host: self.host.clone(),
        }
    }
}

/// A statement to run and the same statement as shown, without the
/// password.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserStatement {
    pub run: String,
    pub shown: String,
}

/// How a database writes accounts and grants.
pub trait UserDialect: Send + Sync {
    /// The statement that lists the accounts as user and host.
    fn list_accounts(&self) -> &'static str;

    /// Accounts have a host they connect from (MariaDB, MySQL); without,
    /// the host stays empty.
    fn hosts(&self) -> bool {
        true
    }

    /// The statement whose rows are the grants of `account`, one per row.
    fn show_grants(&self, account: &Account) -> String;

    /// The account as the manager edits it, read from its grants.
    fn parse_grants(&self, account: &Account, grants: &[String]) -> UserDesign;

    /// The privileges the manager offers on a scope.
    fn privileges(&self, scope: &GrantScope) -> &'static [&'static str];

    fn create_user(&self, account: &Account, password: Option<&str>) -> String;
    fn rename_user(&self, from: &Account, to: &Account) -> String;
    fn set_password(&self, account: &Account, password: &str) -> String;
    fn drop_user(&self, account: &Account) -> String;

    /// `GRANT privileges ON scope TO account`, with `WITH GRANT OPTION` if
    /// `grant_option`; `privileges` may be empty then.
    fn grant(
        &self,
        privileges: &[String],
        scope: &GrantScope,
        account: &Account,
        grant_option: bool,
    ) -> String;

    /// `REVOKE privileges ON scope FROM account`; `GRANT OPTION` may be one
    /// of them.
    fn revoke(&self, privileges: &[String], scope: &GrantScope, account: &Account) -> String;
}

/// What has to be fixed before `design` can be saved.
pub fn problems(design: &UserDesign) -> Vec<DesignProblem> {
    problems_with(design, true)
}

/// The same for a database whose accounts have no host without `hosts`.
pub fn problems_with(design: &UserDesign, hosts: bool) -> Vec<DesignProblem> {
    let mut out = Vec::new();
    if hosts && design.host.trim().is_empty() {
        out.push(DesignProblem::new("users.problem_host", &[]));
    }
    let mut scopes = BTreeSet::new();
    for grant in &design.grants {
        match &grant.scope {
            GrantScope::Database { database } if database.trim().is_empty() => {
                out.push(DesignProblem::new("users.problem_database", &[]));
            }
            GrantScope::Table { database, table }
                if database.trim().is_empty() || table.trim().is_empty() =>
            {
                out.push(DesignProblem::new("users.problem_table", &[]));
            }
            _ => {}
        }
        if !scopes.insert(&grant.scope) {
            out.push(DesignProblem::new("users.problem_scope_twice", &[]));
        }
    }
    out
}

fn by_scope(grants: &[Grant]) -> BTreeMap<&GrantScope, &Grant> {
    grants.iter().map(|g| (&g.scope, g)).collect()
}

/// The statements that make `design`: a new account, or what changes
/// `original` (the account as loaded) into it.
pub fn statements(
    dialect: &dyn UserDialect,
    original: Option<&UserDesign>,
    design: &UserDesign,
) -> Vec<UserStatement> {
    const HIDDEN: &str = "********";
    let plain = |sql: String| UserStatement {
        run: sql.clone(),
        shown: sql,
    };
    let account = design.account();
    let mut out = Vec::new();
    match original {
        None => out.push(UserStatement {
            run: dialect.create_user(&account, design.password.as_deref()),
            shown: dialect.create_user(&account, design.password.as_ref().map(|_| HIDDEN)),
        }),
        Some(original) => {
            let before = original.account();
            if before != account {
                out.push(plain(dialect.rename_user(&before, &account)));
            }
            if let Some(password) = &design.password {
                out.push(UserStatement {
                    run: dialect.set_password(&account, password),
                    shown: dialect.set_password(&account, HIDDEN),
                });
            }
        }
    }

    let old = original.map(|o| by_scope(&o.grants)).unwrap_or_default();
    let new = by_scope(&design.grants);
    let mut revokes = Vec::new();
    let mut grants = Vec::new();
    let scopes: BTreeSet<&GrantScope> = old.keys().chain(new.keys()).copied().collect();
    for scope in scopes {
        let had: BTreeSet<&String> = old
            .get(scope)
            .map_or_else(BTreeSet::new, |g| g.privileges.iter().collect());
        let has: BTreeSet<&String> = new
            .get(scope)
            .map_or_else(BTreeSet::new, |g| g.privileges.iter().collect());
        let had_option = old.get(scope).is_some_and(|g| g.grant_option);
        let has_option = new.get(scope).is_some_and(|g| g.grant_option);
        let order = |set: &BTreeSet<&String>, other: &BTreeSet<&String>| -> Vec<String> {
            set.difference(other).map(|p| (*p).clone()).collect()
        };
        let mut removed = order(&had, &has);
        if had_option && !has_option {
            removed.push("GRANT OPTION".into());
        }
        if !removed.is_empty() {
            revokes.push(plain(dialect.revoke(&removed, scope, &account)));
        }
        let added = order(&has, &had);
        if !added.is_empty() || (has_option && !had_option) {
            grants.push(plain(dialect.grant(
                &added,
                scope,
                &account,
                has_option && !had_option,
            )));
        }
    }
    out.extend(revokes);
    out.extend(grants);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Plain;
    impl UserDialect for Plain {
        fn list_accounts(&self) -> &'static str {
            ""
        }
        fn show_grants(&self, _: &Account) -> String {
            String::new()
        }
        fn parse_grants(&self, _: &Account, _: &[String]) -> UserDesign {
            UserDesign::default()
        }
        fn privileges(&self, _: &GrantScope) -> &'static [&'static str] {
            &[]
        }
        fn create_user(&self, a: &Account, password: Option<&str>) -> String {
            match password {
                Some(p) => format!("CREATE {}@{} {p}", a.user, a.host),
                None => format!("CREATE {}@{}", a.user, a.host),
            }
        }
        fn rename_user(&self, from: &Account, to: &Account) -> String {
            format!("RENAME {} {}", from.user, to.user)
        }
        fn set_password(&self, a: &Account, password: &str) -> String {
            format!("PASSWORD {} {password}", a.user)
        }
        fn drop_user(&self, a: &Account) -> String {
            format!("DROP {}", a.user)
        }
        fn grant(&self, p: &[String], s: &GrantScope, a: &Account, option: bool) -> String {
            format!(
                "GRANT {} ON {s:?} TO {}{}",
                p.join(","),
                a.user,
                if option { " +" } else { "" }
            )
        }
        fn revoke(&self, p: &[String], s: &GrantScope, a: &Account) -> String {
            format!("REVOKE {} ON {s:?} FROM {}", p.join(","), a.user)
        }
    }

    fn grant(scope: GrantScope, privileges: &[&str]) -> Grant {
        Grant {
            scope,
            privileges: privileges.iter().map(|p| (*p).to_owned()).collect(),
            grant_option: false,
            kept: Vec::new(),
        }
    }

    fn database(name: &str) -> GrantScope {
        GrantScope::Database {
            database: name.into(),
        }
    }

    fn runs(statements: &[UserStatement]) -> Vec<&str> {
        statements.iter().map(|s| s.run.as_str()).collect()
    }

    #[test]
    fn a_new_account_hides_its_password() {
        let design = UserDesign {
            user: "app".into(),
            host: "%".into(),
            password: Some("secret".into()),
            grants: vec![grant(database("shop"), &["SELECT", "INSERT"])],
            ..UserDesign::default()
        };
        let statements = statements(&Plain, None, &design);
        assert_eq!(
            runs(&statements),
            [
                "CREATE app@% secret",
                "GRANT INSERT,SELECT ON Database { database: \"shop\" } TO app"
            ]
        );
        assert_eq!(statements[0].shown, "CREATE app@% ********");
        assert!(problems(&design).is_empty());
    }

    #[test]
    fn changes_revoke_then_grant() {
        let original = UserDesign {
            original: Some(Account {
                user: "app".into(),
                host: "%".into(),
            }),
            user: "app".into(),
            host: "%".into(),
            grants: vec![
                grant(GrantScope::Global, &["PROCESS"]),
                grant(database("shop"), &["SELECT", "INSERT"]),
                grant(database("old"), &["SELECT"]),
            ],
            ..UserDesign::default()
        };
        let mut design = original.clone();
        design.user = "web".into();
        design.grants = vec![
            grant(GrantScope::Global, &["PROCESS"]),
            Grant {
                grant_option: true,
                ..grant(database("shop"), &["SELECT", "UPDATE"])
            },
        ];
        assert_eq!(
            runs(&statements(&Plain, Some(&original), &design)),
            [
                "RENAME app web",
                "REVOKE SELECT ON Database { database: \"old\" } FROM web",
                "REVOKE INSERT ON Database { database: \"shop\" } FROM web",
                "GRANT UPDATE ON Database { database: \"shop\" } TO web +",
            ]
        );
        assert!(statements(&Plain, Some(&original), &original).is_empty());
    }

    #[test]
    fn scopes_need_names_once() {
        let design = UserDesign {
            host: String::new(),
            grants: vec![grant(database(""), &[]), grant(database(""), &[])],
            ..UserDesign::default()
        };
        let keys: Vec<_> = problems(&design).iter().map(|p| p.key).collect();
        assert_eq!(
            keys,
            [
                "users.problem_host",
                "users.problem_database",
                "users.problem_database",
                "users.problem_scope_twice"
            ]
        );
    }

    #[test]
    fn problems_have_texts() {
        let source = include_str!("users.rs");
        for (pos, _) in source.match_indices("\"users.problem_") {
            let key = &source[pos + 1..pos + 1 + source[pos + 1..].find('"').unwrap()];
            if key.ends_with('_') {
                continue;
            }
            for language in [crate::config::Language::En, crate::config::Language::Pl] {
                assert!(crate::i18n::text(language, key).is_some(), "{key}");
            }
        }
    }
}
