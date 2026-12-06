//! Mod: the file that lets `maku-editor-cli mcp --bridge auto` find the running app.
//!
//! When Settings ▸ General ▸ "Let agents control this window" is on, the app listens on a free
//! loopback port with a fresh random token and writes `{port, token, pid}` to
//! [`FILE_NAME`] in its data folder. The file is readable only by the user (mode 0600 on Unix; on
//! Windows the per-user profile folder it lives in is already private to the user). It is removed
//! when the setting is turned off and when the app exits. The token never goes into a log, an
//! argument list or the interface (AGENTS.md rule 20): [`AgentLink`]'s `Debug` leaves it out.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The discovery file's name in the data folder.
pub const FILE_NAME: &str = "agent-control.json";

/// Where a running app listens for agents.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentLink {
    pub port: u16,
    /// 64 hex characters (the control protocol's credential).
    pub token: String,
    pub pid: u32,
}

impl std::fmt::Debug for AgentLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentLink").field("port", &self.port).field("pid", &self.pid).finish_non_exhaustive()
    }
}

/// The discovery file inside `data_dir`.
pub fn path_in(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE_NAME)
}

/// Write the discovery file (readable only by the user), replacing an older one in one step.
pub fn write(data_dir: &Path, link: &AgentLink) -> std::io::Result<PathBuf> {
    use std::io::Write;
    std::fs::create_dir_all(data_dir)?;
    let target = path_in(data_dir);
    let temp = data_dir.join(format!("{FILE_NAME}.{}.tmp", std::process::id()));
    let body = serde_json::to_vec(link).map_err(std::io::Error::other)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = options.open(&temp).and_then(|mut file| file.write_all(&body).and_then(|()| file.sync_all()));
    if let Err(e) = written.and_then(|()| std::fs::rename(&temp, &target)) {
        let _ = std::fs::remove_file(&temp);
        return Err(e);
    }
    Ok(target)
}

/// Read the discovery file; the error says what to do about it.
pub fn read(data_dir: &Path) -> Result<AgentLink, String> {
    let path = path_in(data_dir);
    let bytes = std::fs::read(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!(
                "no running Maku Editor is accepting agents ({} does not exist): open the app and turn on Settings > General > Let agents control this window",
                path.display()
            )
        } else {
            format!("{}: {e}", path.display())
        }
    })?;
    let link: AgentLink = serde_json::from_slice(&bytes).map_err(|e| format!("{}: not a valid agent-control file ({e})", path.display()))?;
    let hex = link.token.len() == 64 && link.token.bytes().all(|b| b.is_ascii_hexdigit());
    if !hex || link.port == 0 {
        return Err(format!("{}: the file does not hold a usable port and token; turn the setting off and on again", path.display()));
    }
    Ok(link)
}

/// Remove the discovery file if it is this process's (so a second app that started later keeps
/// its own). A file that is already gone is fine.
pub fn remove(data_dir: &Path, pid: u32) {
    let path = path_in(data_dir);
    if read(data_dir).is_ok_and(|link| link.pid == pid) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(pid: u32) -> AgentLink {
        AgentLink { port: 4321, token: "ab".repeat(32), pid }
    }

    #[test]
    fn what_is_written_is_read_back_and_removed_only_by_its_owner() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), &link(7)).unwrap();
        assert_eq!(read(dir.path()).unwrap(), link(7));
        remove(dir.path(), 8);
        assert!(read(dir.path()).is_ok(), "another process's file stays");
        remove(dir.path(), 7);
        assert!(read(dir.path()).unwrap_err().contains("Let agents control"), "a missing file says how to turn agent control on");
    }

    #[test]
    fn a_newer_file_replaces_an_older_one() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), &link(1)).unwrap();
        write(dir.path(), &AgentLink { port: 99, ..link(2) }).unwrap();
        assert_eq!(read(dir.path()).unwrap().port, 99);
    }

    #[test]
    fn a_damaged_file_is_refused_without_echoing_its_contents() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(path_in(dir.path()), br#"{"port":1,"token":"secret","pid":1}"#).unwrap();
        let error = read(dir.path()).unwrap_err();
        assert!(!error.contains("secret"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), &link(1)).unwrap();
        assert_eq!(std::fs::metadata(path).unwrap().permissions().mode() & 0o077, 0, "no group or other access");
    }

    #[test]
    fn debug_leaves_the_token_out() {
        assert!(!format!("{:?}", link(1)).contains(&"ab".repeat(32)));
    }
}
