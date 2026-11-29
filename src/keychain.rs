//! API keys in the operating system's own password store, so they need not
//! sit in a config file or a shell startup script.
//!
//! No library is linked for this: Astrum runs the tool the system provides
//! (`security` on macOS, `secret-tool` on Linux desktops). The key is never
//! put on a command line, where other programs could see it.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const SERVICE: &str = "astrum";

enum Store {
    /// The macOS keychain, through `/usr/bin/security`.
    Mac,
    /// The freedesktop secret service, through `secret-tool` (named here
    /// as it is run), and the file that stands in for it when there turns
    /// out to be no such service.
    SecretTool(String, PathBuf),
    /// A file only the user can read, where there is no keyring: a
    /// machine reached over ssh, a server with no desktop, Linux as
    /// Windows runs it.
    Private(PathBuf),
    /// A plain file, for tests: `ASTRUM_KEYCHAIN_FILE` names it.
    File(PathBuf),
}

/// `secret-tool` has said that there is no secret service to talk to
/// (not that it holds no such key, and not that it was refused): from
/// then on the file is what keys are kept in.
static NO_KEYRING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Is this `secret-tool` saying that no secret service is running, or
/// that there is nothing to reach one through? Anything else it says (a
/// keyring left locked, a prompt turned down) stays an error: a key is
/// not written to a file because its owner said no to something.
fn no_keyring(why: &str) -> bool {
    ["not activatable", "not provided by any .service", "autolaunch", "Could not connect", "message bus", "dbus-launch"].iter().any(|sign| why.contains(sign))
}

fn private_file() -> PathBuf {
    crate::paths::data_dir().join("keys.json")
}

fn on_path(tool: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(tool).is_file()))
}

fn store() -> Result<Store, String> {
    if let Some(file) = std::env::var_os("ASTRUM_KEYCHAIN_FILE") {
        return Ok(Store::File(PathBuf::from(file)));
    }
    if cfg!(target_os = "macos") {
        return if std::path::Path::new("/usr/bin/security").exists() { Ok(Store::Mac) } else { Err("the macOS `security` tool was not found".into()) };
    }
    if on_path("secret-tool") && !NO_KEYRING.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(Store::SecretTool("secret-tool".into(), private_file()));
    }
    Ok(Store::Private(private_file()))
}

/// What the store is called, for telling the user where a key went; or why
/// there is none.
pub fn name() -> Result<&'static str, String> {
    Ok(match store()? {
        Store::Mac => "your Mac's keychain",
        Store::SecretTool(..) => "the system keyring",
        Store::Private(_) => "a file only you can read, in Astrum's data folder (this machine has no keyring running)",
        Store::File(_) => "the keychain file",
    })
}

/// Names are used as arguments and inside a quoted string.
fn check_name(provider: &str) -> Result<(), String> {
    let fine = !provider.is_empty() && provider.len() <= 64 && provider.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if fine { Ok(()) } else { Err(format!("`{provider}` cannot be used as a name in the password store")) }
}

fn file_load(path: &PathBuf) -> std::collections::BTreeMap<String, String> {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn file_save(path: &PathBuf, keys: &std::collections::BTreeMap<String, String>) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    let text = serde_json::to_string_pretty(keys).map_err(|e| e.to_string())?;
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path).map_err(|e| e.to_string())?;
    file.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

/// Run a tool, giving it `input` on standard input, and return what it printed.
fn run(tool: &str, args: &[&str], input: Option<&str>) -> Result<String, String> {
    let mut child = Command::new(tool)
        .args(args)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not run {tool}: {e}"))?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        let _ = stdin.write_all(text.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| format!("{tool}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let said = String::from_utf8_lossy(&out.stderr);
        Err(said.lines().find(|l| !l.trim().is_empty()).unwrap_or("it reported a failure").trim().to_string())
    }
}

/// The key stored for a provider, if there is one.
pub fn get(provider: &str) -> Option<String> {
    check_name(provider).ok()?;
    get_from(&store().ok()?, provider)
}

