# Contributing to SondaSQL

Thanks for taking the time to contribute! Bug reports, ideas and pull
requests are all welcome. By participating you agree to follow the
[Code of Conduct](CODE_OF_CONDUCT.md).

## Reporting bugs and requesting features

- Search the [existing issues](https://github.com/Pascold/SondaSQL/issues) first.
- Use the issue templates. For bugs, include your OS, the SondaSQL version,
  the database and its version (`SELECT VERSION();`) and the steps that lead
  to the problem.
- Security problems go through a private report instead, see
  [SECURITY.md](SECURITY.md).

## Development setup

You need a stable Rust toolchain (see `rust-version` in `Cargo.toml`).

On Linux, install the libraries eframe needs to build:

```sh
sudo apt-get install libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev
```

Then:

```sh
cargo run
```

Set `SONDASQL_HOME` to a scratch folder to keep your real configuration out
of the way while developing:

```sh
SONDASQL_HOME=/tmp/sondasql-dev cargo run
```

`RUST_LOG=sondasql=debug` shows more log output in the terminal.

### The new user interface (Tauri)

A new user interface built with [Tauri 2](https://tauri.app) is in progress
and will replace the egui one. Its Rust side is `src-tauri/`, a thin layer
of commands over `sondasql-core`; the web view is in `ui/` (React,
TypeScript, Tailwind CSS). It needs Node.js 20 or newer and, on Linux, the
WebKitGTK libraries:

```sh
sudo apt-get install libwebkit2gtk-4.1-dev librsvg2-dev
```

Then:

```sh
npm ci
npm run tauri dev                  # window with live reload of the web view
npm run tauri build -- --no-bundle # target/release/sondasql-tauri(.exe)
```

The Tauri crate embeds the built web view, so `cargo clippy --workspace`
and `cargo test --workspace` need `npm run build` first. Plain
`cargo build`, `cargo run` and `cargo test` cover the other crates and need
no Node.js. Texts of the web view come from `assets/i18n/*.toml` like the
ones of the egui window; a test checks that every key used in `ui/src`
exists.

### Test databases

The integration tests and manual testing use databases started by
[DBDock](https://github.com/Pascold/DBDock). Start its **MariaDB** (port
3306) and **MySQL** (port 3307) databases with the default settings
(database `testdb`, user `tester`, password `tester123`), then:

```sh
cargo test                                   # unit tests, no database needed
cargo test -p sondasql-mysql -- --ignored    # integration tests against DBDock
```

The integration tests read the ports and credentials from DBDock's
`config.toml` (set `DBDOCK_HOME` if DBDock uses another folder).
`cargo test -p sondasql -- --ignored` also writes, reads and removes one
test entry in your system password store.

> Never point the tests or a development build at a production server.

## Before you open a pull request

Every commit must pass the same checks as CI:

```sh
npm ci && npm run build   # the Tauri crate embeds the web view
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
```

CI also runs `cargo deny check` (licenses, advisories, duplicate crates).
To run it locally: `cargo install cargo-deny`, then `cargo deny check`.

## Guidelines

- **Commits** follow [Conventional Commits](https://www.conventionalcommits.org/)
  in English: `type(scope): subject`, imperative mood, lower case, no final
  period, at most 72 characters. Types: `feat`, `fix`, `refactor`, `test`,
  `docs`, `ci`, `build`, `chore`, `style`, `perf`. Explain the *why* in the
  body when it is not obvious, wrapped at 72 characters. One logical change
  per commit. A CI check rejects other formats and commits with
  co-author trailers. Examples:

  ```text
  feat(query): run the statement under the cursor with ctrl+enter
  fix(mysql): read unsigned bigint columns without overflow
  docs: describe the data folder
  ```

- **No `unwrap()`** in production code except where failure is impossible;
  show errors to the user instead.
- **The UI never blocks on the database.** The UI sends commands to the
  database runtime over a channel and reacts to the events that come back.
- **The UI only knows `sondasql-core`.** Database specific code lives in its
  driver crate (`sondasql-mysql`, ...).
- **Texts are translated.** Every visible string exists in English and
  Polish.
- Update `CHANGELOG.md` under *Unreleased* for user-visible changes.

## Updating the icon and the social preview

`assets/icon/sondasql.svg` and `docs/social-preview.svg` are the sources.
After changing them, render the PNG and ICO files with
`scripts/render-assets.sh` (requires `cargo install resvg`) and commit the
results.

## Releasing (maintainers)

1. Move the *Unreleased* entries in `CHANGELOG.md` to a new version section
   and bump `version` in `[workspace.package]` of `Cargo.toml`.
2. Commit, then tag and push: `git tag vX.Y.Z && git push origin vX.Y.Z`.
3. The `release` workflow builds all platforms, attaches SHA-256 checksums
   and publishes the GitHub release with the changelog section as notes.

## License

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in SondaSQL by you, as defined in the Apache-2.0
license, shall be dual licensed as in [README.md](README.md#license),
without any additional terms or conditions.
