# Selisik

**Open-source database client, made in Indonesia.**

Selisik is a free SQL editor and database manager for Mac, Windows and
Linux, licensed under the GPLv3.

> Selisik is based on the open source (GPLv3) Community Edition of
> [Beekeeper Studio](https://github.com/beekeeper-studio/beekeeper-studio).
> It is an independent project, **not** affiliated with or endorsed by
> Beekeeper Studio, Inc. "Beekeeper Studio" and its logos are trademarks of
> Beekeeper Studio, Inc. and are used here only to credit the original project.

## Supported databases

MySQL, MariaDB, TiDB, StarRocks, PostgreSQL, CockroachDB, Amazon Redshift,
Greengage, SQLite, SQL Server, Google BigQuery, Redis and Amazon Bedrock.

## How it differs from Beekeeper Studio

- **Open source only.** Selisik contains no code from Beekeeper Studio's
  commercially licensed `src-commercial` directory. The app's startup and
  connection core were rebuilt from the GPL versions of those files.
- **No paid tiers, license keys, trials or upgrade prompts.** Every feature in
  the app is available to everyone.
- **No connection to Beekeeper Studio's servers.** There are no cloud
  workspaces or account sign-in, no automatic updates, and plugin listings
  are read straight from GitHub.
- **Not included:** drivers for databases whose Beekeeper Studio support is
  commercial (Oracle, MongoDB, Cassandra, ScyllaDB, ClickHouse, DuckDB,
  DynamoDB, Firebird, LibSQL, SQL Anywhere, SurrealDB, Trino, Snowflake),
  importing data from files into tables, database backup and restore, and
  Azure AD SSO browser sign-in (Azure CLI and service principal sign-in
  still work).
- Its own app ID and data folder, so it can be installed next to Beekeeper
  Studio without the two sharing settings.

## Building and running it

We use [mise](https://mise.jdx.dev/) to manage tool versions.

```bash
git clone https://github.com/naufalzhafran/selisik-app.git
cd selisik-app/

mise install   # installs the right Node and pnpm versions
pnpm install   # installs dependencies

pnpm run bks:dev     # starts the app in development mode
pnpm run bks:build   # builds installers for your OS into apps/studio/dist_electron
```

All app code lives in `apps/studio`. Run the unit tests with
`pnpm run test:unit`.

There are no prebuilt downloads yet: build the app yourself with the steps
above.

## Contributing

Issues and pull requests are welcome. See [CONTRIBUTING.md](./CONTRIBUTING.md)
and our [code of conduct](./code_of_conduct.md). To report a security problem,
see [SECURITY.md](./SECURITY.md).

## License

Selisik is licensed under the **GNU General Public License v3 or later**.
See [LICENSE.md](./LICENSE.md).

- Original work: Copyright (C) 2020-present Beekeeper Studio, Inc.
- Modifications: Copyright (C) 2026-present Selisik contributors.

Third party assets bundled with the app, such as the database icons, are
credited in [ATTRIBUTIONS.md](./ATTRIBUTIONS.md).

## Thanks

Selisik is built on the work of the
[Beekeeper Studio](https://github.com/beekeeper-studio/beekeeper-studio) team
and contributors. Thank you!

Beekeeper Studio itself started as a fork of
[Sqlectron-core](https://github.com/sqlectron/sqlectron-core), the core
database libraries from the [Sqlectron project](https://github.com/sqlectron/sqlectron-gui).
Its original license is included here:

```
Copyright (c) 2015 The SQLECTRON Team

Permission is hereby granted, free of charge, to any person obtaining
a copy of this software and associated documentation files (the
'Software'), to deal in the Software without restriction, including
without limitation the rights to use, copy, modify, merge, publish,
distribute, sublicense, and/or sell copies of the Software, and to
permit persons to whom the Software is furnished to do so, subject to
the following conditions:

The above copyright notice and this permission notice shall be
included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED 'AS IS', WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT,
TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE
SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
```
