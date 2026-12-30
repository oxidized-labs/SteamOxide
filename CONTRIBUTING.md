# Contributing to SteamOxide

Thanks for helping! A few things keep the project easy to work on.

## Pull requests

- Create a separate branch from `main` for each feature.
- Write commit messages and PR titles in English using Conventional Commits.
  Start with a type, then say what changes for
  the user:
  - `feat: show player counts on game pages` (new feature, next minor version)
  - `fix: friends list no longer jumps when someone comes online`
  - `perf:`, `ui:`, `i18n:` (translations), `docs:`, `chore:`, `ci:`, `refactor:`, `test:`
  - Add `!` for breaking changes: `feat!: …`
- Use **Squash and merge** for PRs into `main` (PR title, blank body) so
  Release Please records one clean changelog entry per PR without duplicates.
  Never create a merge commit or rebase-merge.
- The required **PR checks** job validates the title and installer, builds the
  Linux runtime and runs selected crate tests. New commits cancel older runs.
  CI also runs on main when build inputs change to refresh the dependency cache.
- For a preview tarball, run **Actions → Build → Run workflow** on the branch
  you want to test. The archive and checksum are attached to the run.

## Releases (maintainers)

### Publish a new version

Release Please keeps a PR such as `chore(main): release 0.1.0` up to date
as changes land on `main`. For routine `0.x` releases, the bot picks the
version. **Merging the bot's release PR into main starts publication.**

1. Review the bot's PR. Keep its title unchanged. Check that the title,
   `Cargo.toml`, workspace entries in `Cargo.lock` and
   `.release-please-manifest.json` agree. Review the changelog.
2. Once checks pass and you are ready to ship, merge the PR into `main`.
   Approving it, closing it without merging or merging ordinary PRs cannot
   trigger publication.
3. Follow [Release](https://github.com/oxidized-labs/SteamOxide/actions/workflows/release.yml).
   After successful builds, the workflow tags the release commit and publishes
   the packages. Verify the files and checksums on
   [Releases](https://github.com/oxidized-labs/SteamOxide/releases).

### Manual release and previews

To retry a failed build of the same commit, re-run the failed workflow.
To publish the current version from `main` manually, open **Actions → Release
→ Run workflow**, select `main` and leave **Test build** unchecked. This
includes any later merges. An existing version tag prevents republishing.

**Test build** and runs outside `main` publish a public prerelease.
For an unpublished preview, run [Actions → Build](https://github.com/oxidized-labs/SteamOxide/actions/workflows/build.yml).

### Request 1.0.0

When ready for the first stable release, include the following footer after
a blank line in the commit message that lands on `main`. Keep it in the
final commit message when merging.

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
