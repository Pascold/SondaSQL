# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.6.0] - 2027-01-02

SondaSQL connects to Microsoft SQL Server, with everything it does for
the other databases.

### Added

- **Microsoft SQL Server** 2019, 2022 and 2025: data, query tabs, table
  designer, editors for views, procedures, functions and triggers, users
  and permissions, export, import, copying and comparing of tables,
  diagrams and the rest, as for the other databases.
- **Connections to SQL Server** by port or by instance (`HOST\INSTANCE`),
  with a SQL Server login. Encryption is off, required or strict (TDS 8.0).
  The certificate is checked unless **Trust the server certificate** is
  on, and when it is refused, the message says what to change. Sessions of
  SQL Server come over from HeidiSQL too.
- **Batches of T-SQL:** `GO` and `GO 5` split a script in query tabs and
  in imported files, but not inside texts and comments. `PRINT` lines and
  warnings are shown, and the line of an error counts from the start of
  the editor. `USE`, `#temp` tables and transactions last from one run to
  the next. T-SQL has its own colors, completion, formatting and graphical
  plans.
- **Cancel in SQL Server** stops the query over the same connection, so it
  needs no right to `KILL`, and the connection stays open.
- **The types of SQL Server**, with `decimal` and `money` to the last
  digit, `sql_variant`, `hierarchyid`, `geography` and `geometry`, and
  `json` and `vector` of 2025. Identity and computed columns and
  `rowversion` are read-only, and rows of tables with triggers are saved
  too.
- **Structure of SQL Server tables:** SondaSQL writes the `CREATE TABLE`
  that the server does not have, with `INCLUDE` columns, filters, checks
  and the names of defaults. Exports make tables, rows with
  `IDENTITY_INSERT`, foreign keys and modules in an order that runs, with
  `GO` between the batches.

### Changed

- curve25519-dalek 4.1.4, which comes with the MariaDB and MySQL library,
  fixes RUSTSEC-2026-0620. The builds of SondaSQL were not affected.

## [0.5.2] - 2027-01-02

The rows of two tables are compared, a CSV or Excel file becomes a new
table, and several tables go into one Excel file.

### Added

- **Compare data** (a right click on a table): which rows another table of
  the same type of database does not have, has with other values or has
  too many, such as a test and a production server. Rows are matched by
  the primary key, a unique index or columns that you choose, such as an
  email when the numbers differ between the servers. Columns can be left
  out, and the `INSERT`, `UPDATE` and, if wanted, `DELETE` statements that
  make the other table the same are there to copy, open in a query tab or
  save as a file. Nothing runs by itself.
- **New table from a CSV or Excel file**: drop the file on the window or
  on a database, or use the *New* menu of a database. SondaSQL reads the
  file and proposes a name, columns, types and a primary key to correct.
  If the import stops, the table is not kept.
- **Decimal commas in CSV and Excel files:** amounts such as `1,5` or
  `1 234,50` go into decimal and floating point columns as numbers, where
  they stopped the import before. SondaSQL finds them in the file, and a
  checkbox in the import window turns this on or off.
- **Files dropped on a table of the tree** are imported into that table,
  also of another connection than the one in sight. The row under the
  cursor is marked, closed databases open while the file rests on them,
  and long lists scroll.
- **Export of several tables to one Excel file**, each table and view in a
  sheet of its own, in the window that exports a database.

### Fixed

- **PostgreSQL:** aggregates (`CREATE AGGREGATE`) are in the tree and in the
  SQL export of a database, which left them out without a word.
- The window that drops a function no longer calls it a procedure.
- **Import of CSV and Excel files:** the preview of a file with many
  columns stays inside the window, and choosing another table keeps the
  format that was set.

## [0.5.1] - 2026-12-30

The relations of a database are shown as a diagram, Excel files go into
tables, and tables can be copied to older servers.

### Added

- **Relation diagram** (a right click on a database, a schema or a table):
  the tables with their columns and the foreign keys between them, arranged
  by themselves. Tables can be dragged and keep their place; a click shows
  what a table is related to, and a double click opens it. The lines go
  around the tables on their way. The diagram is saved as a PNG picture or
  an SVG drawing.
- **Import of Excel files** (`.xlsx`, `.xlsm`) into a table, in the window
  that imports CSV files: choose the sheet, see its rows and match the
  columns. Dates, times and the results of formulas arrive as such, and
  large sheets are read piece by piece.
- **Copying tables to a server without their collations**, such as from
  MariaDB 11 to 10.6 or to MySQL: SondaSQL offers the most similar
  collations that the server has and copies after a yes. Before, it
  refused. Collations named only in the code of a view, a generated
  column, a check or a routine are found too.
- **CSV and Excel files dropped on the window** open in the import window,
  with the table in sight or the one with the name of the file chosen.
- **Files dragged over the window** show what dropping them does, or why
  they cannot be dropped now. An open import window takes the file.

### Fixed

- **Narrow windows:** buttons of the toolbars above a query and the rows of
  a table that do not fit go to a second line; before, they were out of
  sight.
- **Import and export windows** no longer wait forever when the work is
  over in a moment, such as an import that fails at its first row.
- **PostgreSQL keys to partitioned tables** are listed once in the
  Structure tab, not once more for every partition.

### Security

- **SSH tunnels** refuse a server that shows another key while the
  connection is open, and a hostile server can no longer fill the memory
  (russh 0.67).
- **Linux:** another program of the same computer can no longer cut
  SondaSQL off from D-Bus (zbus 5.19).

## [0.5.0] - 2026-12-25

Tables can be copied straight to another server, an object is found by
its name with Ctrl+P, and results go to Excel files. Exports of
PostgreSQL hold more of what a database has.

### Added

- **Copy tables to another database** (a right click on a table or a
  database): tables and views go straight to another open connection of
  the same type, or to another database of the same one, without a file
  between. Tables that are already there are replaced only after a yes,
  and a copy onto itself is refused.
