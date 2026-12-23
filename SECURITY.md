# Security Policy

## Supported versions

Only the [latest release](https://github.com/Pascold/SondaSQL/releases/latest)
receives fixes. Fixes come as a new release; older versions are not patched.

## Scope

SondaSQL connects to database servers with the credentials you enter.
Problems that are in scope include, for example: a password written to a
file or a log instead of the system password store, a TLS connection that
does not verify what it should, SQL executed that you did not run or
confirm, or data edits that change other rows than the ones shown.

Not considered a vulnerability: what a database user can do with its own
rights, and settings you choose yourself, such as turning TLS off.

## Reporting a vulnerability

Please **do not open a public issue**. Report it privately through
[GitHub private vulnerability reporting](https://github.com/Pascold/SondaSQL/security/advisories/new)
(**Report a vulnerability** in the **Security** tab).

Include the SondaSQL version, your operating system, the database and its
version, steps to reproduce and the impact you expect. You will get an
answer within a week; once a fix is available it is released and credited
in the changelog unless you prefer to stay anonymous.
