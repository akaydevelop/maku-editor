//! `maku-sam2`: the helper process that runs SAM 2.1 for Maku Editor's Roto Matte.
//!
//! `maku-sam2 --models <models dir> [--cpu]`, then the pipe protocol in
//! `filmcraft_segment::protocol` on stdin/stdout. The editor starts and stops it; it is not
//! meant to be run by hand.

use std::io::{BufReader, BufWriter, Write};
use std::path::PathBuf;

use filmcraft_segment::MASK_SIDE;
use filmcraft_segment::protocol::{self, FAILED, OK, Reply};
use filmcraft_segment::sam2::{Embeddings, Sam2};

struct CachedFrame {
    w: u32,
    h: u32,
    rgba8: Vec<u8>,
    emb: Embeddings,
}

fn main() {
    let mut models: Option<PathBuf> = None;
    let mut model_dir: Option<PathBuf> = None;
    let mut cpu = false;
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--models") => models = args.next().map(PathBuf::from),
            Some("--model-dir") => model_dir = args.next().map(PathBuf::from),
            Some("--cpu") => cpu = true,
            _ => {}
        }
    }
    let stdout = std::io::stdout();
    let mut tx = BufWriter::new(stdout.lock());
    let mut sam = match (model_dir, models) {
        (Some(dir), _) => match Sam2::load_from_dir(&dir, !cpu) {
            Ok(s) => s,
            Err(e) => {
                let _ = protocol::write_text(&mut tx, FAILED, &e.to_string());
                std::process::exit(1);
            }
        },
        (None, Some(models)) => match Sam2::load(&models, !cpu) {
            Ok(s) => s,
            Err(e) => {
                let _ = protocol::write_text(&mut tx, FAILED, &e.to_string());
                std::process::exit(1);
            }
        },
        (None, None) => {
            let _ = protocol::write_text(&mut tx, FAILED, "usage: maku-sam2 --models <dir> [--cpu]");
            std::process::exit(2);
        }
    };
    if protocol::write_text(&mut tx, OK, sam.device().name()).is_err() {
        return;
    }
    let stdin = std::io::stdin();
    let mut rx = BufReader::new(stdin.lock());
    // Cache the most recently encoded frame so painting multiple strokes on the same frame
    // skips the heavy vision encoder completely (~10x faster interactive brushing).
    let mut cached: Option<CachedFrame> = None;
    loop {
        let req = match protocol::read_request(&mut rx) {
            Ok(Some(r)) => r,
            Ok(None) => return,
            Err(e) => {
                let _ = protocol::write_reply(&mut tx, &Reply::Failed(e.to_string()));
                return;
            }
        };
        let same_frame = cached
            .as_ref()
            .is_some_and(|c| c.w == req.w && c.h == req.h && c.rgba8 == req.rgba8);
        if !same_frame {
            match sam.encode(req.w as usize, req.h as usize, &req.rgba8) {
                Ok(emb) => {
                    cached = Some(CachedFrame { w: req.w, h: req.h, rgba8: req.rgba8, emb });
                }
                Err(e) => {
                    if protocol::write_reply(&mut tx, &Reply::Failed(e.to_string())).is_err() {
                        return;
                    }
                    let _ = tx.flush();
                    continue;
                }
            }
        }
        let reply = match cached.as_ref().map(|c| sam.segment(&c.emb, &req.points, req.previous.as_deref())) {
            Some(Ok(None)) | None => Reply::Absent,
            Some(Ok(Some(c))) => Reply::Mask { side: MASK_SIDE as u32, probs: c.logits.iter().map(|&l| 1.0 / (1.0 + (-l).exp())).collect() },
            Some(Err(e)) => Reply::Failed(e.to_string()),
        };
        if protocol::write_reply(&mut tx, &reply).is_err() {
            return;
        }
        let _ = tx.flush();
    }
}