- **Go to an object** (Ctrl+P): type a part of the name of a table, view or
  routine and open it with Enter; Ctrl+Enter opens its structure.
- **Export to Excel**: results and whole tables as an `.xlsx` file, with
  numbers and dates as such. Numbers too long for Excel stay text, so no
  digit is lost.
- **MariaDB accounts with `ed25519` passwords** can log in.

### Changed

- **PostgreSQL exports** have row security with its policies, triggers
  that are switched off, the options of sequences and identity columns,
  and, if you want, the privileges. Exports of the data alone set the
  counters too, so new rows get free numbers.
- Exports begin a new `INSERT` after about 1 MB, so large values no longer
  make a statement that the server refuses to import.

### Fixed

- An import of a PostgreSQL export into another schema dropped tables of
  the same names in `public`. Exports made by older versions still do, so
  export again before such an import.
- **Compare structure** offers the schemas of a PostgreSQL connection also
  when they are not open in the tree.
- Shortcuts such as Ctrl+W no longer reach the tab behind an open window.
- Name completion knows the columns behind an alias of a table in another
  database.

## [0.4.2] - 2026-12-23

SondaSQL is more careful with your data: it asks before a statement
changes every row of a table, does not save over the changes of others,
and makes exports that import back whole. Large imports, exports and
databases with thousands of tables are faster, and loading rows can be
stopped.

### Added

- **Stop loading** in the Data tab (its button, or Esc): a sort or filter
  that takes long no longer holds up the whole session. The rows shown
  before stay.
- **A question before `UPDATE` and `DELETE` without `WHERE`**: a statement
  that would change every row of a table runs only after a yes. The
  settings can switch it off.
- **Protect against formulas** in the CSV export, off by default: texts
  that start with `=`, `+`, `-` or `@` get an apostrophe in front, so that
  Excel does not run them.
- **A warning about uneven rows of a CSV file**: the import window says how
  many rows have too few or too many fields and on which lines they are,
  before and after the import.
- Every release has the licenses of the libraries in SondaSQL as a text
  file, `sondasql-vX.Y.Z-third-party-licenses.txt`. The Linux archive and
  the macOS app have it inside, with `ATTRIBUTIONS.md`.

### Changed

- The setting **Check for updates** and the README say what GitHub sees:
  your IP address and the version of SondaSQL. The README also lists every
  connection SondaSQL makes and all its files, with those of the web view.
- On Linux and macOS only your own account can read the settings, history,
  open editors and logs of SondaSQL. Files of earlier versions are closed
  at the next start.
- Imports of SQL files with many single `INSERT` statements are several
  times faster, in SQLite far more: they no longer wait for the disk after
  each one. A failed statement still costs only itself.
- The tree draws only the rows in sight, so a database with thousands of
  tables opens at once.
- Saving in a grid checks that nobody else changed the cells since they
  were loaded, and for a deleted row the whole row. If someone did,
  nothing is saved and the message shows what the cell holds now.
- Exports see the database as it was when they began, so the rows of its
  tables fit each other while others work in it (not for MyISAM tables).
- Exports of large tables and views no longer get slower with every chunk.
- Completion knows many more functions of each database, and long results
  of queries that use them stop early too.
- The Data tab sorts by the primary key unless another column is chosen,
  and uses the key after that column. An edited row stays in its place in
  PostgreSQL, and pages no longer repeat or miss rows.
- Messages that something was done go away after a few seconds; problems
  stay until they are closed.
- The import windows say when an open transaction can get in the way.
- A narrow query tab shows the name of the database instead of the start
  of "Database:".
- **Long results stop early**: a query tab keeps 100000 rows of a result
  and no longer reads millions more for nothing. Queries that lock rows or
  call functions of your own are still read to their end, as stopping them
  would undo what they did.
- The export window says when an open transaction has changes that the
  file will not have.

### Fixed

- **Third-party licenses** had gaps: the Rust standard library, the
  WebView2 loader, Tailwind CSS and shadcn/ui were missing, and some
  libraries had a standard text without their real copyright notice. Those
  under the Mozilla Public License now link to their source code.
- The import from HeidiSQL (12.11 or newer) read passwords with characters
  such as `ł` or `ę` wrongly, so the session could not connect. Import such
  a session again or type its password.
- A stopped search in the database says how many tables it searched,
  instead of that no table has a matching row.
- After `SET autocommit = 0`, rows saved in the Data tab wait for a commit
  like everything else.
- Cancelling a query or a search that still waits for its turn no longer
  stops the query of another tab, and answers at once.
- The export of a table with a primary key of several columns reads it in
  the order of the key, so no row is left out or written twice.
- Messages of SondaSQL about the connection, such as a broken or read-only
  one, are in Polish in the Polish version. Errors of the server stay as
  the server writes them.
- `SET autocommit = 0` in MariaDB and MySQL: the transaction that the next
  change opens shows in the status bar, and closing the connection asks
  first instead of losing it.
- The bars of the Data tab fit narrow windows and a wide side panel: the
  column filters no longer lie over the page buttons.
- Words follow their number: "1 row" instead of "1 rows", and the right
  forms in Polish.
- An import of an SQL file no longer runs statements that stand in a
  comment of several lines.
- Saving a routine, trigger or event of MariaDB and MySQL that the server
  refuses never loses the old one, and it keeps its SQL mode.
- Read-only sessions refuse more statements that would write.
- Passwords typed in a query tab, such as in `ALTER USER`, stay out of
  the history and the query log.
- Exports import whole into another database: names of the old one, order
  of views and routines, triggers, counters, and the SQL mode and time
  zone of routines and events. Names with a line break are safe.
- A failed or cancelled export keeps the file that was there before.
- On Linux and macOS a file that is saved or exported again keeps its
  permissions.
- A CSV export comes back as it was: bytes, `BIT` columns and empty rows.
  A file with a quote that never closes is an error.
- Formatting no longer breaks operators of PostgreSQL such as `::` and
  `@>`, parameters such as `:limit` and tables named like a keyword. The
  view editor could not save such views.
