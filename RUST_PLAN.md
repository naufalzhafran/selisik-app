# Selisik in native Rust: phased plan

Status: phases 1 to 7 done, 2026-12-25. In phase 8 the old code was removed on
the same day, before the trial period; what is left to do is at the end of its result.
Paths under `apps/`, `dev/` and `rust-prototype/` below are in git history, up to commit 784bb86.
CI has not run yet, because nothing is pushed.

## Goal

Replace the Electron app with one native Rust app that looks and works like the current one,
supporting PostgreSQL, MySQL, SQLite and Redis. No web view, Node or JavaScript.

## Scope

| Kept | Removed |
|---|---|
| PostgreSQL, MySQL (MariaDB through the same driver), SQLite, Redis | SQL Server, BigQuery, Bedrock, Redshift, CockroachDB, Greengage, TiDB, StarRocks |
| Password and SSL connections, Unix sockets | SSH tunnels, AWS and Azure login |
| Connection home, sidebar tree, Table and Query pages, status bar, quick search | Fields and menu items that only served removed features |
| Table data, structure, query editor, history, Redis shell | Third-party web plugins and the Manage Plugins dialog |
| Export, import, backup and restore | AI Shell (a web plugin) |
| Default, Dracula, GitHub and Solarized themes, light and dark | Custom CSS themes |
| ER diagram, rebuilt natively | |

The plugin and custom-theme rows follow from having no web view: both are HTML/CSS/JS today.

**What "same UI" means:** same layout, colors, spacing, icons, fonts, text, menus, shortcuts
and behavior. Text smoothing and native menus or file dialogs can differ slightly, because
Chromium no longer draws them.

**Since 2026-12-25 the look differs on purpose.** "Same UI" was the goal of the rewrite. The app now
follows DataGrip's conventions instead, with more room and fewer unlabeled buttons: a neutral
Default theme with a blue accent, Tables, Views and Routines folders in the tree, row
actions above the table, paging in the status bar, a filter row of its own, a tab per query result. The sidebar
lists tables without their columns.

There is no tab bar. A connection has two pages, Table and Query. The Table page shows the table that
is clicked in the tree, with Data and Columns as sub tabs, and indexes, relations, triggers and the
diagram of the table next to Columns. Builder, import, backup and the diagram of a whole database or
schema open on that page and go back to the table when they
are closed. The Query page lists the open queries at the left, above the history. Queries are not
saved by hand: their text is kept until they are closed, and can be reopened after that. Saved
queries, their folders, their edit history and importing `.sql` files are gone from the app. What was
saved stays in the database, and an open query that belonged to a saved one keeps its text.

The first
screen follows Termius: Connections, Pinned, Recent and the folders at the left, a search that also
opens a URL or file path, and connections as cards. Other features and shortcuts are unchanged.

## Technical choices

