# Contributing to SteamOxide

Thanks for helping! A few things keep the project easy to work on.

## Pull requests

- **Title = changelog line.** Start it with a type, then say what changes for
  the user:
  - `feat: show player counts on game pages` (new feature, next minor version)
  - `fix: friends list no longer jumps when someone comes online`
  - `perf:`, `ui:`, `i18n:` (translations), `docs:`, `chore:`, `ci:`, `refactor:`, `test:`
  - Add `!` for breaking changes: `feat!: …`
- PRs are **squash-merged**, so the title is what ends up in the history.
- The required **PR checks** job validates the title and installer, builds the
  Linux runtime and runs selected crate tests. New commits cancel older runs.
  CI also runs on main when build inputs change to refresh the dependency cache.
- For a preview tarball, run **Actions → Build → Run workflow** on the branch
  you want to test. The archive and checksum are attached to the run.

## Releases (maintainers)

SteamOxide starts at `0.1.0`. The manifest uses `0.0.0` until the first release
PR merges. Release Please collects changes after the inherited
Aurora tag `v1.0.0-rc7` until the first SteamOxide release. It prepares a PR
with the changelog, workspace version, lockfile and release manifest.
Merging that PR alone does not publish anything.

1. To request an exact version such as `1.0.0`, include `Release-As: 1.0.0`
   on its own line after a blank line in the commit body that lands on
   `main`. Keep the footer when squash merging.
2. Review the version and changes in the bot's PR. Merge it once checks pass.
3. To publish the version in `Cargo.toml`, run **Actions → Release → Run
   workflow** on `main` with **Test build** unchecked. This publishes the
   selected commit, including any changes merged since the version bump.

**Test build** and runs outside `main` publish a public prerelease.
Use **Build** for an unpublished preview.

## Code

- Rust 2024 (see `rust-toolchain.toml`). `cargo run -- --demo`
  runs the app with sample data, no sign-in needed.
- Every user-visible string goes through `t!("…")`, with a Russian line in
  `crates/i18n/locales/ru.toml`. `cargo test -p i18n` lists missing ones.
- Never add anything that touches games' anti-cheat. Games with VAC, EAC or
  BattlEye always run through the official Steam client.
- Payments stay on Steam's website.

## Translations

Copy `crates/i18n/locales/ru.toml`, translate the right-hand side, and add a
`Lang` variant in `crates/i18n/src/lib.rs`.
