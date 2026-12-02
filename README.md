<div align="center">

<a href="assets/icon/sondasql-512.png"><img src="assets/icon/sondasql-512.png" alt="SondaSQL logo" width="128"></a>

# SondaSQL

**A lightweight, fast database client for MariaDB and MySQL.**

[![CI](https://github.com/Pascold/SondaSQL/actions/workflows/ci.yml/badge.svg)](https://github.com/Pascold/SondaSQL/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/Pascold/SondaSQL?sort=semver)](https://github.com/Pascold/SondaSQL/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/Pascold/SondaSQL/total)](https://github.com/Pascold/SondaSQL/releases)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)
[![Rust 1.95+](https://img.shields.io/badge/rust-1.95%2B-orange?logo=rust)](https://www.rust-lang.org)
[![Platforms](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey)](#installation)
[![PRs welcome](https://img.shields.io/badge/PRs-welcome-brightgreen)](CONTRIBUTING.md)

<a href="docs/screenshot.png"><img src="docs/screenshot.png" alt="SondaSQL main window" width="820"></a>

</div>

SondaSQL is a small, single-file desktop app for browsing and querying
databases, in the spirit of HeidiSQL. It starts fast, never freezes while a
query runs and needs no installer or runtime. You connect, pick a table and
look at its data, or write SQL and run it.

## Features

- **Session manager**: save connections with host, port, user, default
  database and TLS (with or without checking the certificate). Add, edit,
  duplicate and delete them. Passwords go to the system password store
  (Windows Credential Manager, macOS Keychain, Secret Service on Linux),
  never to a file. **Test connection** checks a session before you save it.
- **Object tree**: server, databases, tables, views, procedures and
  functions, loaded when a node is opened. **F5** refreshes the selected
  node. Several connections can be open at once. The server version and
  variant (MariaDB or MySQL) are shown on connect.
- **Data tab**: browse a table or view page by page (1000 rows by default,
  changeable in the settings), sort by clicking a column header, filter with
  a `WHERE` condition and copy cells or rows. `NULL` is shown in grey
  italics, so it never looks like the text "NULL". Copied rows are
  tab-separated and paste into spreadsheets.
- **Query tab**: SQL editor with syntax highlighting and line numbers. Run
  everything, the selection or the statement under the cursor; statements
  run in the database selected in the tree. Each result opens in its own
  tab, with row count and time; `DELIMITER` works as in the `mysql` client.
  Errors point to the line. A running query can be cancelled.
- **Structure tab**: columns (type, null, default, extra, collation,
  comment), indexes, foreign keys and the highlighted `CREATE` statement of
  a table; columns and statement of a view; the statement of a procedure
  or function. The lists can be selected and copied like data.
- **Data editing**: edit cells, set them to `NULL` or `DEFAULT`, add and
  delete rows. SondaSQL generates the `UPDATE`, `INSERT` and `DELETE`
  statements by primary key, shows them before saving and runs them in one
  transaction. Tables without a primary key and views are read-only.
- **Export**: the rows of the Data tab or a query result to CSV (comma,
  semicolon or tab, optionally with a BOM for Excel) or SQL `INSERT`
  statements, as a file or to the clipboard.
- **Query history** (Ctrl+H): every statement run, with session, database
  and time, searchable; a click puts it back into the editor.
- **Name completion** (Ctrl+Space, or a dot after a table name): tables,
  columns and keywords of the database the editor runs in.
- **Large tables** stay smooth: only the visible rows of the grid are drawn.
- English and Polish UI, light and dark theme, one executable, no installer.

## Supported databases

| Database | Versions | Status |
|---|---|---|
| MariaDB | 10.6 and newer | Supported |
| MySQL | 8.0 and newer | Supported |
| PostgreSQL | — | Planned |
| SQLite | — | Planned |
| MS SQL Server | — | Planned |
| Firebird / InterBase | — | Planned |

SondaSQL tells MariaDB and MySQL apart by the server version and uses the
right statements for each. TLS connections use rustls, so no OpenSSL is
needed.

## Requirements

- Windows 10 or newer, macOS 11 or newer, or Linux with X11 or Wayland.
- A graphics driver with OpenGL 2.0 or newer.
- A MariaDB or MySQL server you can reach over the network.

## Installation

Download the file for your system from the
[latest release](https://github.com/Pascold/SondaSQL/releases/latest):

| System | File |
|---|---|
| Windows x86_64 | `sondasql-vX.Y.Z-windows-x86_64.exe` |
| Linux x86_64 | `sondasql-vX.Y.Z-linux-x86_64.tar.gz` |
| macOS Apple Silicon | `sondasql-vX.Y.Z-macos-aarch64.tar.gz` |
| macOS Intel | `sondasql-vX.Y.Z-macos-x86_64.tar.gz` |

There is no installer: put the executable anywhere and run it. Checksums are
in `SHA256SUMS.txt`. Every release file also has a signed build provenance
attestation, which proves it was built by this repository's release workflow.
To check a download with the [GitHub CLI](https://cli.github.com/):

```sh
gh attestation verify sondasql-vX.Y.Z-windows-x86_64.exe --repo Pascold/SondaSQL
```

- **Windows**: the binary is not code-signed yet, so SmartScreen may warn on
  the first start (*More info → Run anyway*).
- **macOS**: the binary is not notarized. After unpacking, remove the
  quarantine flag once: `xattr -d com.apple.quarantine ./sondasql`.
- **Linux**: `tar xzf sondasql-*.tar.gz && ./sondasql-*/sondasql`.

## Usage

1. Start SondaSQL. The session manager opens.
2. Click **New**, enter host, port, user and password, then **Test
   connection**. Save the session.
3. Click **Open** (or double-click the session). The tree on the left lists
   the databases of the server; the right side shows the details of the
   selected node. **File > Disconnect** or the node's context menu closes
   the connection.
4. Expand a database and click a table. **Data** shows its rows,
   **Structure** its columns, indexes and foreign keys.
5. Open the **Query** tab (Ctrl+T), write SQL and press **F9** to run it.
   **Ctrl+Space** completes table and column names.

> **Never use production credentials while you try SondaSQL.** Point it at a
> test database first, for example one started with
> [DBDock](https://github.com/Pascold/DBDock). Data editing writes to the
> server as soon as you confirm the generated SQL.

### Where are my files?

| System | Data folder |
|---|---|
| Windows | `%APPDATA%\SondaSQL\config` |
| macOS | `~/Library/Application Support/SondaSQL` |
| Linux | `~/.config/sondasql` |

It contains `config.toml` with the settings and the sessions,
`history.toml` with the last 500 statements run, and `window.ron` with the
window size and position. Passwords are not stored
there; they are in the system password store under the service name
`SondaSQL`. Set the environment variable `SONDASQL_HOME` to use another
folder.

If `config.toml` cannot be read, SondaSQL starts with the default settings,
says so in the status bar and keeps the old file as `config.toml.bak`.

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| **F9** | Run all statements of the Query tab |
| **Ctrl+F9** | Run the selection |
| **Ctrl+Enter** | Run the statement under the cursor |
| **Esc** (while running) | Cancel the running query |
| **F5** | Refresh the selected tree node or the Data tab |
| **Ctrl+Space** | Complete a table, column or keyword name in the editor |
| **Ctrl+T** | Show the Query tab of the current connection |
| **Ctrl+H** | Query history |
| **Ctrl+O** | Session manager |
| **Ctrl+C** | Copy the selected cell or rows |
| **Click**, **Shift+click**, **Ctrl+click** on a row number | Select rows |
| **Ctrl+,** | Settings (language, theme) |
| **Ctrl+Q** | Quit |
| **Double-click**, **F2** or **Enter** on a cell | Edit it (Data tab); **Enter** keeps the text, **Esc** throws it away |

On macOS, use **Cmd** instead of **Ctrl**.

## FAQ / Troubleshooting

**"Access denied for user"** — check the user name, the password and the
host the user is allowed to connect from (`'tester'@'%'` or
`'tester'@'localhost'`). MySQL treats `localhost` and `127.0.0.1` as
different hosts.

**"Authentication plugin is not supported"** — SondaSQL supports
`mysql_native_password` and `caching_sha2_password` (the MySQL 8 default),
with and without TLS. Other plugins, such as `ed25519` on MariaDB, are not
supported yet; use a user with one of the two.

**"Connection refused" or "no answer within 10 seconds"** — the server is
not reachable on that host and port. Check that it runs, that it listens on
the network (`bind-address`) and that no firewall blocks the port.

**"invalid peer certificate"** — **Verify the server certificate** is on,
but the server uses a self-signed certificate, as most test servers do.
Turn the option off to keep the encryption without the check, or give the
server a certificate from a trusted authority.

**Linux: the password is not saved** — SondaSQL keeps passwords in the
Secret Service (GNOME Keyring, KWallet). Make sure one runs and is unlocked.
Without it, untick **Save password**; SondaSQL then asks for the password
when connecting.

**A long query does not stop** — **Cancel** (or **Esc**) sends `KILL QUERY`
over a second connection. Every user may stop its own queries; the query
stops at the next point where the server checks for it, and the statements
after it are skipped.

**Why do I see only 100000 rows?** — The Query tab keeps at most 100000
rows of one result and says so above the grid; the server still sends all
of them. Add a `LIMIT`, or browse the table in the **Data** tab, which loads
it page by page.

**How are copied values formatted?** — A single cell is copied as its
text (`NULL` as the word `NULL`, binary data as `0x…` hex). Rows are copied
as tab-separated lines; `NULL` becomes an empty field, and fields with tabs,
line breaks or quotes are quoted the way spreadsheets expect.

**Why can I not edit this table?** — SondaSQL edits rows by their primary
key. Tables without one (or with a key over a column prefix) and views are
shown read-only, so an edit never changes more rows than you see.

**"Nothing was saved" after Save** — the changes run in one transaction,
and every statement must change exactly one row (`LIMIT 1` makes sure it
never changes more). If a row was changed or deleted by someone else in the
meantime, nothing is saved. **Discard**, press **F5** and edit again.
Tables of an engine without transactions, such as MyISAM, keep the
statements that ran before the failing one.

**Linux: the window does not open** — install the OpenGL and xkbcommon
libraries of your distribution, for example `libgl1` and `libxkbcommon0` on
Debian and Ubuntu.

## Building from source

```sh
git clone https://github.com/Pascold/SondaSQL.git
cd SondaSQL
cargo build --release
```

The binary is `target/release/sondasql` (`sondasql.exe` on Windows). On
Linux, install `libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev
libxkbcommon-dev` first. Rust 1.95 or newer is required.

The workspace has these crates:

| Crate | Purpose |
|---|---|
| `sondasql-core` | Everything that is not user interface: the `Driver` interface, settings, sessions, passwords, history, export, texts and the background worker |
| `sondasql-mysql` | MariaDB and MySQL driver |
| `sondasql` | The desktop application (egui) |
| `sondasql-tauri` | The new Tauri user interface, in progress (`src-tauri/`, web view in `ui/`); see [CONTRIBUTING.md](CONTRIBUTING.md) to build it |

The application only knows `sondasql-core`. A new database is a new crate
`sondasql-<database>` that implements `Driver`.

## Development

Test databases come from [DBDock](https://github.com/Pascold/DBDock), which
starts MariaDB and MySQL in Docker with one click. With its default settings:

| Database | Port | Database | User / password |
|---|---|---|---|
| MariaDB | 3306 | `testdb` | `tester` / `tester123` |
| MySQL | 3307 | `testdb` | `tester` / `tester123` |

Unit tests run without a database: `cargo test`. The integration tests of
`sondasql-mysql` need both DBDock databases running and are started with
`cargo test -p sondasql-mysql -- --ignored`. They read the ports and the
credentials from DBDock's `config.toml`, so changed DBDock settings work
too. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Roadmap

- [x] Repository, CI and release workflow
- [x] Main window, settings (language, theme)
- [x] Session manager with passwords in the system password store
- [x] Connection and object tree
- [x] Data tab with paging, sorting and filter
- [x] Query tab with highlighting, several result sets and cancel
- [x] Structure tab
- [x] Data editing by primary key
- [x] Export to CSV and SQL
- [x] History, autocompletion, first release `v0.1.0`
- [ ] New user interface with Tauri 2 (window, settings, themes, session
      manager, object tree, data, editing, queries and export are done; the
      structure tab follows)

Later: PostgreSQL, SQLite, MS SQL Server, Firebird / InterBase, MongoDB,
Redis, SSH tunnel, database dump and import.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) and the
[Code of Conduct](CODE_OF_CONDUCT.md). Security issues: [SECURITY.md](SECURITY.md).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.