- PostgreSQL: scripts with nested comments, `BEGIN ATOMIC` functions, rows
  of `COPY` and files of `pg_dump` run as they should, and strings with
  backslashes are read as the server reads them.
- PostgreSQL: tables whose key needs quotes open, functions whose
  arguments have no name can be saved, and a column can become `serial` or
  stop being it.
- PostgreSQL: triggers of the same name on several tables stand in the
  tree one by one, with their table, so the right one is edited or
  dropped.
- Structure comparison makes foreign keys after all tables, so its script
  runs to the end.
- `JSON` columns of MySQL show as text, and Explain draws the plans of
  MySQL 9.
- A new row with nothing but default values can be saved.
- Dropping, emptying and renaming run only for the name that is in the
  field.
- The close button of dialogs is translated.

## [0.4.1] - 2026-12-21

Changes can wait in a transaction until Commit or Rollback, for one
connection or from the start of a session, and a connection that breaks
in a transaction says so instead of going on quietly. The toolbar of a
query tab fits narrow windows.

### Added

- **Manual commit**: the **Auto-commit** button of a query tab switches the
  connection to manual commit. Statements that change something, and rows
  saved in the Data tab, then wait in a transaction until **Commit** or
  **Rollback**; the status bar shows the open transaction and how many
  statements changed something in it. Closing the connection, quitting or
  going back to auto-commit asks to commit or roll back first. A
  transaction typed with `BEGIN` is followed too.
- **Start in manual commit mode**, an option of a session (under
  Read-only), as a safety net for production databases: its connections
  begin in manual commit mode.
- When a connection breaks during a transaction, SondaSQL says that the
  server rolled it back and runs nothing of it again on the new
  connection. It also says when MariaDB or MySQL commit a transaction by
  themselves (before `CREATE`, `ALTER` and similar statements) or roll
  it back after a deadlock.
- In a PostgreSQL transaction a failed statement undoes only itself, so the
  changes before it stay; the transaction stays in the database it began
  in.

### Changed

- The toolbar of a query tab fits narrow windows and a wide side panel:
  its labels show by the width of the tab, the database list gets
  narrower, and what does not fit scrolls instead of being cut off.

### Fixed

- A failed script of several statements in SQLite no longer rolls back a
  transaction that was open before it.

## [0.4.0] - 2026-12-20

Grids select ranges of cells, copy them as CSV, JSON, Markdown or SQL,
take what spreadsheets copy and filter each column, and a value of a
foreign key opens the row it points to. Queries ask for their parameters,
show their plans as a tree and complete functions and the names of other
databases. The structure of tables and databases can be compared, lost
connections are opened again, and the settings and sessions move to
another computer.

### Added

- **Foreign keys lead to their rows**: a right click on a value of a key
  column opens the row it points to, and **Rows that refer to this one**
  opens the rows of other tables that point to the row. Read-only sessions
  have it too.
- **Paste into the grid** (Ctrl+V): tab-separated cells, as spreadsheets
  copy them, go in from the selected cell on; rows past the last become
  new rows, and one value fills a selected range. **Duplicate rows**
  (Ctrl+D) adds copies without their primary key.
- **Column filters** in the Data tab: a row of filters under the column
  names (`abc` holds it, `=5`, `<>x`, `>10`, `1..9`, `!abc`, `NULL`,
  `!NULL`); Enter filters the rows, together with the `WHERE` field.
- **Ranges of cells**: Shift+click or drag over cells. A bar under the
  grid shows how many cells there are and the sum, average, smallest and
  largest of their numbers; Ctrl+C copies the range.
- **Copy as**: the selection as tab-separated text with column names, CSV,
  JSON, a Markdown table, `INSERT`, `UPDATE` by the primary key or a list
  for `IN (…)`.
- **Parameters in queries**: `WHERE id = :id` asks for the value of each
  parameter before the query runs and keeps it for the next run. Numbers
  stay numbers, `NULL` is NULL and `=NOW()` is SQL as it is.
- **Explain as a tree**: Ctrl+E shows the plan of MariaDB, MySQL and
  PostgreSQL (from their JSON plans) and of SQLite as steps with their
  rows and cost, with full table scans marked.
- **Better completion**: functions of the database, columns of the tables
  the statement uses first (with their table), names in double quotes for
  PostgreSQL and SQLite, and `other_database.` or `other_schema.` for the
  tables of another database or schema.
- **Compare structure** of a table or a whole database with another one of
  the same type, on any open connection: the `ALTER`, `CREATE` and,
  optionally, `DROP` statements that make the other one the same, to copy
  or open in a query tab.
- **Lost connections are opened again**: a connection that broke (sleep,
  a restart of the server, a dropped network) or was idle for a minute is
  checked before the next command and opened again, with a note in the
  status bar. A command that only reads runs once more on the new
  connection instead of failing.
- **Settings to another computer**: Settings > Another computer exports
  the settings and the sessions to a file and imports them; sessions that
  are there already are left out, and passwords stay in the password store.

### Changed

- The **query timeout** of a session now stops every statement and works
  for SQLite too: a statement the server does not stop in time is
  cancelled, and the query tab says that the timeout stopped it.

## [0.3.4] - 2026-12-15

Query results of one table can be edited like the Data tab. Grids find
text with Ctrl+F, show one row as a record and keep the order and the
hidden columns of each table. Every keyboard shortcut can be changed in
the settings, and a plus after the tabs opens a query tab. A late cancel
no longer stops the next statement, scripts of SQLite and PostgreSQL
split by their own rules, and the SQLite designer keeps triggers whole.

### Added

- **Find in the rows** (Ctrl+F in a Data tab or a query result): the
  cells that hold the text are marked, **Enter** and **F3** go to the
  next one, **Shift+Enter** and **Shift+F3** to the previous one, with
  how many there are. The case does not matter, and the whole value
  counts.
