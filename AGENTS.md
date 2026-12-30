# AGENTS.md

## Purpose and agent principles

Use this guide for all SteamOxide workspace changes. Check for local instructions
in the affected directories. Trace callers and tests before editing, reuse
existing patterns, and keep unrelated refactors out of the diff.

### Repository language

Write all repository content in English: code, comments, tests, commit messages,
pull requests, documentation, skills, and `BIG-PICTURE.md`, regardless of the
conversation language. Keep Russian limited to [README.ru.md](README.ru.md) and
`crates/i18n/locales/ru.toml`.

## Project snapshot

SteamOxide (`oxidized-labs/SteamOxide`) is an independent Linux-first native Steam
client written in Rust, forked from `mollie2999/Aurora` (originally based on
[madonchik123/SteamInRust](https://github.com/madonchik123/SteamInRust)) and
maintained separately. The default branch is `main`. Releases ship Linux x86_64 desktop
binaries (`steamoxide`, `steamhost`, `steamoxide-html-helper`), Linux overlays and shims
(`libVkLayer_steamoxide_overlay.so`, `libsteamoxide_gl_overlay.so`,
`libsteamoxide_htmlsurface.so`), and Windows `steamclient64.dll` /
`steamclient32.dll` cross-compiled on Linux for Proton games.

## Sources of truth

- User-facing features and install steps -> [README.md](README.md) ([Russian](README.ru.md))
- Local setup, system packages, `--demo` / `--separate`, worktree isolation, and MinGW `steamclient` builds -> [DEVELOPMENT.md](DEVELOPMENT.md)
- Crate map, dependency layers, runtime processes, overlays, Proton shims, and `vendor/` patches -> [ARCHITECTURE.md](ARCHITECTURE.md)
- Steamworks launch routes and anti-cheat rules -> [docs/steam-compatibility.md](docs/steam-compatibility.md)
- Declarative theme packages and sandboxed Rhai hooks -> [docs/THEMING.md](docs/THEMING.md)
- Vendored `egui` / `eframe` / `epaint` patches -> [vendor/README.md](vendor/README.md)
- PR title rules and translation basics -> [CONTRIBUTING.md](CONTRIBUTING.md)
- Engineering harness roadmap (Waves 1-4) -> [docs/research/rust-and-agent-practices.md](docs/research/rust-and-agent-practices.md)
- Current product status and backlog -> GitHub issues and open PRs
- Workspace crates and resolved dependencies -> [Cargo.toml](Cargo.toml) and [Cargo.lock](Cargo.lock)

Put machine-specific personal workflows (such as local Arch `makepkg` scripts)
in gitignored `AGENTS.local.md` or `CLAUDE.local.md`.

## Tech stack

The Cargo workspace uses Rust 2024 on stable, Tokio 1 for async work,
egui 0.37 for desktop UI and prost 0.14 for protobufs. Use the versions in
`Cargo.lock`. Check existing workspace dependencies before adding a crate.

## Architecture and dependency layers

| Layer | Crates | Boundary |
| --- | --- | --- |
| Foundation | `model`, `vdf`, `proto`, `i18n` | Pure data, parsers, protobuf bindings, and translations. Keep free of UI and network crates. |
| Steam & content | `net`, `auth`, `depot`, `local`, `store`, `plugins`, `client` | Steam CM networking, auth, CDN downloads, local library parsing, store JSON, Rhai plugins, and session orchestration. Keep free of `ui`, `egui`, and `eframe`. |
| UI & media | `ui`, `themes`, `video`, `extensions` | Design system, declarative theming, trailer playback, and extension API. |
| Native overlays & shims | `vk_overlay`, `gl_overlay`, `steamclient`, `steamhost`, `html_shim`, `html_helper` | C ABI / `LD_PRELOAD` / Vulkan layer / Proton DLLs / headless Steam host / WebKitGTK helper. Keep dependencies minimal and symbol exports explicit. |
| Apps & tooling | `apps/desktop` (`steamoxide`), `apps/installer` (legacy Windows setup), `xtask`, `vendor/` | Desktop executable, workspace chores, and patched `epaint`/`egui_glow`/`eframe`. |

Keep `gl_overlay` depending on `vk_overlay` with `default-features = false` so
Vulkan entrypoints (`vk*`) are never exported into `LD_PRELOAD`.

## Repository structure and reference implementations

- Follow `apps/desktop/src/builtin/downloads.rs` for download UI. Keep session
  coordination in `crates/client`, content transfer in `crates/depot` and
  reusable widgets in `crates/ui`.
- Use `crates/model` for shared types such as `AppId` and `crates/vdf/src/lib.rs`
  for Valve text parsing. Keep platform details out of shared data types.
- Put installer scripts and their tests in `scripts/` and `scripts/tests/`.
  The legacy Windows installer in `apps/installer` is separate from Linux setup.

## Environment setup

On Linux, install rustup and the [system packages](DEVELOPMENT.md#system-packages)
for your distribution. Run `rustup component add clippy rustfmt` and
`cargo fetch --locked`. Proton DLL builds also need MinGW and both Windows
targets listed in [DEVELOPMENT.md](DEVELOPMENT.md).

For a demo without account credentials, run in a subshell with disposable state:

```bash
(
  demo=$(mktemp -d) || exit 1
  export XDG_CONFIG_HOME="$demo/config" XDG_DATA_HOME="$demo/data" XDG_CACHE_HOME="$demo/cache"
  cargo run --locked -p steamoxide -- --demo --separate
)
```

## Development commands

Run from the repository root. Use [rust-toolchain.toml](rust-toolchain.toml) and
`--locked` so local checks match CI.

| Task | Command |
| --- | --- |
| Full local verification (matches CI) | `cargo xtask check` |
| Install local git pre-commit hooks | `cargo xtask install-hooks` |
| Architecture layer check | `cargo xtask arch` |
| Format check | `cargo fmt --all -- --check` |
| Lint (warnings denied) | `cargo clippy --locked --workspace --exclude steamclient --exclude installer --all-targets -- -D warnings` |
| Build Linux runtime targets | `cargo build --locked -p steamoxide -p steamhost -p vk_overlay -p gl_overlay -p html_shim -p html_helper` |
| Focused crate check (example) | `cargo check --locked -p vdf` |
| Focused crate tests (example) | `cargo test --locked -p vdf` |
| Translation coverage check | `cargo test --locked -p i18n` |
| Linux workspace tests | `cargo test --locked --workspace --exclude steamclient --exclude installer` |
| Installer script checks | `bash -n scripts/install.sh && python3 scripts/tests/test_install.py` |
| Cross-build Proton `steamclient` | `cargo build --locked -p steamclient --target x86_64-pc-windows-gnu && cargo build --locked -p steamclient --target i686-pc-windows-gnu` |

## Testing guide

1. Add a focused Rust test near the changed code. For fixes, reproduce the
   regression before editing when practical.
2. After each Rust edit batch, run the focused check above with the affected
   package in place of `vdf`. Run its tests before handoff.
3. Run `cargo xtask check` before handing off multi-crate or shared-contract
   changes (plus `cargo test --locked -p i18n` for UI strings and installer
   checks for installer scripts). Local builds deny compiler warnings via
   `.cargo/config.toml` and `unsafe_op_in_unsafe_fn = "deny"` via `Cargo.toml`.
   Compare coverage with [.github/workflows/ci.yml](.github/workflows/ci.yml).

## Project skills

- Touching `vk_overlay`, `gl_overlay`, `steamclient`, `steamhost`, `html_shim`, `html_helper`, or any `unsafe`/FFI boundary -> read [Review SteamOxide native FFI](.agents/skills/review-steamoxide-native-ffi/SKILL.md) before declaring the diff ready.
- Choosing tests, `--demo` checks, `i18n` checks, or Proton/overlay validation -> read [Verify SteamOxide](.agents/skills/verify-steamoxide/SKILL.md) before reporting coverage.
- Opening or updating a pull request -> read [Prepare an SteamOxide PR](.agents/skills/prepare-steamoxide-pr/SKILL.md) and fill [.github/pull_request_template.md](.github/pull_request_template.md).

## Code style and naming

Use `snake_case` for Rust modules and functions, `UpperCamelCase` for types
and `SCREAMING_SNAKE_CASE` for constants. Follow nearby rustfmt conventions
and avoid reformatting unrelated files.

- **Translations.** Wrap every user-visible string in `t!("…")` with English as the key, add matching entries to `crates/i18n/locales/ru.toml` (and check other locale files), and verify with `cargo test --locked -p i18n`.
- **Errors and `unsafe`.** Return typed `Result` errors in library code instead of adding new `.unwrap()` or `.expect()` calls in non-test paths. Give every new or modified `unsafe` block a concise `// SAFETY:` comment stating the upheld invariant, pointer validity, lifetime, and thread condition. Avoid silencing warnings with bare `#[allow(...)]` without a specific reason.

## Data contracts and code generation

Add Steam schemas under `crates/proto/protos/` and register them in
`crates/proto/build.rs`. Run `cargo check --locked -p proto` to regenerate
bindings. Edit the sources only. Preserve compatibility with existing messages
and saved state. Update consumers, fixtures and tests together.

## Security and safety boundaries

- Validate network and file input at the parsing boundary. Redact credentials
  and account data from logs, examples and test fixtures.
- **Anti-cheat and payments.** Route games with VAC, EAC, or BattlEye through the official Steam client or acknowledged windowless host per [docs/steam-compatibility.md](docs/steam-compatibility.md). Keep all store purchases and checkout on Steam's website. Never add code that bypasses, hooks, or alters anti-cheat systems.
- **Disposable test state.** SteamOxide stores settings, cache, and auth data under `ProjectDirs::from("dev", "SteamOxide", "SteamOxide")`. Run manual or agent UI checks with disposable `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_CACHE_HOME`, and `cargo run --locked -p steamoxide -- --demo --separate`. Keep real Steam tokens, account configs, and private logs out of commits and fixtures.

## Known pitfalls

- **Vendored `egui`.** Treat `vendor/` as high-blast-radius infrastructure. Keep edits narrowly scoped and update [vendor/README.md](vendor/README.md) whenever a vendored patch changes.
- **Multi-agent isolation.** Run concurrent sessions in separate `git worktree` checkouts with a dedicated `CARGO_TARGET_DIR` so parallel builds do not contend on Cargo locks or clobber edits.

## Git, pull requests and definition of done

1. Create a separate branch from an up-to-date `main` for each feature before
   editing. Keep unrelated work on separate branches. Use descriptive names
   such as `feat/library-filters` or `fix/download-resume`.
2. Write every commit message in English and follow Conventional Commits.
   Use a type, optional scope and short imperative summary, for example
   `feat(library): add a filter for installed games`. See [CONTRIBUTING.md](CONTRIBUTING.md)
   for accepted types and breaking changes.
3. Submit all changes to `main` through a PR with an English Conventional
   Commit title. Use **Squash and merge** (PR title, blank body) so each PR
   lands as one Conventional Commit and keeps Release Please changelogs free
   of duplicates. Never create a merge commit or rebase-merge a PR.
4. Include affected tests and docs in the same PR. Report checks run, failures,
   unverified platforms and remaining risks. Resolve relevant failures before merge.
5. Leave changelog updates to Release Please. Push tags and publish releases
   only when explicitly requested.

## When to stop and ask

Ask before irreversible data changes, breaking compatibility or changing
production permissions unless the user already authorized that action.
If code and docs disagree, verify current behavior and report the discrepancy.
Ask when the intended behavior remains unclear and affects user data or safety.

Keep this guide, [DEVELOPMENT.md](DEVELOPMENT.md), [CONTRIBUTING.md](CONTRIBUTING.md)
and the project skills aligned when the workflow changes.