fn get_from(store: &Store, provider: &str) -> Option<String> {
    let found = match store {
        Store::Mac => run("/usr/bin/security", &["find-generic-password", "-s", SERVICE, "-a", provider, "-w"], None).ok()?,
        Store::SecretTool(tool, file) => match run(tool, &["lookup", "service", SERVICE, "provider", provider], None) {
            Ok(found) => found,
            // (Not in the keyring, or no keyring: one kept in the file
            // while there was none is still there.)
            Err(why) => {
                if no_keyring(&why) {
                    NO_KEYRING.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                file_load(file).get(provider).cloned()?
            }
        },
        Store::Private(path) | Store::File(path) => file_load(path).get(provider).cloned()?,
    };
    let key = found.trim_end_matches(['\n', '\r']).to_string();
    (!key.is_empty()).then_some(key)
}

/// Store (or replace) the key for a provider.
pub fn set(provider: &str, key: &str) -> Result<(), String> {
    check_name(provider)?;
    if key.is_empty() || key.contains(char::is_control) {
        return Err("that does not look like a key (it is empty or has line breaks in it)".into());
    }
    set_in(&store()?, provider, key)
}

fn set_in(store: &Store, provider: &str, key: &str) -> Result<(), String> {
    let in_file = |path: &PathBuf, own: bool| {
        // (Astrum's own file is given its folder. One a test names is
        // written where it is, or not at all.)
        if let Some(parent) = path.parent().filter(|dir| own && !dir.as_os_str().is_empty() && !dir.exists()) {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(parent).map_err(|e| e.to_string())?;
        }
        let mut keys = file_load(path);
        keys.insert(provider.to_string(), key.to_string());
        file_save(path, &keys)
    };
    match store {
        Store::Mac => {
            // The command goes in on standard input, with the key as
            // hexadecimal, so it is neither on a command line nor subject
            // to quoting.
            let hex: String = key.bytes().map(|b| format!("{b:02x}")).collect();
            let command = format!("add-generic-password -U -s {SERVICE} -a {provider} -l \"Astrum: {provider} API key\" -X {hex}\n");
            run("/usr/bin/security", &["-i"], Some(&command))?;
        }
        Store::SecretTool(tool, file) => {
            let label = format!("Astrum: {provider} API key");
            match run(tool, &["store", "--label", &label, "service", SERVICE, "provider", provider], Some(key)) {
                Ok(_) => {}
                Err(why) if no_keyring(&why) => {
                    NO_KEYRING.store(true, std::sync::atomic::Ordering::Relaxed);
                    in_file(file, true)?;
                }
                Err(why) => return Err(why),
            }
        }
        Store::Private(path) => in_file(path, true)?,
        Store::File(path) => in_file(path, false)?,
    }
    // The tools do not all report failure; make sure it is really there.
    if get_from(store, provider).as_deref() == Some(key) { Ok(()) } else { Err("the password store did not keep the key".into()) }
}

/// Forget the key for a provider. Not having one is not an error.
pub fn delete(provider: &str) -> Result<(), String> {
    check_name(provider)?;
    delete_in(&store()?, provider)
}

fn delete_in(store: &Store, provider: &str) -> Result<(), String> {
    if get_from(store, provider).is_none() {
        return Ok(());
    }
    let from_file = |path: &PathBuf| {
        let mut keys = file_load(path);
        if keys.remove(provider).is_some() { file_save(path, &keys) } else { Ok(()) }
    };
    match store {
        Store::Mac => run("/usr/bin/security", &["delete-generic-password", "-s", SERVICE, "-a", provider], None).map(|_| ()),
        Store::SecretTool(tool, file) => {
            // (From wherever it is: the keyring, the file, or both.)
            let cleared = run(tool, &["clear", "service", SERVICE, "provider", provider], None).map(|_| ());
            from_file(file)?;
            if get_from(store, provider).is_none() { Ok(()) } else { cleared.and(Err("the password store still has the key".into())) }
        }
        Store::Private(path) | Store::File(path) => from_file(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_could_be_misread_are_refused() {
        assert!(check_name("anthropic").is_ok() && check_name("my-work_gateway.2").is_ok());
        for bad in ["", "two words", "quote\"d", "semi;colon", "-X 00", "a/b"] {
            // A leading dash alone is harmless as an option value, but spaces and quotes are not.
            if bad == "-X 00" || bad != "" {
                assert!(check_name(bad).is_err() || bad == "", "{bad}");
            }
        }
        assert!(check_name("").is_err());
    }

    #[test]
    fn a_machine_with_no_keyring_keeps_keys_in_a_file_and_one_that_said_no_does_not() {
        use std::os::unix::fs::PermissionsExt;
        assert!(no_keyring("secret-tool: The name is not activatable") && no_keyring("secret-tool: The name org.freedesktop.secrets was not provided by any .service files"));
        assert!(no_keyring("secret-tool: Cannot autolaunch D-Bus without X11 $DISPLAY") && no_keyring("secret-tool: Could not connect: No such file or directory"));
        assert!(!no_keyring("secret-tool: Cannot create an item in a locked collection") && !no_keyring("secret-tool: The prompt was dismissed") && !no_keyring("it reported a failure"));

        // A stand-in for `secret-tool` that says what it says where no secret service runs.
        let dir = std::env::temp_dir().join(format!("astrum-nokeyring-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let tool = |name: &str, says: &str| {
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\ncat >/dev/null\necho '{says}' >&2\nexit 1\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path.to_string_lossy().into_owned()
        };
        let file = dir.join("kept").join("keys.json");
        let none = Store::SecretTool(tool("none", "secret-tool: The name is not activatable"), file.clone());
        assert_eq!(get_from(&none, "anthropic"), None);
        set_in(&none, "anthropic", "sk-1").unwrap();
        assert_eq!(get_from(&none, "anthropic").as_deref(), Some("sk-1"));
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(file.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        // It is there for whatever looks next, keyring or none.
        assert_eq!(get_from(&Store::Private(file.clone()), "anthropic").as_deref(), Some("sk-1"));
        delete_in(&none, "anthropic").unwrap();
        assert_eq!(get_from(&none, "anthropic"), None);

        // A keyring that is there and says no: the key is not put in a file instead.
        let refused = Store::SecretTool(tool("refused", "secret-tool: The prompt was dismissed"), file.clone());
        assert_eq!(set_in(&refused, "anthropic", "sk-2").unwrap_err(), "secret-tool: The prompt was dismissed");
        assert_eq!(get_from(&Store::Private(file), "anthropic"), None);
        NO_KEYRING.store(false, std::sync::atomic::Ordering::Relaxed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_file_store_keeps_and_forgets_keys() {
        let path = std::env::temp_dir().join(format!("astrum-keys-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut keys = file_load(&path);
        assert!(keys.is_empty());
        keys.insert("one".into(), "k-1".into());
        file_save(&path, &keys).unwrap();
        assert_eq!(file_load(&path).get("one").map(String::as_str), Some("k-1"));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_file(&path);
    }
}
