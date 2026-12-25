# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

Selisik is a native SQL editor and database manager for macOS, Windows and Linux, written in Rust with GPUI. It supports PostgreSQL, MySQL, MariaDB, SQLite and Redis. It replaced an Electron app based on the GPLv3 Community Edition of Beekeeper Studio, and is entirely open source: no paid features, license checks or cloud services.

**Never copy code from Beekeeper Studio's `src-commercial` directory** (commercially licensed). Work only from GPL code.

`RUST_PLAN.md` records the scope, decisions, known limits and what is left to do. The Electron app is no longer in the tree; read it from git history with `git show 784bb86:apps/studio/<path>`.

## Structure

- **`crates/selisik-core`** - settings, saved data, encryption, and the importer for the Electron app's data. Never depends on the UI
- **`crates/selisik-db`** - one `Driver` trait and four drivers (PostgreSQL, MySQL and MariaDB, SQLite, Redis)
- **`crates/selisik-ui`** - themes, sizes, icons and shared controls
- **`crates/selisik-app`** - the app: windows, screens and menus. The program is called `selisik`

## Checks

None of these open a window:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

- Tests that need a server are ignored by default. Run `crates/selisik-db/tests/databases.sh up` (needs Docker), then `cargo test -p selisik-db -- --include-ignored` and `cargo test -p selisik-app --test screens -- --include-ignored`, then `databases.sh down`.
- The `screens` test clicks through the app offscreen and saves pictures in `target/look/`.
- Don't run the `selisik` program itself without asking, because it opens a window and interrupts the user's work. When a change was not checked in the running app, say so. Set `SELISIK_DATA_DIR` to a temporary folder to keep a run away from real data.

## Packages

`crates/selisik-app/Packager.toml` says how to build them; `.github/workflows/release.yml` builds them for a tag and drafts a release.

## UI Copy Style

User-facing strings (button labels, tooltips, alerts, helper text, form hints) should be written as **neutral statements**, not first-person plural narration.

- Don't use "we", "we'll", "we found", "we couldn't", "we didn't". Don't address the app as if it's a person reporting back.
- Prefer terse statements about state or behaviour: `Resolved /path/to/key`, `No results`.
- Don't anthropomorphise: `The server will be queried` is fine, `we'll ask the server` is not.
- This applies to copy, not to code comments.

| Avoid                                      | Prefer                               |
| ------------------------------------------ | ------------------------------------ |
| "We couldn't find a file at /home/u/a.db"  | "No file at /home/u/a.db"            |
| "If blank, we use the default port"        | "If blank, uses the default port"    |
