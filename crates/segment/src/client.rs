//! The editor's side of the `maku-sam2` helper process: start it, send frames, read mattes.

use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use crate::protocol::{self, Reply, Request};
use crate::{Point, SegmentError};

/// File name of the helper (next to the editor's executable).
pub const HELPER: &str = "maku-sam2";

/// Where the helper is: next to the running executable.
pub fn helper_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let p = exe.with_file_name(format!("{HELPER}{}", std::env::consts::EXE_SUFFIX));
    p.is_file().then_some(p)
}

/// A running helper with the model loaded.
pub struct Helper {
    child: Child,
    tx: BufWriter<ChildStdin>,
    rx: BufReader<ChildStdout>,
    device: String,
}

fn io(e: std::io::Error) -> SegmentError {
    SegmentError::Runtime(format!("the SAM 2.1 helper stopped: {e}"))
}

impl Helper {
    /// Start `exe` on `models_dir` and wait for it to load the model. `cpu` keeps it off the GPU.
    pub fn start(exe: &Path, models_dir: &Path, cpu: bool) -> Result<Self, SegmentError> {
        let mut cmd = Command::new(exe);
        cmd.arg("--models").arg(models_dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        if cpu {
            cmd.arg("--cpu");
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW: the helper is a console program; it must not flash a console.
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd.spawn().map_err(|e| SegmentError::Runtime(format!("could not start the SAM 2.1 helper: {e}")))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            return Err(SegmentError::Runtime("the SAM 2.1 helper has no pipes".into()));
        };
        let mut rx = BufReader::new(stdout);
        let hello = protocol::read_hello(&mut rx);
        let device = match hello {
            Ok(Ok(device)) => device,
            Ok(Err(why)) => {
                let _ = child.wait();
                return Err(SegmentError::Runtime(why));
            }
            Err(e) => {
                let _ = child.kill();
                let code = child.wait().ok().and_then(|s| s.code());
                return Err(SegmentError::Runtime(match code {
                    // STATUS_DLL_NOT_FOUND / STATUS_ENTRYPOINT_NOT_FOUND: an old or missing C++ runtime.
                    Some(-1073741515) | Some(-1073741511) => "the SAM 2.1 helper needs the current Microsoft Visual C++ Redistributable (x64)".to_string(),
                    Some(c) => format!("the SAM 2.1 helper exited while starting (code {c})"),
                    None => format!("the SAM 2.1 helper failed while starting: {e}"),
                }));
            }
        };
        Ok(Self { child, tx: BufWriter::new(stdin), rx, device })
    }

    /// `GPU` or `CPU`.
    pub fn device(&self) -> &str {
        &self.device
    }

    /// Segment one frame. `Ok(None)` means SAM says the object is not in it.
    pub fn segment(&mut self, w: u32, h: u32, rgba8: &[u8], points: &[Point], previous: Option<&[f32]>) -> Result<Option<(usize, Vec<f32>)>, SegmentError> {
        let req = Request { w, h, rgba8: rgba8.to_vec(), points: points.to_vec(), previous: previous.map(<[f32]>::to_vec) };
        protocol::write_request(&mut self.tx, &req).map_err(io)?;
        match protocol::read_reply(&mut self.rx).map_err(io)? {
            Reply::Mask { side, probs } => Ok(Some((side as usize, probs))),
            Reply::Absent => Ok(None),
            Reply::Failed(msg) => Err(SegmentError::Runtime(msg)),
        }
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = protocol::write_quit(&mut self.tx);
        // Give it a moment to exit cleanly, then make sure it is gone.
        for _ in 0..20 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
