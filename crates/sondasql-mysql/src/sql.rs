//! SQL text for MariaDB and MySQL.

use sondasql_core::PageQuery;

/// `name` as an identifier: in backticks, with backticks doubled.
pub(crate) fn quote_ident(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

/// `SELECT` of one page. It asks for one row more than the page holds, so
/// the caller knows whether more rows follow.
pub(crate) fn page_sql(query: &PageQuery) -> String {
    let mut sql = format!(
        "SELECT * FROM {}.{}",
        quote_ident(&query.database),
        quote_ident(&query.table)
    );
    if let Some(filter) = query.filter.as_deref().map(str::trim) {
        if !filter.is_empty() {
            // On lines of their own, so a `--` comment in the filter cannot
            // swallow the rest of the statement.
            sql.push_str(&format!("\nWHERE (\n{filter}\n)"));
        }
    }
    if let Some(order) = &query.order {
        sql.push_str(&format!(
            "\nORDER BY {} {}",
            quote_ident(&order.column),
            if order.descending { "DESC" } else { "ASC" }
        ));
    }
    sql.push_str(&format!(
        "\nLIMIT {} OFFSET {}",
        query.limit.saturating_add(1),
        query.offset
    ));
    sql
}

#[cfg(test)]
mod tests {
    use sondasql_core::SortOrder;

    use super::*;

    fn query() -> PageQuery {
        PageQuery {
            database: "test`db".into(),
            table: "orders".into(),
            filter: None,
            order: None,
            offset: 0,
            limit: 1000,
        }
    }

    #[test]
    fn identifiers_are_quoted() {
        assert_eq!(quote_ident("a"), "`a`");
        assert_eq!(quote_ident("we`ird"), "`we``ird`");
    }

    #[test]
    fn plain_page() {
        assert_eq!(
            page_sql(&query()),
            "SELECT * FROM `test``db`.`orders`\nLIMIT 1001 OFFSET 0"
        );
    }

    #[test]
    fn filtered_sorted_page() {
        let sql = page_sql(&PageQuery {
            filter: Some(" total > 10 -- big ".into()),
            order: Some(SortOrder {
                column: "created at".into(),
                descending: true,
            }),
            offset: 2000,
            ..query()
        });
        assert_eq!(
            sql,
            "SELECT * FROM `test``db`.`orders`\nWHERE (\ntotal > 10 -- big\n)\n\
             ORDER BY `created at` DESC\nLIMIT 1001 OFFSET 2000"
        );
    }

    #[test]
    fn blank_filter_is_ignored() {
        let sql = page_sql(&PageQuery {
            filter: Some("   ".into()),
            ..query()
        });
        assert!(!sql.contains("WHERE"));
    }
}