- **Query results can be edited** like the Data tab when they show the
  rows of one table with its primary key, such as
  `SELECT * FROM orders WHERE total > 100`: the same editing, preview and
  save. Results of joins, expressions, aliases, `DISTINCT` or grouping
  stay read-only, and a result without the key columns says which are
  missing. A new run waits until the changes are saved or discarded.
- **Record view**: the **Record** button shows one row as a list of its
  columns and values, for wide tables; **PageUp** and **PageDown** go to
  the other rows, and the values can be edited there too.
- **Columns of the grid** can be hidden and moved: drag a column name, or
  use **Hide** and **Columns…** in the right-click menu of a column name.
  The Data tab keeps the order and the hidden columns of each table.
- **Keyboard shortcuts can be changed** in Settings > Keyboard shortcuts:
  click a shortcut and press the new keys, or Backspace for none. Keys
  that another command has move to the new one, letters alone are
  refused, and every shortcut or all of them go back to their defaults.
  Menus, tooltips and hints show the keys in use.
- A **+** after the tabs opens a new query tab, like Ctrl+T.
- The Start tab lists the shortcuts in use and has buttons for the
  settings and the keyboard shortcuts.

### Fixed

- Query tabs split a script by the rules of their database again:
  SQLite triggers (`BEGIN … END`) and PostgreSQL functions with `$$`
  bodies were cut at their first semicolon.
- A quick statement could leave its query tab showing it as running,
  when its answer came before the tab knew of the run.
- A cancel that reached MariaDB or MySQL late stopped the next statement
  of the connection instead ("Query execution was interrupted").
- **PostgreSQL**: saving changes in a Data tab ran them in the database
  the connection used last, which is another one after a table of another
  database was opened.
- **SQLite**: the table designer refuses to drop a column that a trigger
  of the table uses, and to rename one in a change that rebuilds the
  table, and names the trigger. Before, dropping it failed with an error
  of SQLite, and with a rebuild the trigger was made again unchanged and
  failed on the next insert.

## [0.3.3] - 2026-12-13

The About dialog lists the license of every library SondaSQL is built
from. Sessions show the logo of their database. Each overload of a
PostgreSQL function is a node of its own in the tree, and the commands
of the tree work in a PostgreSQL database the connection has not opened
yet.

### Added

- **Third-party licenses** in the About dialog shows the assets bundled
  with the app, their licenses and the trademark notices, and the license
  of every Rust crate and npm package the app is built from, with a
  search. The app itself carries them; `scripts/licenses.mjs` collects
  them on every build.

### Changed

- The icon of a session's database type is the logo of MariaDB, MySQL,
  PostgreSQL or SQLite instead of a two-letter badge, and the list of
  database types in the session form shows them too. The logos come from
  Devicon (MIT) and have the color of the text, so they follow the theme.
  Their license and the trademark notices are in `ATTRIBUTIONS.md`, linked
  from the README.
- The About dialog, the start page and the description of the program
  name PostgreSQL and SQLite next to MariaDB and MySQL.

### Fixed

- **PostgreSQL**: functions and procedures of the same name (overloads)
  are one node each in the tree, named with the types of their arguments,
  such as `add(integer, integer)`. The Structure tab and the editor show
  the overload chosen, **Drop** drops only that one, and a dump has every
  overload instead of the first, each under a comment such as
  `-- function "add"(integer, integer)`.
- **PostgreSQL**: **Drop**, **Rename**, **Empty** and the other commands
  of the tree failed with "schema does not exist" in a database the
  connection had not opened yet; they run in their own database now.
- **Empty table** from the tree left the open Data tab of the table with
  its old rows; the tab loads again now.
- The button that makes a new view, routine, trigger or user said
  **Create table**; it says **Create** now.
- The status bar showed what went well (a dropped table, a saved favorite
  or file) in red with an error sign, as if it had failed; it shows it
  with a green check now and keeps red for problems.

## [0.3.2] - 2026-12-12

The session manager has the options of HeidiSQL's: certificates of your
own, a login asked on every connection, a startup script, a query log and
connection statistics, among others. Sessions keep your order and can be
searched.

### Added

- The session manager keeps the sessions in your order: drag a session
  to another place in its folder, or use **Move up** and **Move down** in
  its right-click menu.
- A search field above the sessions finds them by name, folder, host,
  user or database; **Escape** empties it.
- The session form has the options of HeidiSQL's session manager:
  - **General**: ask for the user and password on every connection
    (nothing is saved), the databases the tree shows, a compressed protocol
    (MariaDB and MySQL) and a comment.
  - **SSL/TLS**: a CA certificate of your own, a client certificate and key
    for servers that ask for one, and checking the authority of the
    server's certificate without its host name.
  - **Advanced**: a startup script run on every new connection, a limit on
    how long statements run, a ping that keeps an idle connection open,
    the time zone of this computer, clear-text authentication for PAM and
    LDAP (MariaDB and MySQL), a pattern of databases to hide, and a log of
    the statements that change the structure, the data or only read.
  - **Statistics**: when the session was made, when it last connected and
    how often it connected or failed to.
- Import from HeidiSQL brings these options and the counts of its
  sessions too.

### Fixed

- Choosing a session in the session manager flashed the mark of unsaved
  changes next to it for a moment.
- A failed TLS connection to PostgreSQL says why, such as a certificate
  for another host name, instead of only that the handshake failed.

## [0.3.1] - 2026-12-12

SondaSQL shows sequences, types and extensions of PostgreSQL in the tree,
and its dumps of PostgreSQL bring the extensions their tables use. A
session shows the icon of its database type, and a table rebuilt by the
SQLite designer keeps its triggers.

### Added

- **PostgreSQL**: sequences, types (enums, domains, composite types and
  ranges) and extensions in the tree, with their `CREATE` statement in
  the Structure tab and Drop in the right-click menu. Materialized views
  have **Refresh**.
- Sessions show the icon of their database type in the session manager
  and the tree; MariaDB and MySQL after the first connection.

