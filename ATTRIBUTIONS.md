# Attributions

SondaSQL is licensed under MIT OR Apache-2.0. This file lists the
third-party assets and copied code in the app and their terms. The app
shows this file under **Help > About SondaSQL > Third-party licenses**,
next to the licenses of every Rust crate and npm package it is built from,
which `scripts/licenses.mjs` collects on each build. Each release has the
same list as a text file, `sondasql-vX.Y.Z-third-party-licenses.txt`; the
Linux archive and the macOS app have it inside.

## Database icons

The database type icons next to sessions and connections come from
[Devicon](https://devicon.dev/) ([github.com/devicons/devicon](https://github.com/devicons/devicon)),
released under the MIT License, Copyright (c) 2015 konpa.

| Database   | File                                              |
|------------|---------------------------------------------------|
| MariaDB    | `ui/src/assets/devicon/mariadb-original.svg`      |
| MySQL      | `ui/src/assets/devicon/mysql-original.svg`        |
| PostgreSQL | `ui/src/assets/devicon/postgresql-plain.svg`      |
| SQL Server | `ui/src/assets/devicon/microsoftsqlserver-plain.svg` |
| SQLite     | `ui/src/assets/devicon/sqlite-plain.svg`          |

The files are kept as they are in Devicon. The app draws them in one color,
the color of the text, so they follow the light and dark theme. The license
is also in [`ui/src/assets/devicon/LICENSE`](ui/src/assets/devicon/LICENSE).

The license covers the icon artwork only. The logos themselves remain the
trademarks of their respective owners, and are used here solely to identify
the database each connection points to. Their use does not imply any
affiliation with or endorsement by the owners.

- MySQL is a registered trademark of Oracle and/or its affiliates.
- MariaDB is a registered trademark of MariaDB plc.
- Postgres, PostgreSQL and the Slonik Logo are trademarks or registered
  trademarks of the PostgreSQL Community Association of Canada.
- Microsoft and SQL Server are trademarks of the Microsoft group of
  companies.
- The SQLite name and logo belong to their owners.

HeidiSQL is a separate project. SondaSQL imports its sessions and is not
affiliated with or endorsed by it.

### Devicon license

```text
The MIT License (MIT)

Copyright (c) 2015 konpa

Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software is furnished to do so,
subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS
FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
```

## User interface components

The files in `ui/src/components/ui` come from
[shadcn/ui](https://ui.shadcn.com/) ([github.com/shadcn-ui/ui](https://github.com/shadcn-ui/ui)),
released under the MIT License, and are changed in places.

### shadcn/ui license

```text
MIT License

Copyright (c) 2023 shadcn

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## SQLite

SQLite is built into the app. Its authors have dedicated it to the
[public domain](https://www.sqlite.org/copyright.html).

## Mozilla Public License 2.0

Some Rust crates in the list are under the Mozilla Public License 2.0.
SondaSQL uses them unchanged. The list links to the source code of the very
version of each.
