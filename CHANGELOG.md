# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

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
