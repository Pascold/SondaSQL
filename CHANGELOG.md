# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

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

[Unreleased]: https://github.com/Pascold/SondaSQL/commits/main