### Changed

- A dump of a PostgreSQL schema starts with `CREATE EXTENSION IF NOT
  EXISTS` for the extensions its tables use, such as PostGIS or pgvector,
  writes its types and sequences before the tables and makes hypertables
  of TimescaleDB again, so it goes into an empty database without steps
  by hand.

### Fixed

- SQLite: a change in the table designer that rebuilds the table, such as
  a new column type, dropped the triggers of the table. They are made
  again in the same transaction. Such a change of a table that a view
  reads failed.
- PostgreSQL: dropping a function or procedure that has versions with
  other arguments failed; Drop removes every version.
- PostgreSQL: a foreign key to a table in another schema showed no
  columns of that table in the table designer, and the list offered only
  the tables of the own schema.
- PostgreSQL: dropping a materialized view from the tree failed.

## [0.3.0] - 2026-12-10

SondaSQL works with PostgreSQL and SQLite next to MariaDB and MySQL,
imports sessions from HeidiSQL and can open the tabs of a session again.
It is tested against MariaDB 10.6, 10.11, 11.4 and 11.8, MySQL 8.0, 8.4
and 9, and PostgreSQL 13 to 19, also with PostGIS, pgvector and
TimescaleDB.

### Added

- **PostgreSQL**: the tree shows the databases of the server, their
  schemas and the objects in them, from one session. Data, structure, the
  table designer (changes run as `ALTER TABLE` in one transaction),
  editors for views (also materialized), functions, procedures and
  triggers, roles and their privileges in the user manager, processes,
  settings, maintenance (`ANALYZE`, `VACUUM`, `REINDEX`), searching,
  dumps and imports, CSV import and cancelling a running statement.
- **SQLite**: a session opens a database file, or makes a new one;
  SQLite is built into SondaSQL. Attached databases show next to `main`.
  The table designer changes tables in place where SQLite can and
  rebuilds them otherwise, keeping their rows; views and triggers have
  their editors, and maintenance runs `ANALYZE`, `integrity_check`,
  `VACUUM` and `REINDEX`.
- **Import sessions from HeidiSQL** in the session manager: from the
  registry or a portable copy's `portable_settings.txt`, with folders,
  TLS and SSH tunnel, and optionally the passwords, which go to the system
  password store.
- The SQL editor colors, splits and formats the SQL of each database:
  `$$` bodies of PostgreSQL, `BEGIN … END` of SQLite triggers.

- **Open tabs again** in the settings, off by default: a session opens the
  tabs it had the last time, not only its query editors, in the same order
  and with the same tab active. Each session keeps its own tabs.

## [0.2.7] - 2026-12-09

SondaSQL connects through SSH tunnels and imports CSV files into tables.

### Added

- **SSH tunnel** in the session manager: a session can reach its database
  through an SSH server, logging in with a password, a private key (with
  or without a passphrase) or an SSH agent (ssh-agent, the OpenSSH agent
  of Windows, Pageant). The SSH password or passphrase is kept in the
  system password store. The first connection shows the server's key
  fingerprint to trust; a server that later shows another key is refused.
- **Import CSV file…** on a table: a preview of the file with its
  encoding and separator found in it, a table column chosen for each
  column of the file, empty fields and `\N` as NULL, and rows whose key is
  already in the table stopping the import, skipped or replacing the old
  ones. Rows go in as `INSERT` statements of many rows each over a
  connection of their own, with progress and cancel.

## [0.2.6] - 2026-12-08

SondaSQL opens long and binary values in a window, exports to JSON and
Markdown, edits events and groups sessions in folders.

### Added

- **View value…** (or **Shift+Enter**) on a cell opens it in a window: long
  text whole, JSON formatted and checked (Format, Compact), binary values
  in hex with their size. The value can be saved to a file; in the Data tab
  it can be edited, set to NULL or loaded from a file.
- Export to **JSON** (an array with one object per row) and to a
  **Markdown** table, as a file or to the clipboard, next to CSV and SQL.
- **Events** of MariaDB and MySQL in the tree, with **New > Event** on a
  database and an editor for the schedule, status, completion, comment
  and statement; saving runs `ALTER EVENT`, also to rename. Database
  exports with routines write the events too.
- **Folders** in the session manager: a session's folder, such as
  Production, groups it in the list, and folders open and close.

### Fixed

- The Foreign keys section of the table designer left the window black and
  SondaSQL had to be started again.
- An error in one tab no longer empties the whole window: the tab shows the
  error and can be tried again.

## [0.2.5] - 2026-12-06

SondaSQL designs tables, edits views, procedures, functions and triggers,
manages users and privileges, maintains and searches tables and keeps
favorite queries; sessions can be colored or read-only, a cell filters
the Data tab, and Ctrl+E explains a statement.

### Added

- **Filter from a cell** in the Data tab: the right-click menu shows the
  rows with the same value, or with any other value (NULL included), and
  adds the condition to the `WHERE` filter.
- **Explain** (or **Ctrl+E**) in the query tab runs `EXPLAIN` for the
  statement under the cursor and shows the plan as a result.
- A session can have a **color**, shown next to its name in the session
  manager, the tree and the status bar, for example red for production.
- A session can be **read-only**: only statements that read run (`SELECT`,
  `SHOW`, `EXPLAIN`, `DESCRIBE`, `USE`, `SET` of session variables);
  editing in the Data tab, the operations of the tree and imports are off,
  and the server runs the session with `SET SESSION TRANSACTION READ ONLY`,
  so it refuses writes that slip past.
- **Variables and status** in the right-click menu of a server: the global
  variables or status counters of the server, with a filter on names and
  values.
