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

PostgreSQL, MySQL, MariaDB, SQLite and Redis.

## How it differs from Beekeeper Studio

- **A native app.** It is written in Rust with GPUI, instead of Electron. The
  earlier Electron version is in the git history.
- **Open source only.** Selisik contains no code from Beekeeper Studio's
  commercially licensed `src-commercial` directory.
- **No paid tiers, license keys, trials or upgrade prompts.** Every feature in
  the app is available to everyone.
- **No connection to Beekeeper Studio's servers.** There are no cloud
  workspaces, account sign-in or automatic updates.
- **Not included:** other databases, plugins, SSH tunnels, and AWS or Azure
  sign-in.
- Its own app ID and data folder, so it can be installed next to Beekeeper
  Studio without the two sharing settings.

## Building and running it

Install [Rust](https://rustup.rs/) 1.100 or newer.

```bash
git clone https://github.com/naufalzhafran/selisik-app.git
cd selisik-app/

cargo run --release -p selisik-app   # builds and starts the app
cargo test --workspace               # runs the tests, without opening a window
```

On Linux, install the libraries listed in
[rust.yml](./.github/workflows/rust.yml) first. To build installers, see
[Packager.toml](./crates/selisik-app/Packager.toml).

There are no prebuilt downloads yet: build the app yourself with the steps
above.

On its first start, the app copies the connections and queries saved by the
Electron version, if there are any. The old files are not changed.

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
