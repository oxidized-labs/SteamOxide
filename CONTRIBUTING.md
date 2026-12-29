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

### Publish a new version

Release Please keeps a PR such as `chore(main): release 0.1.0` up to date
as changes land on `main`. For routine `0.x` releases, the bot picks the
version. Publishing is a separate manual step.

1. Review the bot's PR. Check the version in `Cargo.toml`, the workspace
   entries in `Cargo.lock`, the release manifest and the changelog.
2. Merge the PR after checks pass. Confirm that `main` contains the version
   and changes you want to ship. The workflow includes later merges too.
3. Open [Actions → Release](https://github.com/oxidized-labs/SteamOxide/actions/workflows/release.yml)
   and click **Run workflow**.
4. Select `main` and leave **Test build** unchecked.
5. Click **Run workflow** to start the build. The workflow creates the tag
   and publishes the packages if the version has no tag yet.
6. When the run finishes, verify the version, packages and checksums on
   [Releases](https://github.com/oxidized-labs/SteamOxide/releases).

**Test build** and runs outside `main` publish a public prerelease.
For an unpublished preview, run [Actions → Build](https://github.com/oxidized-labs/SteamOxide/actions/workflows/build.yml).

### Request 1.0.0

When ready for the first stable release, include the following footer after
a blank line in the commit message that lands on `main`. Keep it in the
final message when squash merging.

```text
Release-As: 1.0.0
```

Once the bot proposes `1.0.0`, follow [Publish a new version](#publish-a-new-version).

### First release baseline

SteamOxide starts at `0.1.0`. The manifest uses `0.0.0` until the first release
PR merges. Release Please collects changes after the inherited Aurora tag
`v1.0.0-rc7` until the first SteamOxide release.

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
