# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

Selisik is a cross-platform SQL editor and database manager built with Electron, Vue.js 2, and TypeScript. It is based on the GPLv3 Community Edition of Beekeeper Studio, supports 13 databases, and is entirely open source: no paid features, license checks or cloud services.

**Never copy code from Beekeeper Studio's `src-commercial` directory** (commercially licensed). Work only from GPL code.

## Architecture

### Monorepo Structure
- **`apps/studio/`** - Main Electron application
- **`apps/ui-kit/`** - Reusable UI components library (`@beekeeperstudio/ui-kit`), a `workspace:*` dependency of studio
- **`crates/`** - The native Rust app that will replace the Electron app, built in phases (see `RUST_PLAN.md`):
  `selisik-core` (settings, saved data, importer; never depends on the UI), `selisik-db` (one `Driver` trait, four database drivers), `selisik-ui` (themes, sizes, icons, shared controls) and `selisik-app` (the app: windows, screens, menus).
  Check with `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`; none open a window.
  Tests that need a server are ignored: run `crates/selisik-db/tests/databases.sh up`, `cargo test -p selisik-db -- --include-ignored` and `cargo test -p selisik-app --test screens -- --include-ignored`, then `databases.sh down`.
  The `screens` test clicks through the app offscreen and saves pictures in `target/look/`. Don't run the `selisik` program itself without asking, because it opens a window.
  Packages: `crates/selisik-app/Packager.toml` says how to build them; `.github/workflows/release.yml` builds them for a tag

### Technology Stack
- **Frontend**: Vue.js 2.7, TypeScript, Vuex for state management
- **Desktop**: Electron 44.9.1
- **Build**: ESBuild (main process), Vite (renderer process)
- **Testing**: Vitest for unit and integration tests (specs live in `apps/studio/tests/vitest/`).
- **Styling**: SCSS with multiple themes

### Key Entry Points
All entrypoints are under `apps/studio/src/entrypoints`
- **Main Process**: `src/entrypoints/main.ts` (Electron main)
- **Renderer Process**: `src/entrypoints/renderer.ts` & `src/App.vue` (Vue application)
- **Preload Script**: `src/entrypoints/preload.ts`
- **Utility Process**: `src/entrypoints/utility.ts`
- Utility-process handlers are collected in `src/backend/handlers/index.ts`; database clients are created in `src/backend/lib/db/client.ts`

### Core Interfaces
- **ConnectionInterface** - Database connection screen
- **CoreInterface** - Main database interaction interface (when connected)

## Development Commands

**Package Manager**: This project uses pnpm (not npm or yarn). The pnpm version is pinned by `packageManager` in the root `package.json`; `mise.toml` pins Node and pnpm for local setup and CI.

- Run a script in one workspace with `pnpm -F <package-name> <script>` (e.g. `pnpm -F beekeeper-studio lint`), or `cd` into the workspace and run `pnpm <script>`.
- pnpm's `node_modules` is strict: a package can only import what its own `package.json` declares. If an import fails with "Cannot find module" after adding code, add the dependency to that workspace (`pnpm -F beekeeper-studio add <pkg>`) instead of relying on it being installed transitively.
- Workspace-wide settings live in `pnpm-workspace.yaml`: `overrides` (forced dependency versions) and `allowBuilds` (which packages may run install scripts). A new dependency with a native build or postinstall script must be added to `allowBuilds`.

### Root-level Commands (from project root)
```bash
# Development
pnpm bks:dev              # Start development server (builds ui-kit + starts electron)
pnpm electron:serve       # Alias for bks:dev

# Building
pnpm bks:build            # Build complete app (ui-kit + electron)
pnpm electron:build       # Alias for bks:build
pnpm lib:build            # Build UI kit library only
pnpm lib:dev              # Start UI kit in development/watch mode

# Testing
pnpm test:unit            # Unit tests (Vitest, tests/vitest/unit) + ui-kit tests
pnpm test:integration:setup # One-time: download the Oracle instant client (needed for oracle specs and full runs)
pnpm test:integration     # Integration tests
pnpm test:ci              # Non-DB integration tests (alias for vitest:ci)
pnpm test:codemirror      # CodeMirror-specific tests
pnpm vitest:integration   # Vitest integration tests (tests/vitest/integration)
pnpm vitest:ci            # Vitest integration tests minus docker-DB specs

# Linting
pnpm all:lint             # Lint all workspaces
```

### Studio App Commands (from apps/studio/)
```bash
# Development
pnpm electron:serve       # Build ui-kit, then start development with hot reload
pnpm dev:esbuild          # Watch main process (ESBuild)
pnpm dev:vite             # Watch renderer process (Vite)

# Building
pnpm build                # Build ui-kit (build:deps), then main and renderer processes
pnpm build:deps           # Build studio's workspace dependencies (ui-kit) only
pnpm build:esbuild        # Build main process only
pnpm build:vite           # Build renderer process only
pnpm electron:build       # Full production build with electron-builder

# Test Build (Agents - use this to test the build, also good for CI)
pnpm run electron:build --linux AppImage  # Create Linux AppImage for testing

# Testing
pnpm test:unit            # Unit tests
pnpm test:integration     # Integration tests
pnpm lint                 # ESLint
```

