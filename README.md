<div align="center">

<a href="assets/icon/sondasql-512.png"><img src="assets/icon/sondasql-512.png" alt="SondaSQL logo" width="128"></a>

# SondaSQL

**A lightweight, fast database client for MariaDB, MySQL, PostgreSQL, SQL Server and SQLite.**

English | [Polski](README.pl.md)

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
query runs and needs no installer: its window uses the web view the system
already has. You connect, pick a table and look at its data, or write SQL
and run it.

## Features

- **Session manager**: save connections with host, port, user, default
  database and TLS (with or without checking the certificate). Add, edit,
  duplicate and delete them. Passwords go to the system password store
  (Windows Credential Manager, macOS Keychain, Secret Service on Linux),
  never to a file. **Test connection** checks a session before you save it.
  Sessions can be put in folders, such as Production and Tests, put in
  your own order by dragging them, and found with the search field.
  As in HeidiSQL, a session can ask for its login on every connection,
  show only some databases, use certificates of its own (CA, client
  certificate and key), run a startup script, limit how long statements
  run, keep an idle connection open, log its statements to a file and
  count its connections.
- **Import from HeidiSQL**: the sessions of HeidiSQL (from the registry
  or a portable copy's `portable_settings.txt`) come with their folders,
  TLS and SSH tunnel; their passwords too if you choose, into the system
  password store.
- **SSH tunnel**: a session can reach its database through an SSH server,
  logging in with a password, a private key (with or without a
  passphrase) or an SSH agent (ssh-agent, the OpenSSH agent of Windows,
  Pageant). The first connection shows the server's key fingerprint to
  trust; a server that later shows another key is refused.
- **PostgreSQL, Microsoft SQL Server and SQLite** next to MariaDB and
  MySQL. PostgreSQL and SQL Server show the databases of a server with
  their schemas, from one session; SQLite opens a database file or makes a
  new one. Menus offer only what a database has (no user manager for
  SQLite, no events in PostgreSQL and SQL Server), and the editor colors,
  splits and formats each database's SQL, such as `$$` bodies of
  PostgreSQL functions and the batches between the `GO` lines of SQL
  Server.
- **Object tree**: server, databases (and schemas in PostgreSQL and SQL
  Server), tables,
  views, procedures, functions, triggers and events, and in PostgreSQL
  sequences, types and extensions, loaded when a node is opened. PostgreSQL
  functions show the types of their arguments, so each overload is a node
  of its own. **F5**
  refreshes the selected node. Several connections can be open at once,
  each marked with the icon of its database type. The server and its
  version (MariaDB, MySQL, PostgreSQL, SQL Server or SQLite) are shown on connect. A click shows a node in
  a preview tab that the next click replaces; a double click keeps it.
- **Data tab**: browse a table or view page by page (1000 rows by default,
  changeable in the settings) in the order of its primary key, sort by
  clicking a column header, filter with
  a `WHERE` condition and copy cells or rows. `NULL` is shown in grey
  italics, so it never looks like the text "NULL". Copied rows are
  tab-separated and paste into spreadsheets.
- **Query tabs** (Ctrl+T or the **+** after the tabs opens one more): SQL editor with syntax
  highlighting and line numbers. Run everything, the selection or the
  statement under the cursor; statements run in the database chosen in the
  tab (the one selected in the tree to start with). Each result opens in
  its own tab, with row count and time; `DELIMITER` works as in the `mysql`
  client, `GO` and `GO 5` as in the tools of SQL Server, whose `PRINT`
  lines are shown too. Errors point to the line and mark it in the editor. A running
  query can be cancelled. An `UPDATE` or `DELETE` without `WHERE` is asked
  about first (the settings can switch that off).
- **SQL files**: open a script in a query tab (Ctrl+Shift+O) and save it
  (Ctrl+S, Ctrl+Shift+S for another file); the tab shows the file name and
  a dot while there are unsaved changes. Line ends and a byte order mark
  stay as the file had them. File > Recent SQL files opens the last ones
  again, and SQL files dropped on the window open in query tabs.
- **Query tabs are kept**: their text, file and database open again the
  next time the session connects, also after quitting with unsaved changes.
  With **Open tabs again** in the settings (off by default), a session
  also opens its other tabs (data, structure, server and database details,
  processes and the rest) in the same order, with the same tab active.
- **Table designer** (the Structure tab of a table, or **New table…** on a
  database): edit columns (type, length, unsigned, NULL, auto increment,
  default, collation, comment, order), indexes, foreign keys and the
  table's engine, collation and comment in place. Saving shows the
  `ALTER TABLE` or `CREATE TABLE` statements first and writes only what
  changed.
- **Editors for views, procedures, functions, triggers and events** (their
  Structure tab, or **New** on a database): the parts of the `CREATE`
  statement in fields (definer, SQL security, algorithm and check option,
  parameters, return type, time, event and table of a trigger, schedule
  and status of an event) and the
  body in an SQL editor. Saving shows the statements first; if the server
  has to drop and make the object again and that fails, the old version
  comes back.
- **Data editing**: edit cells, set them to `NULL` or `DEFAULT`, add and
  delete rows. SondaSQL generates the `UPDATE`, `INSERT` and `DELETE`
  statements by primary key, shows them before saving and runs them in one
  transaction. A cell that someone else changed since it was loaded is not
  overwritten, and a row not deleted: nothing is saved, and the message
  shows the value now.
  Binary values are typed as hex (`0x0AFF`). Tables without a
  primary key and views are read-only.
  Closing a tab or SondaSQL with unsaved changes asks first.
  A query result that shows the rows of one table with its primary key
  (such as `SELECT * FROM orders WHERE total > 100`) is edited the same
  way; results of joins, expressions or grouping are read-only.
- **Find in the rows** (Ctrl+F in a grid): the cells that hold the text are
  marked, and **Enter** or **F3** goes from one to the next.
- **Record view**: one row as a list of its columns and values, for wide
  tables, with **PageUp** and **PageDown** to the other rows.
- **Columns of the grid**: drag a column name to move it, hide columns
  with the right-click menu of a column name or **Columns…**. The Data tab
  keeps the order and the hidden columns of each table.
- **Ranges of cells**: Shift+click or drag over cells; a bar under the grid
  shows how many there are and the sum, average, smallest and largest of
  their numbers. **Copy as** puts the selection on the clipboard as
  tab-separated text, CSV, JSON, a Markdown table, `INSERT`, `UPDATE` (by
  the primary key) or a list for `IN (…)`.
- **Paste into the grid** (Ctrl+V): cells copied from a spreadsheet go in
  from the selected cell on, rows past the last become new rows, and one
  value fills a selected range. **Duplicate rows** (Ctrl+D) copies rows
  without their key.
- **Foreign keys**: a right click on a value of a key column opens the row
  it points to; **Rows that refer to this one** opens the rows of other
  tables that point to it.
- **Column filters** in the Data tab: filters typed under the column names
  (`abc`, `=5`, `>10`, `1..9`, `!abc`, `NULL`) become the `WHERE` of the
  page.
- **Cell window** (Shift+Enter or the right-click menu): a long value
  whole, JSON formatted and checked, binary values in hex; save a value to
  a file, and in the Data tab edit it or load it from a file.
- **Export**: the rows of the Data tab or a query result to CSV (comma,
  semicolon or tab, optionally with a BOM for Excel and protected against
  formulas), SQL `INSERT` statements, JSON or a Markdown table, as a file
  or to the clipboard; to Excel (`.xlsx`) as a file.
- **Operations from the tree**: new database, drop a database; rename,
  duplicate (with or without its rows), empty or drop a table; drop a view,
  routine, trigger or event. The statement is shown first, and what deletes data
  asks for its name. **New query** on a table opens a ready
  `SELECT`, `INSERT`, `UPDATE` or `DELETE` by its primary key.
- **Filter from a cell**: a right click on a value in the Data tab shows
  the rows with that value, or with any other one.
- **Explain** (Ctrl+E): the plan of the statement under the cursor as a
  tree of its steps, with their rows and cost; full table scans are
  marked. The rows of the plan are a click away.
- **Parameters**: `WHERE id = :id` asks for the value of `:id` before the
  query runs, and keeps it for the next time.
- **Compare structure** (a right click on a table or a database): the
  statements that make a table or a whole database of the same type, on
  any open connection, look like this one, to copy or open in a query tab.
- **Compare data** (a right click on a table): the rows that a table on
  any open connection of the same type lacks, has with other values or has
  too many, matched by the primary key, a unique index or columns you
  choose, and the `INSERT`, `UPDATE` and `DELETE` statements that make it
  the same, to copy, open in a query tab or save as a file.
- **Relation diagram** (a right click on a database or a table): the tables
  and the foreign keys between them, to move around, search and save as a
  PNG picture or an SVG drawing.

  <a href="docs/diagram.png"><img src="docs/diagram.png" alt="Relation diagram of a shop database" width="760"></a>

- **Lost connections** are opened again by themselves (after sleep or a
  restart of the server); a command that only reads runs again on the new
  connection.
- **Manual commit** (the **Auto-commit** button of a query tab): changes
  wait in a transaction until **Commit** or **Rollback**, also those saved
  in the Data tab. The status bar shows an open transaction and how many
  statements changed something in it. Closing the connection, quitting or
  going back to auto-commit asks first. A connection that breaks in a
  transaction says that the server rolled it back and runs nothing again.
  A session can **start in manual commit mode**, for production databases.
- **Settings to another computer**: Settings > Another computer exports
  the settings and the sessions to a file and imports them; passwords stay
  in the password store.
- **Session color and read-only sessions**: a color marks a session (for
  example red for production) in the tree and the status bar; a read-only
  session runs only statements that read, and the server refuses writes.
- **Variables and status** of the server, with a filter.
- **Users and privileges**: add, rename and drop accounts, change their
  password, and grant or revoke privileges on the server, a database or a
  table with check boxes. Saving shows the `GRANT` and `REVOKE`
  statements first, with the password hidden.
- **Table maintenance**: analyze, check, optimize or repair tables, with
  the server's answer for each.
- **Find text in a database**: every table is counted with one query; a
  click opens the matching rows in the Data tab.
- **Favorite queries**: save SQL with a name and add it to an editor
  again from the list.
- **Processes**: the connections of the server and what they run, read
  again every 5 seconds; a statement or a whole connection can be killed.
- **Formatting** (Ctrl+Shift+F): one clause per line, keywords in
  capitals; only whitespace and the case of keywords change.
- **Database export**: a right click on a database in the tree exports its
  tables and views, with procedures, functions and triggers, as an SQL script:
  structure, data or both. A right click on a table exports the whole
  table as SQL, CSV or Excel; several tables go into one Excel file, each in
  a sheet of its own. Large tables are read in chunks, with progress and
  cancel. The file shows the database as it was when the export began, also
  when others work in it (not for MyISAM tables). Exports of PostgreSQL
  can have the privileges too.
- **Copy tables to another database** (a right click on a table or a
  database): tables and views go straight to another open connection of
  the same type, without a file between. Tables that are already there are
  replaced only after a yes. For collations that an older server does not
  have, the most similar ones there are offered.
- **Go to an object** (Ctrl+P): type a part of the name of a table, view
  or routine to open it.
- **Import of SQL files**: File > Import SQL file…, or a right click on a
  server or database, runs a script or dump (from SondaSQL, `mysqldump` or
  another client, also compressed as `.sql.gz`) statement by statement
  over a connection of its own, with progress and cancel. Large files are
  read in chunks, and binary data in a dump without `--hex-blob` arrives
  unchanged. It stops at
  the first error and names its line, or goes on and lists the failed
  statements.
- **Import of CSV and Excel files** (a right click on a table): a preview
  of the file, its encoding (UTF-8, UTF-16, Windows-1250, Windows-1252,
  ISO-8859-1 and -2) and separator found in it, and a table column chosen
  for each column of the file. Rows go in as `INSERT` statements of many
  rows each, with progress and cancel; rows whose key is already in the
  table can stop the import, be skipped or replace the old ones. Rows with
  too few or too many fields are pointed out. Amounts with a decimal comma
  (`1,5`, `1 234,50`) become numbers. Of an Excel file (`.xlsx`,
  `.xlsm`) you choose the sheet; dates, times and the results of formulas
  arrive as such. Files dropped on the window open there too, and those
  dropped on a table in the tree go into that table;
  while they are dragged over it, the window says what will happen.
- **New table from a CSV or Excel file** (*New* in the menu of a database,
  or a file dropped on it): the names and types of the columns and the
  primary key are found in the file, to correct before the import.
- **Query history** (Ctrl+H): every statement run, with session, database
  and time, searchable; a click puts it back into the editor.
- **Name completion** (Ctrl+Space, or a dot after a table name or alias):
  tables, columns, functions and keywords of the database the editor runs
  in; columns of the tables the statement uses come first, and
  `other_database.` lists the tables of another database or schema.
- **Large tables** stay smooth: only the visible rows of the grid are drawn.
- **Update notice**: "New version" in the status bar links to the newest
  release. For it, SondaSQL asks the public GitHub API on start and once a
  day while it stays open; "Check for updates" in the settings switches it
  off. See [What SondaSQL sends](#what-sondasql-sends).
- English and Polish UI, light and dark theme (following the system unless
  you choose one), a side panel you can resize and hide (Ctrl+B), one
  executable, no installer.

## Supported databases

| Database | Versions | Status |
|---|---|---|
| MariaDB | 10.6, 10.11, 11.4, 11.8 | Supported |
| MySQL | 8.0, 8.4, 9 | Supported |
| PostgreSQL | 13 to 19, with PostGIS, pgvector and TimescaleDB | Supported |
| SQLite | 3 (built in) | Supported |
| Microsoft SQL Server | 2019, 2022, 2025 | Supported |
| Firebird / InterBase | — | Planned |

SondaSQL tells MariaDB and MySQL apart by the server version and uses the
right statements for each. TLS connections use rustls, so no OpenSSL is
needed.

The integration tests run against each of these versions. PostgreSQL
shows databases, their schemas and the objects in them; one
session reaches every database of the server. Views (also materialized),
functions, procedures and triggers have their editors, roles their user
manager. SQLite opens a database file (or makes a new one); SQLite itself
is built into SondaSQL. As SQLite changes little of a table in place, the
table designer rebuilds the table for other changes, in one transaction,
keeping its rows.

SQL Server is reached with a SQL Server login; Windows and Microsoft Entra
logins are not supported yet. A session names a port or an instance
(`HOST\INSTANCE`, found by the SQL Server Browser) and encrypts the
connection with TLS, also with the strict mode of SQL Server 2022 and
later. SQL Server 2016 and 2017 should work, as the statements follow the
version of the server, but are not tested. SQL Server has no statement that
shows how a table was made, so SondaSQL writes the `CREATE TABLE` itself.
Partitions, filegroups, full-text, JSON and vector indexes are not part of
it, and encrypted modules and CLR code stay out of exports, which say so.

## Requirements

- Windows 10 or newer with the Microsoft Edge WebView2 Runtime (part of
  Windows 11 and of every up-to-date Windows 10).
- macOS 10.15 or newer, on Apple Silicon or Intel.
- Linux with WebKitGTK 4.1 (`libwebkit2gtk-4.1-0` on Debian and Ubuntu,
  `webkit2gtk4.1` on Fedora).
- A MariaDB, MySQL, PostgreSQL or SQL Server you can reach over the network,
  or a SQLite database file (SQLite is built in).

## Installation

Download the file for your system from the
[latest release](https://github.com/Pascold/SondaSQL/releases/latest):

| System | File |
|---|---|
| Windows x86_64 | `sondasql-vX.Y.Z-windows-x86_64.exe` |
| Linux x86_64 | `sondasql-vX.Y.Z-linux-x86_64.tar.gz` |
| macOS (Apple Silicon and Intel) | `sondasql-vX.Y.Z-macos-universal.dmg` |
| macOS, the app without a disk image | `sondasql-vX.Y.Z-macos-universal.app.tar.gz` |

There is no installer: put the executable anywhere and run it (on macOS,
drag **SondaSQL** from the disk image to *Applications*). Checksums are
in `SHA256SUMS.txt`, the licenses of the libraries in the program in
`sondasql-vX.Y.Z-third-party-licenses.txt` (since 0.4.2).
Every release file also has a signed build provenance
attestation, which proves it was built by this repository's release workflow.
To check a download with the [GitHub CLI](https://cli.github.com/):

```sh
gh attestation verify sondasql-vX.Y.Z-windows-x86_64.exe --repo Pascold/SondaSQL
```

- **Windows**: the binary is not code-signed yet, so SmartScreen may warn on
  the first start (*More info → Run anyway*).
- **macOS**: the app is not notarized. After copying it, remove the
  quarantine flag once: `xattr -dr com.apple.quarantine /Applications/SondaSQL.app`.
- **Linux**: install WebKitGTK 4.1 (see [Requirements](#requirements)),
  then `tar xzf sondasql-*.tar.gz && ./sondasql-*/sondasql`.

## Usage

1. Start SondaSQL. The session manager opens.
2. Click **New**, choose the database type and enter host, port, user and
   password (for SQLite: the database file, or **New…** for a new one),
   then **Test connection**. Save the session. Sessions of HeidiSQL come
   over with the import button next to **New**.
3. Click **Open** (or double-click the session). The tree on the left lists
   the databases of the server (in PostgreSQL and SQL Server with their schemas); a click on a node shows its details in a
   tab. **File > Disconnect** or the node's context menu closes
   the connection.
4. Expand a database and click a table. **Data** shows its rows,
   **Structure** its columns, indexes and foreign keys.
5. Open a query tab (Ctrl+T), write SQL and press **F9** to run it.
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
`history.toml` with the last 500 statements run, `editors.toml` with the
text of the query tabs of every session, `favorites.toml` with the saved
queries, `window.toml` with the window size and position, and
`sondasql.log` with the warnings of the last run, which helps in a bug
report. A session that logs its statements writes them to `logs` there,
unless you choose another file. Set the environment variable
`SONDASQL_HOME` to use another folder.

The passwords of sessions are not stored there; they are in the system
password store under the service name `SondaSQL`. SQL is kept as you typed
it, so a password written into a query tab stays in `editors.toml` until
you close the tab.

The web view keeps its own folder, with the layout of the window and the
grids and the last values of query parameters (`:id`):

| System | Web view folder |
|---|---|
| Windows | `%LOCALAPPDATA%\io.github.pascold.sondasql` |
| macOS | `~/Library/WebKit/io.github.pascold.sondasql` |
| Linux | `~/.local/share/io.github.pascold.sondasql` |

To remove SondaSQL, delete the sessions in SondaSQL (their passwords go
with them), quit, and delete both folders and the program.

If `config.toml` cannot be read, SondaSQL starts with the default settings,
says so in the status bar and keeps the old file as `config.toml.bak`.

### What SondaSQL sends

SondaSQL has no telemetry, no account and no server of its own. It
connects to:

- the database and SSH servers of your sessions, when you open or test one;
- `api.github.com`, for the newest release, on start and once a day, unless
  **Check for updates** is off. As with any visit, GitHub sees your IP
  address; the request also names the version of SondaSQL. It has nothing
  about you, your sessions or your databases. GitHub's
  [privacy statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement)
  applies to it.

On Windows the window is drawn by Microsoft Edge WebView2, a part of the
system that can send
[diagnostic data to Microsoft](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/data-privacy),
as set in the privacy settings of Windows.

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| **F9** | Run all statements of the Query tab |
| **Ctrl+F9** | Run the selection |
| **Ctrl+Enter** | Run the statement under the cursor |
| **Ctrl+E** | Show the plan (EXPLAIN) of the statement under the cursor |
| **Esc** (while running) | Cancel the running query |
| **F5** | Refresh the Data or Structure tab, the names for completion in a query tab, or the selected tree node |
| **Ctrl+Space** | Complete a table, column or keyword name in the editor; **Enter** or **Tab** takes it |
| **Ctrl+T** | New query tab for the current connection |
| **Ctrl+P** | Go to a table, view or routine by its name; **Enter** opens it, **Ctrl+Enter** its structure |
| **Ctrl+Shift+O** | Open an SQL file in a query tab |
| **Ctrl+S** | Save the query tab to its SQL file; **Ctrl+Shift+S** saves to another file |
| **Ctrl+W** | Close the tab (asks first if it has unsaved changes) |
| **Ctrl+Tab**, **Ctrl+Shift+Tab** | Next or previous tab; **Ctrl+1** to **Ctrl+8** a tab by its place, **Ctrl+9** the last |
| **Ctrl+B** | Show or hide the side panel |
| **Ctrl+H** | Query history |
| **Ctrl+O** | Session manager |
| **Ctrl+C** | Copy the selected cell, range or rows |
| **Ctrl+V** | Paste cells into the grid of an editable table |
| **Ctrl+D** | Duplicate the selected rows (without their key) |
| **Shift+click**, drag | Select a range of cells |
| **Click**, **Shift+click**, **Ctrl+click** on a cell or row number | Select rows |
| **Ctrl+F** | Search and replace in the query editor; in a grid, find a text in the rows |
| **Enter**, **F3** / **Shift+Enter**, **Shift+F3** | Next or previous match of the search in a grid |
| **PageDown**, **PageUp** | Next or previous row in the record view |
| **Ctrl+Shift+F** | Format the selection or the whole query editor |
| **Ctrl+,** | Settings (language, theme, keyboard shortcuts) |
| **Ctrl+Q** | Quit |
| **Double-click**, **F2** or **Enter** on a cell | Edit it (Data tab); **Enter** keeps the text, **Esc** throws it away |
| **Shift+Enter** on a cell | Open it in the cell window: the whole value, JSON or hex |

On macOS, use **Cmd** instead of **Ctrl**. These are the defaults: every
shortcut of the table can be changed or removed in **Settings > Keyboard
shortcuts**, except Ctrl+1 to Ctrl+9, completion and the keys of text
fields. Commit, Rollback and the switch to manual commit have no shortcut
at first; they can get one there.

## FAQ / Troubleshooting

**"Access denied for user"** — check the user name, the password and the
host the user is allowed to connect from (`'tester'@'%'` or
`'tester'@'localhost'`). MySQL treats `localhost` and `127.0.0.1` as
different hosts.

**"Authentication plugin is not supported"** — SondaSQL supports
`mysql_native_password`, `caching_sha2_password` (the MySQL 8 default) and
`ed25519` (MariaDB), with and without TLS. Other plugins, such as `parsec`
on MariaDB, are not supported yet; use a user with one of the three.

**"Connection refused" or "no answer within 10 seconds"** — the server is
not reachable on that host and port. Check that it runs, that it listens on
the network (`bind-address`) and that no firewall blocks the port.

**"invalid peer certificate"** — **Verify the server certificate** is on,
but the server uses a self-signed certificate, as most test servers do.
Turn the option off to keep the encryption without the check, or give the
server a certificate from a trusted authority. SQL Server makes such a
certificate for itself when it has none: **Trust the server certificate**
on the TLS page keeps the encryption without the check.

**Linux: the password is not saved** — SondaSQL keeps passwords in the
Secret Service (GNOME Keyring, KWallet). Make sure one runs and is unlocked.
Without it, untick **Save password**; SondaSQL then asks for the password
when connecting.

**A long query does not stop** — **Cancel** (or **Esc**) sends `KILL QUERY`
over a second connection. Every user may stop its own queries; the query
stops at the next point where the server checks for it, and the statements
after it are skipped.
If the statement does not stop within 5 seconds (the server ignores the
cancel, or the connection waits for an answer that never comes), SondaSQL
gives it up and opens the connection again. SQL Server needs no second
connection and no right to `KILL`: it is told over the same one.

**The tree or the structure does not load** — reading databases, tables,
structure and names may take 30 seconds at most. After that the request
ends with an error and the connection is opened again; press **F5** to try
once more. `sondasql.log` in the data folder says which request waited.

**Why do I see only 100000 rows?** — The Query tab keeps at most 100000
rows of one result and says so above the grid. A plain query stops soon
after, so the server does not send the rest; one that calls functions of
your own or locks rows is read to its end, as stopping would undo what it
did. Add a `LIMIT`, or browse the table in the **Data** tab, which loads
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

**Manual commit: the transaction closed by itself** — MariaDB and MySQL
commit the open transaction before `CREATE`, `ALTER`, `DROP`,
`TRUNCATE`, `GRANT` and similar statements, and roll it back after a
deadlock; the status bar says so. PostgreSQL and SQLite keep such
statements in the transaction. In PostgreSQL a transaction belongs to the
database it began in: commit or roll it back before running statements in
another database (other schemas of the same database are fine).

**Linux: the window does not open** — SondaSQL needs WebKitGTK 4.1:
`sudo apt install libwebkit2gtk-4.1-0` on Debian and Ubuntu, `sudo dnf
install webkit2gtk4.1` on Fedora.

**Windows: the window stays empty** — the Microsoft Edge WebView2 Runtime
is missing or broken. Install it from Microsoft (the "Evergreen" runtime).

## Building from source

```sh
git clone https://github.com/Pascold/SondaSQL.git
cd SondaSQL
npm ci
npm run tauri build
```

The binary is `target/release/sondasql` (`sondasql.exe` on Windows), with
the user interface inside; on macOS the build also makes `SondaSQL.app`
and a disk image. Rust 1.95 or newer and Node.js 20 or newer are required.
On Linux, install `libwebkit2gtk-4.1-dev librsvg2-dev` first.

The workspace has these crates:

| Crate | Purpose |
|---|---|
| `sondasql-core` | Everything that is not user interface: the `Driver` interface, settings, sessions, passwords, history, export, texts and the background worker |
| `sondasql-mysql` | MariaDB and MySQL driver |
| `sondasql-postgres` | PostgreSQL driver |
| `sondasql-mssql` | Microsoft SQL Server driver |
| `sondasql-sqlite` | SQLite driver, with SQLite built in |
| `sondasql` | The desktop application (`src-tauri/`): a thin layer of [Tauri 2](https://tauri.app) commands over `sondasql-core`; its user interface is in `ui/` (React, TypeScript, Tailwind CSS) |

The application only knows `sondasql-core`. A new database is a new crate
`sondasql-<database>` that implements `Driver`.

## Development

Test databases come from [DBDock](https://github.com/Pascold/DBDock), which
starts MariaDB, MySQL, PostgreSQL and SQL Server in Docker with one click. With its
default settings:

| Database | Port | Database | User / password |
|---|---|---|---|
| MariaDB | 3306 | `testdb` | `tester` / `tester123` |
| MySQL | 3307 | `testdb` | `tester` / `tester123` |
| PostgreSQL | 5432 | `testdb` | `tester` / `tester123` |
| SQL Server | 1433 | `testdb` | `tester` / `tester123` |

Unit tests run without a database: `npm run build`, then
`cargo test --workspace`. The integration tests of
`sondasql-mysql` need both DBDock databases running and are started with
`cargo test -p sondasql-mysql -- --ignored`, those of `sondasql-postgres`
with `cargo test -p sondasql-postgres -- --ignored` and those of
`sondasql-mssql` with `cargo test -p sondasql-mssql -- --ignored`. The
SQLite tests need no server. They read the ports and the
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
- [x] Export of whole tables and databases
- [x] Import of SQL files and dumps
- [x] History, autocompletion, first release `v0.1.0`
- [x] New user interface with Tauri 2: tabs, several query editors,
      themes that follow the system
- [x] Table designer, editors for views, routines and triggers
- [x] Users and privileges, table maintenance, finding text
- [x] SSH tunnel, import of CSV files
- [x] PostgreSQL and SQLite, import of HeidiSQL sessions
- [x] Grid tools, query plans and parameters, structure comparison
- [x] Manual commit with Commit and Rollback
- [x] Copying tables between servers, export to Excel, going to an object
      by its name
- [x] Relation diagram
- [x] Import of Excel files
- [x] Comparing the rows of tables, new tables from CSV and Excel files
- [x] Microsoft SQL Server

Later: Firebird / InterBase, MongoDB, Redis.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) and the
[Code of Conduct](CODE_OF_CONDUCT.md). Security issues: [SECURITY.md](SECURITY.md).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

### Third-party assets and trademarks

The database icons come from [Devicon](https://devicon.dev/) (MIT License,
Copyright (c) 2015 konpa), the user interface components from
[shadcn/ui](https://ui.shadcn.com/) (MIT License, Copyright (c) 2023
shadcn). Details and the full license texts are in
[ATTRIBUTIONS.md](ATTRIBUTIONS.md).

MySQL is a registered trademark of Oracle and/or its affiliates. MariaDB is
a registered trademark of MariaDB plc. Postgres, PostgreSQL and
the Slonik Logo are trademarks or registered trademarks of the PostgreSQL
Community Association of Canada. The logos are used only to show which
database a connection is for. SondaSQL is not affiliated with or endorsed
by their owners, nor by the HeidiSQL project.
