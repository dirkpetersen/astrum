# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

Astrum is a persistent terminal with tabs, mouse support and a built-in AI agent. It is one self-contained Rust binary (no runtime dependencies, no vendor SDKs, providers are plain HTTP). See README.md for users, ROADMAP.md for plans and design decisions.

## Commands

```bash
cargo build --release --locked          # binary: target/release/astrum (needs Rust 1.88+ and a C compiler)
scripts/test.sh                         # full suite, skipped if this exact code passed here or in CI
scripts/test.sh --again                 # full suite, always
scripts/test.sh -- a_tab                # part of the suite (cargo test filter); never counts as the full run
cargo test --locked --test e2e NAME     # one end-to-end test
ASTRUM_TEST_SEED=7 cargo test a_long_run                     # the random conformance run with another seed
cargo test --release --test e2e -- --ignored --nocapture --test-threads=1 measure_   # speed measurements
```

CI (`.github/workflows/ci.yml`) also checks: the static musl build, `shellcheck` on `install.sh`, `scripts/test.sh` and `.github/scripts/*.sh`, and `cargo check --all-targets` with the `rust-version` from `Cargo.toml`. Do not use language features newer than that version.

The "same code is not tested twice" key is made by `.github/scripts/code-key.sh` from all tracked and untracked (not ignored) files, except ROADMAP.md and CHANGELOG.md. `tests/ci.rs` tests these scripts.

### Tests

- `tests/e2e.rs` starts the real binary on a pseudo-terminal through a `Sandbox` (own HOME, config, data and runtime dirs, stand-in model server, stand-in keychain file). Tests need no network and do not touch the user's sessions. Use the existing `Sandbox` / `Client` helpers for new tests.
- Conformance tests compare a pane against a direct emulator, cell by cell.
- `tests/site.rs` checks the website build; `tests/install.rs` checks `install.sh`.

### Driving a session by hand

`astrum debug-snapshot` is a headless client. Always isolate it from real sessions:

```bash
ASTRUM_CONFIG_DIR=/tmp/a-cfg ASTRUM_DATA_DIR=/tmp/a-data ASTRUM_RUNTIME_DIR=/tmp/a-run ASTRUM_KEYCHAIN_FILE=/tmp/a-keys \
  astrum debug-snapshot -s test --do 'line:echo hi' --do 'key:ctrl+space' --do 'wait:300' --html /tmp/snap.html
```

Actions: `text:`, `line:`, `key:`, `paste:`, `click:C,R`, `rclick:C,R`, `drag:C,R-C,R`, `scrollup:C,R`, `resize:COLSxROWS`, `wait:MS`, `until:TEXT`, `snap:LABEL`. Keep `ASTRUM_RUNTIME_DIR` short (it holds Unix sockets).

## Architecture

- **Client and server.** `astrum` is a thin client (`src/client.rs`). The first run starts a background server per session (`src/server/`) that owns the PTYs, emulates each terminal (`alacritty_terminal`, in `src/pane.rs`), runs the agent and draws the whole UI (`src/ui/`). The client sends semantic key and mouse events over a Unix socket (`src/proto.rs`); the server re-encodes them per pane (`src/input.rs`) and sends back cell diffs in synchronized updates. Closing the client leaves the server running.
- **Shell integration.** `shell/` scripts (embedded in the binary) emit OSC 133 / OSC 7 marks with a per-pane secret, so program output cannot forge them. `src/osc.rs` scans for them. This gives exact command boundaries, output, exit codes and cwd.
- **The agent** (`src/agent/`) types its commands into the user's live shell. Providers: OpenAI-compatible, Anthropic, Bedrock (own SigV4 signing and event-stream decoding in `aws.rs` / `bedrock.rs`). `policy.rs` is a local command-safety classifier: destructive always asks, then a read-only allowlist, then the autonomy level. Do not let model output decide what is safe. `redact.rs` hides secrets from the model. The turn loop is `run.rs`; server-side orchestration is `src/server/agent_ops.rs`.
- **MCP** clients (stdio, HTTP, OAuth) are in `src/mcp/`, wired up in `src/server/mcp_ops.rs`.
- **Persistence and upgrade.** `src/server/restore.rs` saves and restores sessions after a restart. `src/server/handover.rs` moves a running session onto a new binary without stopping its shells (`astrum upgrade`).
- **Other machines.** `src/remote/` is the far side: the same binary copied over `ssh`, run as `astrum __hold` (keeps shells there) and `__link` (joins an `ssh` to it). `src/server/far.rs` is the local side. Port forwards and the proxy are `src/server/ports.rs` and `proxy.rs`. Far and near sides check a protocol version and must refuse cleanly when they differ.
- **Embedded files.** `install.sh`, `completions/*`, `doc/astrum.1` and `shell/*` are compiled in with `include_str!`. When you change a CLI option, update the completions and the man page too.

## Website

`site/` is a separate Node 18+ generator with no packages (see `site/README.md`). It reads keys, settings, themes, the sample config and the man page from the built binary (`astrum keys --json`, `themes --json`, ...), so build the release binary first, then `node site/build.mjs --serve`. The build fails on broken links, missing alt text and heading errors. Screenshots come from `node site/capture/capture.mjs` (needs Chrome, git, vim, zsh); scenes are in `site/capture/scenes.mjs` and must not show the real user or host.

## Workflow

- Work is in waves (see ROADMAP.md). Each wave has a branch `wave-N`, with slices committed there, and ends with a release-prep slice (version in `Cargo.toml`, CHANGELOG.md, ROADMAP.md, screenshots) and a pull request into `main`.
- Commit messages and docs are plain-English sentences that say what the change does for the user (for example "A file pasted or dropped into a tab on another machine is sent there"), not `type: scope` prefixes.
- User-visible changes go in CHANGELOG.md and, where relevant, in README.md and `site/pages/docs/`.
