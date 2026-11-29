//! The SSH key agent that a session's shells use.
//!
//! An `ssh -A` connection gives its key agent a socket that goes away with
//! the connection. A shell keeps the `SSH_AUTH_SOCK` it was started with,
//! so after the connection drops and a new one attaches, that path points
//! at nothing. Each session therefore gives its shells one path that does
//! not change, a symlink next to the session's socket, and points it at
//! the agent of the terminal that attached last.

use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};

/// The path that the session's shells have as `SSH_AUTH_SOCK`.
pub fn link(session: &str) -> anyhow::Result<PathBuf> {
    Ok(crate::paths::runtime_dir()?.join(format!("{session}.agent")))
}

/// The real socket behind `path`, if a socket is there now.
pub fn live(path: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(path).ok()?;
    std::fs::symlink_metadata(&real).ok()?.file_type().is_socket().then_some(real)
}

/// The agent this process was given, as the real socket behind it.
/// (Inside a session, `SSH_AUTH_SOCK` is the session's link: this is then
/// what the link points at, never the link itself.)
pub fn own() -> Option<PathBuf> {
    live(Path::new(&std::env::var_os("SSH_AUTH_SOCK")?))
}

/// Point `link` at `target`. A new symlink is renamed over the old one,
/// so a program that opens the link sees either the old agent or the new
/// one, never no link.
pub fn point(link: &Path, target: &Path) -> std::io::Result<()> {
    if std::fs::read_link(link).ok().as_deref() == Some(target) {
        return Ok(());
    }
    let mut tmp = link.as_os_str().to_owned();
    tmp.push(format!(".{}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let _ = std::fs::remove_file(&tmp);
    std::os::unix::fs::symlink(target, &tmp)?;
    std::fs::rename(&tmp, link).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// For a session's server, before anything is started from it: point the
/// link at the agent this server was given, and give the link to
/// everything the server starts (shells, `ssh` to other machines, the
/// agent's commands).
///
/// A server that was given no agent variable at all gives none either: a
/// shell's startup file that starts an agent of its own when it finds
/// none must still find none. One whose agent has gone away since is
/// given the link all the same, which is no worse and can come to life.
pub fn adopt(session: &str) {
    if std::env::var_os("SSH_AUTH_SOCK").is_none_or(|given| given.is_empty()) {
        return;
    }
    let Ok(link) = link(session) else { return };
    if let Some(real) = own()
        && let Err(why) = point(&link, &real)
    {
        eprintln!("astrum: could not link the SSH agent at {}: {why}", link.display());
    }
    // (Called before the server starts its threads.)
    unsafe { std::env::set_var("SSH_AUTH_SOCK", &link) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("astrum-keyagent-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_socket_is_live_and_a_file_or_nothing_is_not() {
        let dir = scratch("live");
        let sock = dir.join("agent.sock");
        let _listener = UnixListener::bind(&sock).unwrap();
        let file = dir.join("file");
        std::fs::write(&file, "").unwrap();
        assert_eq!(live(&sock), Some(std::fs::canonicalize(&sock).unwrap()));
        assert_eq!(live(&file), None);
        assert_eq!(live(&dir.join("gone")), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_link_follows_the_newest_agent() {
        let dir = scratch("point");
        let (first, second) = (dir.join("first.sock"), dir.join("second.sock"));
        let _a = UnixListener::bind(&first).unwrap();
        let _b = UnixListener::bind(&second).unwrap();
        let link = dir.join("main.agent");
        point(&link, &first).unwrap();
        assert_eq!(std::fs::read_link(&link).unwrap(), first);
        point(&link, &second).unwrap();
        assert_eq!(std::fs::read_link(&link).unwrap(), second);
        // Through the link, the live socket behind it.
        assert_eq!(live(&link), Some(std::fs::canonicalize(&second).unwrap()));
        // Nothing is left over from the renames.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_link_to_an_agent_that_went_away_is_not_live() {
        let dir = scratch("gone");
        let sock = dir.join("agent.sock");
        let link = dir.join("main.agent");
        {
            let _listener = UnixListener::bind(&sock).unwrap();
            point(&link, &sock).unwrap();
        }
        std::fs::remove_file(&sock).unwrap();
        assert_eq!(live(&link), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
