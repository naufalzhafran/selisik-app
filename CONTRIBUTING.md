## Contributing Guidelines

We welcome community contributions! If you're thinking of contributing, thank you!

We ask that all contributors abide by our [code of conduct](./code_of_conduct.md).


### Opening Issues

We have templates for questions, features, or bug reports, please follow the directions in these templates, but generally:

- Please give as much detail as possible about the feature or issue.
- Include OS, database type, database version, and app version
- Include steps to replicate (eg the SQL to run)

### Pull Requests

It's usually best to open an issue before spending a lot of time working on the code, just in case someone else is working on the same problem. We're always happy to discuss how to implement or design things to help you before you begin work.

Sometimes we don't merge pull requests if they don't meet our design goals, but we really never want this to happen, so please talk to us!

### Checks

Run these before opening a pull request. None of them open a window.

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

### Legal

Selisik is licensed under the GNU General Public License, version 3 or
(at your option) any later version. By opening a pull request you agree that
your contribution is licensed under those same terms. You keep the copyright
to your contribution.

Only contribute code you wrote yourself or that is under a GPLv3-compatible
license. In particular, do not copy code from Beekeeper Studio's
`src-commercial` directory or any other commercially licensed source.
