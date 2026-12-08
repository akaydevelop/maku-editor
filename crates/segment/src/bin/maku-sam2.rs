//! `maku-sam2`: the helper process that runs SAM 2.1 for Maku Editor's Roto Matte.
//!
//! `maku-sam2 --models <models dir> [--cpu]`, then the pipe protocol in
//! `filmcraft_segment::protocol` on stdin/stdout. The editor starts and stops it; it is not
//! meant to be run by hand.

use std::io::{BufReader, BufWriter, Write};
use std::path::PathBuf;

use filmcraft_segment::MASK_SIDE;
use filmcraft_segment::protocol::{self, FAILED, OK, Reply};
use filmcraft_segment::sam2::Sam2;

fn main() {
    let mut models: Option<PathBuf> = None;
    let mut cpu = false;
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--models") => models = args.next().map(PathBuf::from),
            Some("--cpu") => cpu = true,
            _ => {}
        }
    }
    let stdout = std::io::stdout();
    let mut tx = BufWriter::new(stdout.lock());
    let Some(models) = models else {
        let _ = protocol::write_text(&mut tx, FAILED, "usage: maku-sam2 --models <dir> [--cpu]");
        std::process::exit(2);
    };
    let mut sam = match Sam2::load(&models, !cpu) {
        Ok(s) => s,
        Err(e) => {
            let _ = protocol::write_text(&mut tx, FAILED, &e.to_string());
            std::process::exit(1);
        }
    };
    if protocol::write_text(&mut tx, OK, sam.device().name()).is_err() {
        return;
    }
    let stdin = std::io::stdin();
    let mut rx = BufReader::new(stdin.lock());
    loop {
        let req = match protocol::read_request(&mut rx) {
            Ok(Some(r)) => r,
            Ok(None) => return,
            Err(e) => {
                let _ = protocol::write_reply(&mut tx, &Reply::Failed(e.to_string()));
                return;
            }
        };
        let reply = match sam.encode(req.w as usize, req.h as usize, &req.rgba8).and_then(|emb| sam.segment(&emb, &req.points, req.previous.as_deref())) {
            Ok(None) => Reply::Absent,
            Ok(Some(c)) => Reply::Mask { side: MASK_SIDE as u32, probs: c.logits.iter().map(|&l| 1.0 / (1.0 + (-l).exp())).collect() },
            Err(e) => Reply::Failed(e.to_string()),
        };
        if protocol::write_reply(&mut tx, &reply).is_err() {
            return;
        }
        let _ = tx.flush();
    }
}