- **Table designer** in the Structure tab of a table, and **New table…** in
  the right-click menu of a database: columns with name, type, length or
  values, unsigned, NULL, auto increment, default (none, NULL, a value or
  an expression such as `CURRENT_TIMESTAMP`), collation and comment, added,
  removed and moved up or down; indexes (primary key, unique, index,
  fulltext, spatial) with their columns in order and descending ones; foreign
  keys with the referenced table and columns and what happens on delete and
  update; engine, collation and comment of the table. Renaming a column
  renames it in its indexes and keys. Saving shows the `ALTER TABLE` (or
  `CREATE TABLE`) statements first; only what changed is written, and
  generated columns, `CHECK` constraints and partitions stay as they are.
  The SQL section shows the statements to save and the table's `CREATE`
  statement.
- **Editors for views, procedures, functions and triggers** in their
  Structure tab, and **New > View, Procedure, Function, Trigger** in the
  right-click menu of a database (a trigger also from a table): the
  definer, SQL security, algorithm and check option of a view, the
  parameters, return type, data access and comment of a routine, the time,
  event and table of a trigger in fields, and the body in an SQL editor.
  Saving shows the statements first: a view is replaced in place; a
  routine or trigger is dropped and made again, and if that fails the old
  version is made again.
- **Triggers** in the tree, under the routines of a database, with
  **Drop** in their right-click menu, as for procedures and functions.
  Database exports with routines write the triggers too.
- **Rename…** and **Duplicate…** in the right-click menu of a table: the
  copy gets the columns, indexes and options of the table, with or without
  its rows.
- **Maintenance…** for tables: analyze, check, optimize or repair the chosen
  tables of a database with an option such as `QUICK` or `EXTENDED`, and
  see the server's answer for each table.
- **Find text…** in the right-click menu of a database: the text is looked
  for in the text columns (or all columns) of every table, as contained,
  equal, at the start or as a regular expression. Each table is counted
  with one query, with progress and stop; a click on a table opens its
  matching rows in the Data tab.
- **Users and privileges** in the right-click menu of a server: the
  accounts of the server; add, rename and drop them, change their
  password, and grant or revoke privileges on the server, a database or a
  table with check boxes, with the grant option. Saving shows the
  statements first, with the password as stars; grants the manager does
  not edit (column privileges, roles, routines) stay as they are.
- **Favorite queries**: the star in a query tab saves the selection, or the
  whole editor, under a name; **File > Favorite queries…** lists them to
  search, rename, delete and add to the editor.

## [0.2.4] - 2026-12-05

SondaSQL drops, empties and makes databases and tables from the tree, writes
ready queries, lists and kills the processes of the server and formats SQL;
the import reads gzip dumps and raw binary data, and recent SQL files open
again from the File menu.

### Added

- The import reads dumps compressed with gzip (`dump.sql.gz`) and
  decompresses them while it runs.
- **File > Recent SQL files** lists the last 10 SQL files opened or saved;
  a click opens one again. A file that is gone is taken off the list.
- SQL files dropped on the window open in query tabs.
- **Operations from the tree**: a right click makes a new database, drops
  a database, empties (`TRUNCATE`) or drops a table, or drops a view. The
  statement is shown first, and what deletes data runs only after its name
  is typed. The tree and the tabs follow.
- **New query** in the right-click menu of a table: a ready `SELECT` with
  its columns, `INSERT`, `UPDATE` or `DELETE` by the primary key opens in a
  query tab; a view offers `SELECT`.
- **Processes** in the right-click menu of a server: the connections of
  the server with what they run, read again every 5 seconds, idle ones
  hidden if wanted. **Kill query** stops the statement of the selected
  connection, **Kill connection** closes it, both after a question.
- **Ctrl+Shift+F** (or the wand in the query tab) formats the selection, or
  the whole editor: keywords in capitals, one clause per line, the select
  list one column per line, subqueries indented. Only whitespace and the
  case of keywords change.
- **Ctrl+Tab** and **Ctrl+Shift+Tab** go to the next and previous tab,
  **Ctrl+1** to **Ctrl+8** to a tab by its place and **Ctrl+9** to the last.

### Fixed

- Dumps written without `--hex-blob`, with binary data as raw bytes in
  their strings, can be imported; the bytes reach the server unchanged.
  Before, the import stopped with "not UTF-8 text".

## [0.2.3] - 2026-12-05

SondaSQL imports SQL files and dumps, opens and saves SQL files in query
tabs and keeps the query tabs of a session for its next connect.

### Added

- **SQL files** in query tabs: **Ctrl+Shift+O** (File > Open SQL file…,
  or the folder button of the tab) opens a script, **Ctrl+S** saves it and
  **Ctrl+Shift+S** saves it to another file. The tab is named after the
  file and shows a dot while there are unsaved changes; closing it then
  asks first. Line ends and a byte order mark stay as the file had them.
- Query tabs are kept: their text, file and database open again the next
  time the session connects, also after quitting or disconnecting with
  unsaved changes. They are kept in `editors.toml` in the data folder.
- **Import of SQL files** (File > Import SQL file…, or the right-click menu
  of a server or database): a script or dump, from SondaSQL, `mysqldump`
  or another client, runs statement by statement in the chosen database
  over a connection of its own, with progress and cancel. The file is read
  in chunks, so dumps larger than the memory work too. The import stops at
  the first error and names its line and statement, or goes on and lists
  the failed statements. Binary data in the file must be written as hex.

### Changed

- The properties of the Windows executable describe SondaSQL and name its
  original file, `sondasql.exe`.

## [0.2.2] - 2026-12-04

SondaSQL tells when a newer release is out, completes columns after a table
alias and edits binary values as hex; a cancelled query is no longer shown
as an error.

### Added

- **Update notice**: "New version" in the status bar opens the page of the
  newest release. SondaSQL asks the public GitHub API once on start and
  once a day while it stays open; **Check for updates** in the settings
  switches it off.
- After `alias.` the query editor suggests the columns of the table the
  statement gives that alias, as in `FROM customers c` or
  `JOIN orders AS o`.
- Binary values (`BINARY`, `VARBINARY`, `BLOB`, `BIT`) can be edited in the
  Data tab as hex, for example `0x0AFF`. Before, they could only be set to
  NULL.