| Part | Choice | Reason |
|---|---|---|
| UI | `gpui-kit` 1.x (GPUI, Zed's toolkit) | Has a virtual data table, code editor, dock and tree, plus headless UI tests that open no windows |
| PostgreSQL | `tokio-postgres` | Streaming and query cancellation |
| MySQL | `mysql_async`, pinned commit | Async, streaming |
| SQLite | `rusqlite`, bundled SQLite | Used for user databases and Selisik's own data |
| Redis | `redis`, latest stable | 2.0 is still a release candidate |

GPUI itself is only at 0.3, so versions are pinned exactly and upgraded deliberately.
Its Apache-2.0 license is compatible with this project's GPL-3.0-or-later.

Layout, in this repository and beside the Electron app until the switch:

```text
crates/
  selisik-core/   models, settings, saved data, SQL generation, export and import
  selisik-db/     one driver trait, four drivers
  selisik-ui/     theme and reusable controls (grid, editor, tree, dialogs)
  selisik-app/    screens, menus, startup
```

The database and core crates never depend on the UI, so they can be tested alone.

## Phases

Each phase ends with something that can be checked. The Electron app keeps working until phase 8.

### Phase 1: Prove the risky parts

A throwaway prototype of the hardest screens, using fake data and the default theme.

- Data grid: 50,000 rows, cell editing, range selection, copy, column resize, colored types
- SQL editor: highlighting, completion, multiple cursors, Vim mode
- One screen matched closely to the current app
- Baseline: startup time, idle memory and package size, Electron against the prototype

**Done when:** the grid and editor are good enough, or each gap has a known fix.
**If not:** stop and choose another toolkit, before anything depends on this one.

#### Result: go, with GPUI

The prototype is in `rust-prototype/`. `./check.sh` runs its checks with simulated input and
offscreen rendering, so no window opens. Images go to `rust-prototype/screenshots/`.

| Part | Result |
| --- | --- |
| Grid | 50,000 rows, range selection, copy, cell editing, resize and type colors work |
| Editor | Highlighting, schema completion, multiple cursors and basic Vim work |
| Look | Table and query screens built from the current SCSS sizes and colors |

| Measured on the same Mac, release builds, real windows | Prototype | Electron |
| --- | --- | --- |
| Start to window on screen, repeat launches | 181 to 207 ms | 684 to 715 ms |
| Same, very first launch | 958 ms | 3,743 ms, includes creating its profile |
| Idle memory | 89 MB, 50,000 rows loaded | 552 MB, connection screen |
| Memory with the table open | 89 MB, all 50,000 rows | about 930 MB, one page of rows plus a query tab |
| App size | 38 MB binary | 830 MB app, unsigned local package |

Memory is macOS "footprint", summed over Electron's five processes. The prototype has no
drivers, settings or start-up work, so expect the real app to lose part of this lead.
Offscreen, the prototype draws a scroll frame in 2.7 ms and a key press in a 5,000-line
script in 5.8 ms; Electron was not measured for these.

**Look, compared at 1280x800 with the same data.** Title bar, tabs, 30px rows, 32px header,
status bar, gridlines, stripes and selection match. Still different, all plain styling:
sidebar rows are 25px at 14px text (prototype 23px at 12px), row numbers are larger and their
column 38px, icon buttons are round, the `WHERE` box is filled with muted monospace text, the
title bar is darker, text has slight letter spacing, and the cell selection has a corner handle.
Images: `electron-table.png` and `electron-query.png` beside the prototype's.
How the prototype feels to use by hand is still for a person to judge.

| Gap | Fix |
| --- | --- |
| No cell range selection in the table component | Built in the prototype's `grid.rs` |
| Bundled SQL grammar drops colors in unfinished SQL | Own lexer, `highlight.rs`; needs keywords per dialect |
| No Vim mode | Own engine, `vim.rs`, completed in phase 6 |
| Lexer rereads the whole script on each key | Fine at 5,000 lines; make it incremental if larger scripts lag |
| No code folding with the own lexer | Not needed: the Electron query editor has none either |
| Material Symbols ships only as woff2 | Done in phase 2: its two icons are SVGs now |
| Offscreen rendering is missing on Windows | Check the look on macOS and Linux; run logic tests on Windows |
| GPUI is young and its API moves | Pin exact versions and upgrade on purpose |

### Phase 2: Foundation

- Cargo workspace, CI for macOS, Windows and Linux, logging, error handling
- Selisik's own database, settings, keybindings and `user.config.ini`
- Importer for saved connections, folders, queries, history, pins and settings,
  including password decryption with the existing `.key`
- Colors, spacing, fonts and icons from the SCSS and four themes, as Rust theme data

The importer reads a copy of `app.db` and writes to a new location. The old file is never
changed, so going back to the Electron app stays possible.

**Done when:** a copy of a real `app.db` imports with nothing in scope missing.

#### Result

`crates/selisik-core` and `crates/selisik-ui`. The `db` and `app` crates come with phases 3 and 4.
Run the checks with `cargo test --workspace` and
`cargo clippy --workspace --all-targets -- -D warnings`; no window opens.

| Part | Result |
| --- | --- |
| Data folder | `Selisik`, also the Electron app's. Until 2026-12-25 it was `Selisik Native` |
| Import, real data | A copy of the development profile (`app-dev.db`) imported, contents equal. It is small: 1 connection, 1 query, 2 tabs, and no passwords, folders, history or pins |
| Import, invented data | Covers every table with the real schema, and passwords encrypted by the Electron app's own library |
| Themes | All 3,224 color values equaled what Chrome computes from the CSS. The Default theme was redrawn on 2026-12-25; the other three still match |
| Icons | Drawn in all eight theme variants; images go to `target/look/` |
| CI | `.github/workflows/rust.yml`, for macOS, Linux and Windows. Checked only on macOS, by hand |

Try the import, into a folder of your choice, with
`cargo run -p selisik-core --example import -- <old folder> <new folder>`.

Decided while building:

- Connections with an SSH tunnel, or AWS or Azure sign-in, are imported without it, with a note.
- History of removed connections stays. Their tabs, pins and column layouts are left out and counted.
- Import never merges: it only runs when there is no `selisik.db` yet.
- Sidebar widths and the last export folder of the export dialogs are not imported. The Electron
  app keeps them in browser storage, not in `app.db`.
- Shortcut labels on macOS show `⌃` for Control. The Electron app shows `⌘` there, which is wrong.
- `user.config.ini` and the Vim file are copied. Settings of removed features give a warning.
- The PIN is imported as its bcrypt hash; checking it comes with the PIN lock in phase 7.

### Phase 3: Database drivers

- One driver trait based on `IDbConnectionServer` in `apps/studio/src/lib/db/types.ts`
- Order: SQLite, PostgreSQL, MySQL, Redis
- Connect, list objects, run, stream and cancel queries, apply edits, alter tables
- The existing Vitest database specs, ported as the definition of correct behavior

**Done when:** ported tests pass against SQLite files and the Docker databases.

#### Result

`crates/selisik-db`. Start the servers with `crates/selisik-db/tests/databases.sh up`, then run
`cargo test -p selisik-db -- --include-ignored`. The suites take about ten seconds.

| Database | Tested with | Cases on each server, all passing |
| --- | --- | --- |
| SQLite | File and memory | 60 |
| PostgreSQL | 16.4, 9.4 and 9.3 | 76, and 8 in read-only mode |
| MySQL, MariaDB | 8, 5.7 and 5.1; latest MariaDB | 80, and 8 in read-only mode; one is skipped on 5.1 |
| Redis | Latest (8) and 5 | 14 and 13, one of them with 184 commands; read-only mode on 8 |

Connection errors, sockets and encryption have tests of their own. Checked only on macOS, by
hand; CI also runs the database tests, on Linux.

Different from the Electron app on purpose:

- Redis read-only mode asks the server which commands only read. The old list let through some
  that write, such as `MSET`, `RENAME`, `GETDEL` and `CONFIG SET`.
- Redis edits never overwrite another key when a key is added or renamed, keep the TTL of a
  changed value, and save text exactly as typed (`1.0` used to become `1`).
- Redis commands can be canceled, and the connection comes back after it was lost.
- Redis does not offer manual transactions, as the current screens already hide them.

Known limits:

- `mysql_async` is pinned to a commit after 0.37.1. That release cannot check a certificate
  without also comparing the host name, which the certificates MySQL makes do not have. Go back
  to a release once one contains the commit.
- On MySQL 5.1, procedures that return rows do not work, because the library does not ask
  such an old server for several results.
- Redis encryption checks the server's certificate unless that is turned off, as before. The
  others only check it when a certificate file is set.
- Left for phase 7: server statistics of MySQL, and what import and export need from the drivers.

### Phase 4: App shell and connections

- Window, title bar toolbar, menus, shortcuts, tabs, sidebars, status bar, dialogs, notifications
- Connection home with Pinned and Recent cards, folders, and the four connection forms
- Sidebar tree with tables, views, routines, pins and hidden items; quick search

**Done when:** all four databases can be connected to and browsed.

#### Result

`crates/selisik-app`, whose program is `selisik`. Every item above is there. The tests use the
app with real clicks and keys, offscreen, and save pictures in `target/look/app-*.png`:

| Test | Covers |
| --- | --- |
| `start` | Home, all forms, saving, folders, pins, dragging, import from a URL, a failed connection |
| `sqlite` | Tree, pins, hidden items, both pages, quick search, rename, duplicate, drop, starting again |
| `many` | 10,000 tables: about 4 ms for a frame and 0.1 s for a search, in a debug build |
| `postgres`, `mysql`, `mariadb`, `redis` | Test and connect, browse, add and change databases (not for Redis), reconnect |
| `lost-pg`, `lost-my` | The server goes away and comes back |

Those with servers are ignored by default, like the ones in `selisik-db`:
`cargo test -p selisik-app --test screens -- --include-ignored`. Names can be added to run only
some tests.

Not checked: a real window on any system, including native menus, file dialogs, dropping files
from other apps, and the window buttons of Linux and Windows.

Off or empty until later phases:

- Tabs open, save and come back, but only tables (since phase 5) and queries and shells (since
  phase 6) show their content.
- Off in the menus: Export Data and Export To File, Import Saved Connections, Appearance, and
  Keyboard Shortcuts.
- Reload Window is off too. It has no use without a web view, so phase 8 removed it.

Phase 7 filled in all of these but Reload Window.

### Phase 5: Table data

- Paging, sorting, `WHERE` box and filter builder, column filter
- Edit, add, clone and delete rows; review, apply or discard pending changes
- Cell editor dialog, JSON viewer sidebar, foreign key navigation, copy formats

**Done when:** the table tab matches the current one on all SQL databases and Redis.

#### Result

Every item above is there, in `crates/selisik-app`: `table.rs` (the tab, its toolbar and status
bar), `grid.rs` (the cells), `sheet.rs` (rows and pending changes), `filter.rs`, `copy.rs`,
`cell.rs` (values as text), `value_editor.rs` and `viewer.rs`.

More tests in `screens` use it offscreen and read the database afterwards:

| Test | Covers |
| --- | --- |
| `table` | Paging, counting, sorting, both filters, foreign keys, JSON viewer, editing, undo, new, cloned, deleted and pasted rows, refused changes, value editor, copies, hidden columns, no primary key, starting again |
| `postgres`, `mysql`, `mariadb` | Every important column type; exact decimals and large numbers; choices, JSON, NULL, new and deleted rows, an error of the server |
| `redis` | The `keys` table: search, and changing a value |
| `lost-pg`, `lost-my` | Unsaved changes stay when the connection is lost, and can be saved after |

Different from the Electron app:

- Refreshing and changing the page also ask before they discard changes, and so do disconnecting,
  switching the connection or database, and closing the window.
- Values are not rounded: decimals and large integers keep all of their digits.

Not checked: a real window, and Linux and Windows. The exports in the menu of the tab are off
until phase 7, and "View Structure" opens a tab without content until then.

### Phase 6: Query editor and Redis shell

- Run, run current, cancel, parameters, multiple results, transactions
- Completion from the schema, formatter and presets, find and replace, Vim mode
- History, restoring queries after restart (saved queries and edit history were removed on 2026-12-25)
- Redis shell tab

**Done when:** daily query work no longer needs the Electron app. First version worth using daily.

#### Result

Every item above is there, and works on PostgreSQL, MySQL, MariaDB, SQLite and Redis in the
offscreen tests. Whether it is good enough for daily work is for a person to judge: it was not
used in a real window yet.

| Part | Where |
| --- | --- |
| Splitting scripts, parameters, formatting | `crates/selisik-db`: `statement.rs`, `format.rs`, `words.rs` |
| History, presets, and the saved queries of before | `crates/selisik-core`: `query.rs` |
| Editor, colors, completion, Vim | `crates/selisik-app`: `editor.rs`, `highlight.rs`, `complete.rs`, `vim.rs` |
| Running, transactions, results | `query.rs`, `results.rs` |
| Formatter, sidebar, Redis shell | `formatter.rs`, `queries.rs`, `shell.rs` |

More tests in `screens`:

| Test | Covers |
| --- | --- |
| `query` | Completion, run all and run current, several results, sorting and searching them, errors, parameters, canceling, editing a result, formatter and presets, several queries, renaming, history, Vim, starting again |
| `postgres`, `mysql`, `mariadb` | Manual commit, rollback, transactions of a script, canceling inside one, new and dropped tables in the tree |
| `redis` | Commands, errors, earlier commands, changing the database, `clear` |
| `forgotten` | An open transaction warns, then is rolled back |

Different from the Electron app:

- An open transaction also counts as unsaved work: disconnecting and closing the window ask first.
- The formatter is Selisik's own. It has the same options, but can break some lines elsewhere.
- The preview of an earlier version shows changed lines, not changed words, and has no SQL colors.

Off until phase 7: running a query to a file, downloading results as files, and exporting a saved
query. Copying results works.

Not checked: a real window, Linux and Windows, and Vim habits beyond the tested keys.

### Phase 7: Structure and data tools

- Importing saved connections from a file, left from phase 4
- Columns, indexes, relations, triggers, partitions; table builder
- Export to CSV, JSON, JSON Lines and SQL; import; backup and restore
- Native ER diagram
- Remaining screens: Appearance, Keyboard Shortcuts, PIN lock, privacy mode

**Done when:** every "Kept" row above works.

#### Result

Every item above is there, and every "Kept" row works in the offscreen tests.

| Part | Where, in `crates/selisik-app` unless named |
| --- | --- |
| Structure tabs, table builder | `structure.rs`, `fields.rs`, `alter.rs`, `builder.rs` |
| Export of a table, a query or many tables | `export.rs`, `exporting.rs`, `batch.rs` |
| Import, backup and restore | `import.rs`, `importing.rs`, `backup.rs`, `saving.rs`, `tools.rs` |
| ER diagram, and saving it as a picture | `diagram.rs`, `layout.rs`, `picture.rs` |
| Appearance, shortcuts, PIN, saved connections | `appearance.rs`, `shortcuts.rs`, `lock.rs`, `import_connections.rs`; `pin.rs` and `connection_files.rs` in `selisik-core` |

More tests in `screens`:

| Test | Covers |
| --- | --- |
| `structure` | Switching between data and columns, changing columns, indexes and relations on SQLite, refused changes, copies, new tables |
| `exports`, `imports`, `backups` | Every file format, filters, many tables, a failed import, backup and restore of SQLite |
| `diagram` | Layout, dragging, zoom, hiding, one table, export as PNG |
| `dialogs`, `pin` | Themes, shortcut search, privacy banner, connection files; creating, asking, changing the PIN and disconnecting when idle |
| `pg-tools`, `my-tools`, `maria-tools` | Renaming a column, relations, diagram, export, import, backup and restore on servers. The dump programs run in the server's container, through `tests/in_container.sh` |

New, because the open-source code only had the menu items for them: importing files, backup and
restore. Their screens are Selisik's own design. Backup and restore use the programs of the
database (`pg_dump`, `pg_restore`, `psql`, `mysqldump`, `mysql` or those of MariaDB), which must be
installed; SQLite needs none. Redis has no export, import, backup, diagram or table builder.

Different from the Electron app:

- `disconnectOnLock` is not supported yet, and only gives a warning in the log.
- Idle means no input in Selisik. Work in other apps does not count.
- Sleep is noticed on waking up, so connections close then and not before.
- The PIN is asked when connecting, not for Test or an automatic reconnect.
- The diagram has its own layout, so tables can be placed elsewhere. Moved tables stay where they
  were put. Loading has no Cancel; closing the tab stops it.

Not checked: a real window, native file dialogs, Linux and Windows, dump programs installed on the
computer itself, and backup with encrypted connections.

### Phase 8: Compare, package, switch

- Screen-by-screen comparison with the Electron app, and fixes
- Installers, signing and updates for macOS, Windows and Linux
- Repeat the phase 1 measurements
- A period of using the Rust app as the main one, then removal of `apps/`, pnpm and Node

**Done when:** the Rust app has replaced the Electron app for daily use. Removing the old code
needs separate approval; it stays available in git history.

#### Result so far

The comparison, packages and measurements are done. The trial period and the switch are not.

| Part | State |
| --- | --- |
| Comparison | Home, forms, tree, tabs, table, structure, query, results, history, quick search and export measured against the Electron app at 1200x800, light theme, and corrected |
| Added while comparing | Drag to fill cells, download as Excel, counting rows on the structure tab, opening files and links, demo database |
| First start | Copies the Electron app's saved data if there is any, else adds the demo database. The old files are only read |
| macOS | `.app` and `.dmg` built, signed without a certificate, and used in a real window |
| Linux | `.deb` and `.AppImage` built for arm64 on Ubuntu 24.04, and started on a virtual display |
| Windows | The code passes `cargo check` for `x86_64-pc-windows-gnu`. No installer built, never started |
| Release workflow | `.github/workflows/release.yml` drafts a release for a tag. Never run |

Build the packages as described in `crates/selisik-app/Packager.toml`.

| Measured on the same Mac, packaged apps, real windows | Rust app | Electron |
| --- | --- | --- |
| Start to window on screen, five repeat launches | 193 to 207 ms | 696 to 731 ms |
| First launch of a new build, with a new profile | 759 ms | 1,115 ms with a new profile, but not a new build |
| Idle memory, connection screen | 90 MB | 553 MB |
| Memory with a table of 50,000 rows open, one page loaded | 85 MB | 607 MB |
| App size | 40 MB, 19 MB as `.dmg` | 826 MB |

Memory is macOS "footprint", summed over Electron's five processes.

Decisions:

- **Name.** The package is called Selisik, with the identifier and data folder of the Electron app,
  so it replaces that app on macOS. On Windows and Linux, remove the old app first, because its
  installers work differently. The Electron app's own files in the folder are read once and never
  changed. During phase 8 it was called Selisik Native. That name was never released, so nothing
  moves data from the `Selisik Native` folder.
- **Signing.** Certificates are needed for apps that open without a warning on other computers. The
  workflow signs and notarizes when the secrets listed in it exist. There are none yet.
- **Updates.** Like the Electron app, it does not update itself or look for updates. A newer
  package replaces the older one, and the version on the home screen links to the releases.
- **Reload Window** is gone.

Different from the Electron app on purpose:

- No button to visualize results, which belonged to a removed plugin.
- The structure tab of a SQLite table has no size, because the Electron app shows a wrong one.
- The placeholder text of fields has a little more contrast.

Known limits:

- Redis: right after thousands of keys were added, a key can appear on two pages of the key list
  and another on none, until the server has reorganized its keys. That takes about a second.
- A public release should include the license texts of the Rust libraries. Not done yet.

Removed on 2026-12-25, with approval: `apps/`, `bin/`, `dev/`, `rust-prototype/`, pnpm, Node and
their configuration.

Still to do:

- Use the app as the main one for a while
- Build and start the Windows installers, and sign all packages

## Order

Phases 1 and 2 come first. Phase 3 can run alongside phase 4, because the screens can use fake
data until the drivers are ready. Phases 5, 6 and 7 need both. Phase 8 is last.

## Checking the work

- `cargo test`, `cargo clippy` and headless UI tests with screenshots; none open a window.
- Reference screenshots of the current app and final hands-on checks do need windows, so they
  happen only at an agreed time.

## Main risks

| Risk | Response |
|---|---|
| The grid or editor lacks something, especially Vim mode | Tested in phase 1, before the real work |
| GPUI changes between versions | Exact versions; all shared controls live in `selisik-ui` |
| Small database behaviors get lost | Existing database specs are ported before screens rely on them |
| Saved passwords fail to import | Tested on a copy in phase 2; the original is untouched |
| Two apps to maintain | Electron gets only important fixes once phase 2 starts |