## Code Architecture

### Source Structure (apps/studio/src/)
```
components/          # Vue components organized by feature
├── common/         # Shared/reusable components
├── connection/     # Database connection forms
├── editor/         # Query editor components
├── export/         # Data export functionality
├── sidebar/        # Sidebar navigation components
└── ...

lib/                # Core business logic
├── db/            # Database clients and connection logic
├── editor/        # Text editor functionality (CodeMirror)
├── export/        # Data export functionality
└── ...

background/         # Electron main process code
common/            # Shared utilities and models
store/             # Vuex store modules
migration/         # Database migration scripts
assets/            # Styles, fonts, images
```

### Database Client Architecture
- Supports 13 database types through a unified client interface (the list is `SupportedConnectionTypeValues` in `src/lib/db/types.ts`, kept in sync with `src/backend/lib/db/client.ts`)
- Database-specific clients in `src/lib/db/`
- Connection pooling and SSH tunneling support
- TypeORM used for app's internal SQLite database

### License Model
- Everything is GPL-3.0-or-later. There are no paid features: the `licenses` store module is a stub that reports every feature as available.

### Plugin System
- Extensible architecture for third-party plugins
- Plugin manager with install/update capabilities
- Plugin code in `src/services/plugin/`

## Key Configuration Files

- **ESBuild**: `apps/studio/esbuild.mjs` (main process build)
- **Vite**: `apps/studio/vite.config.mjs` (renderer process build)
- **TypeScript**: `apps/studio/tsconfig.json`
- **Vitest**: `apps/studio/vitest.config.mjs` family + `vitest.shared.mjs` (runs everything under `apps/studio/tests/vitest/`)
- **Electron Builder**: `apps/studio/electron-builder-config.js`

## Running Tests

Always run tests from the appropriate directory:
- From root: `pnpm test:unit`, `pnpm test:integration`
- From apps/studio: `pnpm test:unit`, `pnpm test:integration`

Studio's tests resolve `@beekeeperstudio/ui-kit/vue/*` imports from ui-kit's built output, so run `pnpm lib:build` first if ui-kit hasn't been built.

Test files are organized in `apps/studio/tests/`:
- `vitest/unit/` - Unit tests
- `vitest/integration/` - Integration tests

## Development Workflow

1. **Setup**: `mise install` (or Node 24 + pnpm via nvm/corepack), then `pnpm install` from root
2. **Start development**: `pnpm bks:dev` (from root) or `pnpm electron:serve` (from apps/studio)
3. **Run tests**: `pnpm test:unit` before committing
4. **Build**: `pnpm bks:build` for production build

## Checking a Change (Agents)

There are no end-to-end tests. Check a change with lint, `pnpm test:unit`,
`pnpm vitest:ci` and `pnpm build`; none of these open a window. Don't launch the
app on the user's machine without asking first, because its windows interrupt
their work. When a change was not checked in the running app, say so.

In a Claude Code cloud session, some dependencies are GitHub tarballs from other
`beekeeper-studio/*` repos (such as xel, noty and ini). The proxy refuses them
(403) until those repos are attached to the session, read-only.

## UI Copy Style

User-facing strings (button labels, tooltips, alerts, helper text, form hints) should be written as **neutral statements**, not first-person plural narration.

- Don't use "we", "we'll", "we found", "we couldn't", "we didn't". Don't address the app as if it's a person reporting back.
- Prefer terse statements about state or behaviour: `Resolved /path/to/key`, `No ssh-agent found`, `Falls back to User from ~/.ssh/config`.
- Don't anthropomorphise: `The agent will be queried` is fine, `we'll ask the agent` is not.
- This applies to copy, not to code comments — internal comments may use "we" if it improves clarity.

Examples:

| Avoid                                                   | Prefer                                            |
| ------------------------------------------------------- | ------------------------------------------------- |
| "We found your ssh-agent socket: /tmp/agent.123"        | "ssh-agent socket: /tmp/agent.123"                |
| "We couldn't find an ssh config at /home/u/.ssh/config" | "No ssh config at /home/u/.ssh/config"            |
| "If blank, we use User from ~/.ssh/config"              | "If blank, falls back to User from ~/.ssh/config" |
| "We'll resolve HostName from your config"               | "Resolves HostName from the matching entry"       |

## Path Aliases (Vite/TypeScript)

```typescript
"@" -> "./src"
"@shared" -> "./src/shared"
"assets" -> "./src/assets"
"@bksLogger" -> resolved per-build:
  - esbuild main+preload → "./src/lib/log/mainLogger"
  - esbuild utility      → "./src/lib/log/utilityLogger"
  - vite renderer        → "./src/lib/log/rendererLogger"
  - vitest               → "./src/lib/log/mainLogger"
  - tsc / IDE            → "./src/lib/log/bksLogger.d.ts" (ambient declaration; no runtime file)
```

## Database Support

The app supports 13 database types: PostgreSQL, CockroachDB, Redshift, Greengage, MySQL, MariaDB, TiDB, StarRocks, Bedrock, SQLite, SQL Server, BigQuery and Redis. Database-specific connection logic is in `src/components/connection/` with corresponding client implementations in `src/lib/db/`.