### Fixed

- A cancelled query is no longer shown as an error in line 1 with the
  server's "Query execution was interrupted"; the status bar and the
  Messages tab say it was cancelled.

## [0.2.1] - 2026-12-03

### Added

- `sondasql.log` in the data folder keeps the warnings of the last run, for
  bug reports, as the Windows build has no console.

### Fixed

- A connection no longer stays busy for good when the server does not
  answer. Reading databases, tables, structure and names ends with an error
  after 30 seconds, and a statement that goes on 5 seconds after **Cancel**
  is given up; the connection is then opened again, and the requests that
  waited behind it run.

## [0.2.0] - 2026-12-03

A new, modern user interface built with Tauri 2 replaces the egui window.
Everything SondaSQL could do before is still there.

### Added

- **Tabs** for tables, servers, databases and queries. A click in the tree
  shows a node in a preview tab that the next click replaces; a double
  click keeps it. **Ctrl+W** closes a tab.
- **Several query editors**: **Ctrl+T** opens another one for the current
  connection, and each tab chooses the database its statements run in.
  The editor (CodeMirror) marks the line of an error until the text
  changes, and **Tab** takes a suggested name like **Enter**.
- A side panel that can be resized and hidden (**Ctrl+B**).
- Closing a tab or disconnecting with unsaved changes in the Data tab asks
  first, as quitting already did.
- The status bar shows the rows and the time of the active tab.
- Rows are selected with a click, Shift+click or Ctrl+click on any cell,
  not only on the row numbers.
- A right click on a session in the session manager offers Open, Duplicate
  and Delete.
- **Ctrl+F** searches and replaces in the query editor.
- After `CREATE`, `ALTER`, `DROP` or `RENAME` in a query tab, the tree shows
  the changed tables without F5.
- **Export of a database** from the right-click menu of the tree: the
  chosen tables and views, with procedures and functions, as an SQL
  script with the structure, the data or both, optionally with
  `DROP ... IF EXISTS` and `CREATE DATABASE`. A right click on a table or
  view exports all its rows, not only the page shown, as SQL or CSV. The
  export runs in the background with progress and can be cancelled; no
  half-written file is left behind.

### Changed

- The user interface runs in the system web view: WebView2 on Windows,
  WKWebView on macOS and WebKitGTK 4.1 on Linux, which must be installed
  there. The executable is smaller (about 7 MB).
- macOS gets one universal app for Apple Silicon and Intel, as a disk image
  (`sondasql-vX.Y.Z-macos-universal.dmg`) and as an archive of the app,
  instead of two archives with a bare binary.
- The theme follows the system theme until another one is chosen in the
  settings.
- The window size and position are kept in `window.toml` instead of
  `window.ron`, so the window opens with its default size once after the
  update.
- The Polish question before saving edits no longer uses a wrong plural.

### Removed

- The egui window. Settings, sessions, saved passwords and the query
  history stay where they were and are used by the new window.

## [0.1.0] - 2026-12-01

### Added

- **Name completion** in the Query tab: **Ctrl+Space** lists the tables,
  columns and keywords that start with the word under the cursor, and a
  dot after a table name lists its columns. **Up**, **Down**, **Enter** or
  **Tab** and **Esc** work the list; names that need it are put in
  backticks. The names load in the background for the database the editor
  runs in and again after `CREATE`, `ALTER`, `DROP` or `RENAME` and F5.
- **Query history** (View > Query history, **Ctrl+H**, or **History…** in
  the Query tab): every statement run, with session, database and age,
  newest first, with a filter. A click adds the statement to the end of
  the editor. The last 500 are kept in `history.toml` in the data folder.
- Shortcuts **Ctrl+O** (session manager) and **Ctrl+T** (Query tab of the
  current connection); the menus show them.
- Quitting with unsaved changes in the Data tab asks first.
- Connections are closed properly when SondaSQL quits, so the server does
  not log them as aborted.
- **Export…** in the Data tab (the rows of the shown page) and next to a
  query result: **CSV** with comma, semicolon or tab, column names in the
  first line, NULL as an empty field or the word NULL, and optionally a
  byte order mark so Excel reads accented letters; or **SQL INSERT**
  statements with a table name of your choice, optionally with the
  database, and a chosen number of rows per statement. **Save to file…**
  or **Copy to clipboard**; the choices stay for the next export.
- **Editing in the Data tab** for tables with a primary key: double-click a
  cell (or press **F2** or **Enter**) to type a new value; the context
  menu sets `NULL` or `DEFAULT`, undoes a change and deletes or keeps
  rows. **Add row** adds a row whose columns keep their defaults until
  edited. Changed cells, new and deleted rows are colored.
- **Save** shows the generated `DELETE`, `UPDATE` and `INSERT` statements
  first and runs them in one transaction. Each must change exactly one row
  (`LIMIT 1` included), otherwise everything is rolled back and the
  statement and reason are shown. Texts with a backslash or control
  characters are written in hex, so they arrive unchanged in every SQL
  mode.
- Tables without a primary key and views stay read-only and say why.
  Paging, sorting, filtering and F5 wait while changes are unsaved, and
  leaving the table asks to discard them or stay.
- **Structure tab** for tables, views, procedures and functions:
  **Columns** with type, null, default, extra, collation and comment;
  **Indexes** with kind (primary key, unique, index, fulltext), columns
  (with prefix lengths such as `note(20)`) and method; **Foreign keys**
  with their columns, the referenced table and columns, and the update and
  delete rules; and the `CREATE` statement, highlighted, with **Copy**.
  Views show columns and statement, routines their statement. **F5**
  reloads it.
- **Query tab** for every server, database and table, with one editor per
  connection: SQL highlighting (keywords, strings, numbers, comments, names
  in backticks, variables) and line numbers.
- **F9** runs every statement, **Ctrl+Enter** the statement under the
  cursor and **Ctrl+F9** the selection. Statements are split at `;` but not
  inside strings, names or comments, and `DELIMITER` works as in the
  `mysql` client. They run one after another in the database selected in
  the tree; the first error stops the run and names its line in the editor.
