# Branch `claude-dirk`: Dirk's work branch

This branch holds all of Dirk's changes to Astrum. New work starts here.
Each feature also has its own branch from `main`, for its pull request
to `robert-mcdermott/astrum`:

| Feature | Branch | Pull request |
|---------|--------|--------------|
| SSH agent that survives a reconnect | `dirk` | [#23](https://github.com/robert-mcdermott/astrum/pull/23) (draft) |
| Resume Claude Code in each pane after a restart | `resume-claude` | [#24](https://github.com/robert-mcdermott/astrum/pull/24) (draft) |

This file is only on this branch. Do not put it in a pull request.

To start a new feature for a pull request: make a branch from
`upstream/main`, do the work there, then cherry-pick it onto this branch.

Remotes: `origin` is `git@github.com:dirkpetersen/astrum.git` (the fork),
`upstream` is `git@github.com:robert-mcdermott/astrum.git`.

# Resume Claude Code after a restart (`resume-claude`, #24)

- `src/claudecode.rs` finds Claude Code in a pane's foreground job by
  `~/.claude/sessions/<pid>.json` (`sessionId`, `status`), and reads its
  arguments from `/proc/<pid>/cmdline`.
- `src/server/restore.rs` saves it as `SavedPane.claude`, and after a
  restart types `claude <options> --resume <id>` (plus the "continue"
  prompt when it was busy) through the layouts' `to_type`.
- Setting: `resume_claude = "auto" | "ask" | "off"`, default `auto`.
- Tested end to end with a fake `claude` in a separate `HOME` and
  `astrum kill`, not with a real reboot. Not yet tried on the server.
- Seen in that test, not explained: after `astrum send` into two panes,
  one pane saved the other pane's command as its `running` text.

# SSH agent that survives a reconnect (`dirk`, #23)

## Problem

You connect to a server with `ssh -A` (often a multiplexed connection) and
run `astrum` there. The shells in the session get the `SSH_AUTH_SOCK` that
the session server had when it started, for example
`~/.ssh/agent/s.XXXX.sshd.YYYY`. sshd removes that socket when the
connection closes or times out. When you connect again, sshd makes a new
socket, but the shells still point at the old path. Then `git` and `ssh`
in the session cannot use your key:
`Error connecting to agent: No such file or directory`.

## Fix

Each session has one agent path that does not change:
`$ASTRUM_RUNTIME_DIR/<session>.agent` (default `/tmp/astrum-<uid>/<session>.agent`).
It is a symlink to the agent socket of the terminal that attached last.

1. The session server sets `SSH_AUTH_SOCK` to that link before it starts its
   threads (`keyagent::adopt`, called from `Cmd::Server` in `src/main.rs`).
   Shells, `ssh` to other machines and the agent's commands get the link,
   because they inherit the server's environment.
2. If the server itself got a live agent (it was started from an `ssh -A`
   login), it points the link at that agent first.
3. Each interactive client sends its own live agent socket in `Hello.agent`
   (the real path behind `SSH_AUTH_SOCK`, so a client inside a session never
   sends the link itself). The server stores it in `ClientConn.agent` and
   points the link at the newest client with a live agent (`point_agent`).
4. When a client leaves, the server points the link at the newest remaining
   client with a live agent. If no such client remains, the link stays as
   it is.
5. The link is replaced atomically: a new symlink is made and renamed over
   the old one.
6. Watch-only terminals (`astrum --watch`) do not change the link.
7. Control clients send `agent: None`. Older clients do not send the field.
   `#[serde(default)]` reads it as `None`, so the protocol version does not
   change.

## Files

| File | Change |
|------|--------|
| `src/keyagent.rs` | New: `link`, `live`, `own`, `point`, `adopt`, and 3 unit tests |
| `src/main.rs` | `mod keyagent`; `Cmd::Server` calls `keyagent::adopt` before the runtime |
| `src/proto.rs` | `Hello.agent: Option<String>` |
| `src/client.rs` | Interactive `Hello` sends `keyagent::own()`; control `Hello`s send `None` |
| `src/snapshot.rs` | `agent: None` |
| `src/server/mod.rs` | `ClientConn.agent`, `Server::point_agent`, calls in `on_join` and `drop_client` |

## Status

- `cargo build`: passes.
- `cargo test --bin astrum`: 248 pass, including the 3 new `keyagent` tests.
- `cargo clippy`: no warnings in the new code. The repo does not use
  `rustfmt`, so the new code follows the long-line style of the files around it.
- `cargo test --test e2e`: many tests fail on this machine, and they fail
  on unmodified `main` too (checked with
  `a_running_session_is_reached_from_the_command_line`). The cause is in this
  environment, not in this change. Run the e2e tests on a machine where they
  pass on `main`.
- Not tested by hand yet.

## Test by hand

1. `ssh -A server`, then run `astrum`. In a tab: `ssh-add -l` lists your key,
   and `echo $SSH_AUTH_SOCK` shows `/tmp/astrum-<uid>/default.agent`.
2. Close the SSH connection, or wait until it times out.
3. `ssh -A server` again, then run `astrum`. In the same old tab,
   `ssh-add -l` lists your key again, and `git pull` works.
4. With two logins attached, close the newer one. The link goes back to
   the agent of the older one.

## Not done

- Shells that were started before this version still have the old
  `SSH_AUTH_SOCK`. Run `export SSH_AUTH_SOCK=/tmp/astrum-$(id -u)/default.agent`
  in them once, or open new tabs.
- `README.md` "Things to know" and `CHANGELOG.md` (Unreleased): done.
- The link is not removed when the session ends. This does no harm, because
  the next server for that session points it again.
- Shells on other machines (`astrum hold`) still have no agent, as before.
- The pull request text, in ASD-STE100 Simplified Technical English: written.
- `origin` now uses SSH: `git@github.com:dirkpetersen/astrum.git`.
  The branch is committed but not pushed.
