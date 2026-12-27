## Description

<!-- What this changes and why. -->

Fixes #<!-- issue number, closes it on merge -->

<!--
The PR title becomes the commit message on merge and drives the release: use a Conventional
Commit, e.g. `feat(hub): …`, `fix(desktop): …`, `docs: …`. The scope is the crate without the
`mothr-` prefix (`desktop` / `mobile` for the apps). `feat` releases a minor version, `fix` and
`perf` a patch; mark breaking changes with `!` or a `BREAKING CHANGE:` footer.
Feature branches target `dev`.
-->

## Type of change

<!-- Delete what doesn't apply. -->
- [ ] Bug fix
- [ ] New feature
- [ ] Breaking change
- [ ] Refactor (no behavior change)
- [ ] Documentation
- [ ] CI / build

## Where it applies

- [ ] Desktop app (`apps/desktop`)
- [ ] Phone app (`apps/mobile`)
- [ ] Web app (`apps/web`)
- [ ] Agent drivers (`crates/mothr-agents`)
- [ ] Hub, core or other crates

## How has this been tested?

<!--
CI only lints (clippy). Nothing builds the apps until the nightly dev build or a release, so
both must be compiled locally before this PR is opened. Tick each box only after running it on
this branch.
-->

**Required: both apps compile**

- [ ] Desktop app builds: `cargo build -p mothr-app`
- [ ] Phone app builds: `cd apps/mobile && RUSTUP_TOOLCHAIN=1.99.1 ./gradlew :androidApp:assembleDebug`
- [ ] Tests pass: `cargo test --workspace`
- [ ] Lint is clean: `cargo clippy --workspace --all-targets -- -D warnings`

**What you checked by hand** <!-- Say which agents you tried it with. -->

- [ ] Ran the app against an isolated profile (`MOTHR_HOME=$(mktemp -d) cargo run`)

## Screenshots

<!-- For UI changes: before / after, light and dark if colors changed. -->

## Checklist

- [ ] What more than one app shows is one view in `mothr-ui`; `mothr-web` still compiles for wasm32
- [ ] Protocol specifics stay in `mothr-agents`; per-agent features are gated by `AgentKind::supports_*`
- [ ] UI sizes go through `tokens::sz()` and colors through the palette; follows DESIGN.md
- [ ] Docs updated (README, AGENTS.md, apps/mobile/README.md) where behavior or setup changed
- [ ] No `target/`, `.codegraph/` or real `MOTHR_HOME` data (transcripts, settings, tokens) committed