- Every result with rows gets its own tab with the row count; **Messages**
  lists each statement with its rows, affected rows, last insert id,
  warnings and time. One result keeps at most 100000 rows.
- **Cancel** (or **Esc**) stops the running statement with `KILL QUERY`
  from a second connection and skips the rest.
- **Data tab** for tables and views: the rows page by page (1000 by
  default; **Rows per page** in the settings), with **First**,
  **Previous** and **Next**, the shown rows and the time the server took.
  Only the visible rows of the grid are drawn, so large pages stay smooth.
- Click a column header to sort: ascending, descending, then unsorted. The
  **WHERE** field filters with any condition the server understands
  (Enter or **Apply**); errors are shown above the grid.
- `NULL` is shown in grey italics, numbers are right-aligned, binary data
  as `0x…` hex, and long texts are cut in the grid but copied in full.
- Copy a cell, a row, the selected rows or all rows with column names
  (context menu or **Ctrl+C**). Rows are selected by their number with
  click, **Shift+click** and **Ctrl+click** and copied as tab-separated
  values that paste into spreadsheets.
- Values keep their type: whole numbers (also unsigned `BIGINT`), floats,
  exact decimals, texts, bytes, dates and times as the server writes them
  (`0000-00-00` stays as it is).
- **Info** tab next to **Data** with the object's details.
- **Open** in the session manager (or a double click on a session) saves
  pending changes and connects. Several connections can be open at once;
  **File > Disconnect** or the context menu of a server closes one.
- **Object tree**: server → databases → tables, views, procedures and
  functions. Databases load after connecting, objects when a database is
  opened or selected. **F5** (View > Refresh, or the context menu) reloads
  the selected node.
- The right side shows the selected node: for a server its product and
  version, address, user, encryption and number of databases; for a
  database the number of tables, views, procedures and functions.
- The status bar shows the current connection and server version.
- **Session manager** (opens on start, or File > Session manager): saved
  connections with name, database type, host, port, user, password, default
  database and TLS, with or without checking the server certificate.
  **New**, **Duplicate** and **Delete** (after a confirmation); unsaved
  changes are marked and SondaSQL asks before leaving them.
- Passwords are kept in the system password store (Windows Credential
  Manager, macOS Keychain, Secret Service on Linux) under `SondaSQL`, never
  in `config.toml`. **Save password** can be switched off per session;
  deleting a session removes its password.
- **Test connection** connects with the values in the form, saved or not,
  and shows the server and its version ("MariaDB 11.4.4") or the error.
  Connecting gives up after 10 seconds.
- MariaDB and MySQL driver (`sondasql-mysql`) on `mysql_async` with TLS
  through rustls, so no OpenSSL is needed. MariaDB is told apart from MySQL
  by its version string.
- Main window with a menu (File, View, Help), a status bar with the
  connection state and the version, and an About window.
- **Settings** (File > Settings, Ctrl+,): language (English, Polish or the
  system language) and theme (dark, light or the system theme). Changes
  apply at once and are saved in `config.toml` in the data folder; the
  window size and position are kept in `window.ron`. `SONDASQL_HOME`
  selects another data folder.
- A `config.toml` that cannot be read is kept as `config.toml.bak`;
  SondaSQL then starts with the defaults and says so in the status bar.
- Cargo workspace with the crates `sondasql-core` (shared types and the
  driver interface), `sondasql-mysql` (MariaDB and MySQL) and `sondasql`
  (the desktop application).
- Application icon, embedded into the Windows executable, and a social
  preview image.
- CI on Windows, macOS and Linux: formatting, clippy, tests, and a
  cargo-deny check of licenses and security advisories. Commit messages
  are checked for the Conventional Commits format.
- Release builds for Windows x86_64, Linux x86_64 and macOS (x86_64,
  aarch64) with SHA-256 checksums and build provenance attestations.

[Unreleased]: https://github.com/Pascold/SondaSQL/compare/v0.6.0...HEAD
[0.6.0]: https://github.com/Pascold/SondaSQL/compare/v0.5.2...v0.6.0
[0.5.2]: https://github.com/Pascold/SondaSQL/compare/v0.5.1...v0.5.2
[0.5.1]: https://github.com/Pascold/SondaSQL/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/Pascold/SondaSQL/compare/v0.4.2...v0.5.0
[0.4.2]: https://github.com/Pascold/SondaSQL/compare/v0.4.1...v0.4.2
[0.4.1]: https://github.com/Pascold/SondaSQL/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/Pascold/SondaSQL/compare/v0.3.4...v0.4.0
[0.3.4]: https://github.com/Pascold/SondaSQL/compare/v0.3.3...v0.3.4
[0.3.3]: https://github.com/Pascold/SondaSQL/compare/v0.3.2...v0.3.3
[0.3.2]: https://github.com/Pascold/SondaSQL/compare/v0.3.1...v0.3.2
[0.3.1]: https://github.com/Pascold/SondaSQL/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/Pascold/SondaSQL/compare/v0.2.7...v0.3.0
[0.2.7]: https://github.com/Pascold/SondaSQL/compare/v0.2.6...v0.2.7
[0.2.6]: https://github.com/Pascold/SondaSQL/compare/v0.2.5...v0.2.6
[0.2.5]: https://github.com/Pascold/SondaSQL/compare/v0.2.4...v0.2.5
[0.2.4]: https://github.com/Pascold/SondaSQL/compare/v0.2.3...v0.2.4
[0.2.3]: https://github.com/Pascold/SondaSQL/compare/v0.2.2...v0.2.3
[0.2.2]: https://github.com/Pascold/SondaSQL/compare/v0.2.1...v0.2.2
[0.2.1]: https://github.com/Pascold/SondaSQL/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/Pascold/SondaSQL/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/Pascold/SondaSQL/releases/tag/v0.1.0
