# Contributing to Phencord

Thank you for contributing to **Phencord**! To keep history, changelogs, and CI clean, this repository enforces **Conventional Commits** and **structured branch names** both locally (via `.githooks`) and in GitHub Actions.

## Local Setup

Enable the repository Git hooks once after cloning:

```sh
git config core.hooksPath .githooks
```

This activates:
- `commit-msg` — validates commit headers against Conventional Commits.
- `pre-push` — validates branch names before pushing.

## Branch Naming

All work branches must use lowercase `<type>/<short-kebab-description>`:

```text
<type>/<short-kebab-description>
```

Allowed prefixes: `feat/`, `fix/`, `docs/`, `style/`, `refactor/`, `perf/`, `test/`, `build/`, `ci/`, `chore/`, `revert/`, `hotfix/`, `release/`.

Examples:
- `feat/windows-pe-patcher`
- `fix/macos-gatekeeper-docs`
- `refactor/plugin-bus-dispatch`
- `docs/contributing-guide`
- `release/v0.1.0`

## Commit Messages (Conventional Commits)

Every commit message and Pull Request title must follow [Conventional Commits v1.0.0](https://www.conventionalcommits.org/):

```text
<type>(<optional-scope>): <imperative lowercase description>
<type>!: <breaking change description>
```

Allowed types:
- `feat` — new feature
- `fix` — bug fix
- `docs` — documentation only
- `style` — formatting / whitespace (no code behavior change)
- `refactor` — code restructuring without feature or bug fix
- `perf` — performance improvement
- `test` — adding or updating tests
- `build` — build system, packaging, or dependency updates
- `ci` — GitHub Actions workflows and repository automation
- `chore` — routine maintenance
- `revert` — reverting a previous commit

Suggested scopes: `sigscan`, `loader`, `hook`, `installer`, `launcher`, `updater`, `themes`, `backdrop`, `runtime`, `common`, `plugins`, `ci`, `docs`.

Examples:
- `feat(sigscan): add reversible PE32+ import table patcher for Windows`
- `fix(installer): prevent double mutation during rapid clicks`
- `build(deps): update tao and wry to resolve advisories`
- `docs: add macOS Gatekeeper quick install note`

## Before Opening a Pull Request

Run the full test and lint suite locally:

```sh
cargo test --workspace
cargo test -p phencord-sigscan --features all-targets
cargo clippy --workspace --all-targets -- -D warnings
```
