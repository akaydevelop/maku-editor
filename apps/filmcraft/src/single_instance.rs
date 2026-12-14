//! Mod: one Maku Editor window per data folder. A project opened from the file manager (a double
//! click on a `.fcproj`) while Maku Editor is running opens in that window instead of starting a
//! second copy.
//!
//! The running copy listens on a loopback port and publishes the port and a random token in
//! `instance.json` in its data folder (readable by the user only, like the rest of it). A new
//! start that was given files sends them there and exits once the running copy says it took them;
//! when nobody answers (no copy running, or a stale file) it starts normally and publishes its own.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use serde_json::{Value, json};

/// The file in the data folder that names the running copy's port and token.
const FILE: &str = "instance.json";
/// The longest request line read: a list of paths.
const MAX_LINE: u64 = 256 * 1024;
/// How long a new start waits for the running copy.
const TIMEOUT: Duration = Duration::from_millis(1500);

fn path_in(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE)
}

/// Hands `files` to a running copy. `true` when it took them, so this start can end.
pub fn forward(data_dir: &Path, files: &[String]) -> bool {
    let Ok(text) = std::fs::read_to_string(path_in(data_dir)) else { return false };
    let Ok(info) = serde_json::from_str::<Value>(&text) else { return false };
    let (Some(port), Some(token)) = (info["port"].as_u64(), info["token"].as_str()) else { return false };
    let Ok(port) = u16::try_from(port) else { return false };
    let paths: Vec<String> =
        files.iter().map(|f| std::fs::canonicalize(f).map(|p| p.to_string_lossy().trim_start_matches(r"\\?\").to_string()).unwrap_or_else(|_| f.clone())).collect();
    let attempt = || -> std::io::Result<bool> {
        let mut stream = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), TIMEOUT)?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        let mut line = json!({"token": token, "open": paths}).to_string();
        line.push('\n');
        stream.write_all(line.as_bytes())?;
        let mut reply = String::new();
        BufReader::new(stream.take(64)).read_line(&mut reply)?;
        Ok(reply.trim() == "ok")
    };
    match attempt() {
        Ok(true) => {
            log::info!("handed {} file(s) to the running Maku Editor", files.len());
            true
        }
        Ok(false) | Err(_) => false,
    }
}

/// Listens for files from later starts and publishes how to reach this copy. Each request's paths
/// arrive on the receiver, and `wake` runs so the window picks them up.
pub fn serve(data_dir: &Path, wake: impl Fn() + Send + 'static) -> Option<Receiver<Vec<String>>> {
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).ok()?;
    let port = listener.local_addr().ok()?.port();
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).ok()?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let file = path_in(data_dir);
    let tmp = file.with_extension("json.tmp");
    let body = json!({"port": port, "token": token, "pid": std::process::id()}).to_string();
    if std::fs::write(&tmp, body).and_then(|()| std::fs::rename(&tmp, &file)).is_err() {
        log::warn!("single instance: could not write {}", file.display());
        return None;
    }
    let (tx, rx) = channel();
    let spawned = std::thread::Builder::new().name("maku-single-instance".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            if !take(stream, &token, &tx) {
                continue;
            }
            wake();
        }
    });
    spawned.ok().map(|_| rx)
}

/// Reads one request; sends its paths when the token matches. Whether paths were sent.
fn take(stream: TcpStream, token: &str, tx: &Sender<Vec<String>>) -> bool {
    let _ = stream.set_read_timeout(Some(TIMEOUT));
    let Ok(mut reply) = stream.try_clone() else { return false };
    let mut line = String::new();
    if BufReader::new(stream.take(MAX_LINE)).read_line(&mut line).is_err() {
        return false;
    }
    let Ok(request) = serde_json::from_str::<Value>(&line) else { return false };
    if !same(request["token"].as_str().unwrap_or_default(), token) {
        let _ = reply.write_all(b"refused\n");
        return false;
    }
    let paths: Vec<String> = request["open"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
    if paths.is_empty() || tx.send(paths).is_err() {
        let _ = reply.write_all(b"refused\n");
        return false;
    }
    let _ = reply.write_all(b"ok\n");
    true
}

/// Compares the tokens in time that does not depend on where they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_start_hands_its_files_to_the_running_copy_and_a_wrong_token_is_refused() {
        let dir = std::env::temp_dir().join(format!("maku-single-instance-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let rx = serve(&dir, || {}).expect("listening");
        assert!(forward(&dir, &["a.fcproj".to_string()]), "the running copy takes the file");
        let got = rx.recv_timeout(Duration::from_secs(2)).expect("paths arrive");
        assert!(got.iter().any(|p| p.ends_with("a.fcproj")), "{got:?}");
        // a stale or forged file: a different token is not taken
        let text = std::fs::read_to_string(path_in(&dir)).unwrap();
        let mut info: Value = serde_json::from_str(&text).unwrap();
        info["token"] = json!("0".repeat(64));
        std::fs::write(path_in(&dir), info.to_string()).unwrap();
        assert!(!forward(&dir, &["b.fcproj".to_string()]), "a wrong token is refused");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
