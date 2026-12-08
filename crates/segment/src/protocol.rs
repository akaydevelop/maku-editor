//! The pipe protocol between the editor and the `maku-sam2` helper process.
//!
//! The model runs in its own process so the editor never links ONNX Runtime: a GPU driver fault
//! or a missing runtime library takes down the helper, not the editor, and the editor keeps its
//! static C runtime. Messages are little-endian and length-prefixed.
//!
//! - Hello (helper → editor, once at start): status byte, then the device name (`GPU`/`CPU`) or
//!   an error message as a string.
//! - Request (editor → helper): op byte. [`OP_QUIT`] ends the helper. [`OP_SEGMENT`] is followed
//!   by the frame (`u32` width, `u32` height, RGBA8 bytes), the point prompts (`u32` count, then
//!   `f32` x, `f32` y, `u8` label each) and an optional previous matte (`u8` flag, then
//!   [`MASK_SIDE`]² `f32`).
//! - Reply (helper → editor): status byte. [`OK`] is followed by `u32` side and side² `f32`
//!   foreground probabilities; [`ABSENT`] means the object is not in the frame; [`FAILED`] is
//!   followed by a string.

use std::io::{self, Read, Write};

use crate::{Label, MASK_SIDE, Point};

pub const OP_QUIT: u8 = 0;
pub const OP_SEGMENT: u8 = 1;
pub const OK: u8 = 0;
pub const ABSENT: u8 = 1;
pub const FAILED: u8 = 2;

/// Largest frame side the helper accepts (the editor sends at most ~1k wide).
pub const MAX_SIDE: u32 = 8192;
/// Most point prompts in one request.
pub const MAX_POINTS: u32 = 256;
/// Longest string in a message.
const MAX_TEXT: u32 = 64 * 1024;

/// A segmentation request.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub w: u32,
    pub h: u32,
    pub rgba8: Vec<u8>,
    pub points: Vec<Point>,
    pub previous: Option<Vec<f32>>,
}

/// A helper's answer.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    Mask { side: u32, probs: Vec<f32> },
    Absent,
    Failed(String),
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

fn read_u8(r: &mut impl Read) -> io::Result<u8> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b)?;
    Ok(b[0])
}

fn read_u32(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn read_f32s(r: &mut impl Read, n: usize) -> io::Result<Vec<f32>> {
    let mut bytes = vec![0u8; n * 4];
    r.read_exact(&mut bytes)?;
    Ok(bytes.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect())
}

fn put_f32s(buf: &mut Vec<u8>, v: &[f32]) {
    buf.reserve(v.len() * 4);
    for x in v {
        buf.extend_from_slice(&x.to_le_bytes());
    }
}

pub fn write_text(w: &mut impl Write, status: u8, text: &str) -> io::Result<()> {
    let bytes = text.as_bytes();
    let len = bytes.len().min(MAX_TEXT as usize);
    let mut buf = Vec::with_capacity(5 + len);
    buf.push(status);
    buf.extend_from_slice(&(len as u32).to_le_bytes());
    buf.extend_from_slice(&bytes[..len]);
    w.write_all(&buf)?;
    w.flush()
}

fn read_string(r: &mut impl Read) -> io::Result<String> {
    let len = read_u32(r)?;
    if len > MAX_TEXT {
        return Err(bad("text too long"));
    }
    let mut b = vec![0u8; len as usize];
    r.read_exact(&mut b)?;
    Ok(String::from_utf8_lossy(&b).into_owned())
}

/// The helper's hello: `Ok(device)` or `Err(why it could not start)`.
pub fn read_hello(r: &mut impl Read) -> io::Result<Result<String, String>> {
    let status = read_u8(r)?;
    let text = read_string(r)?;
    Ok(if status == OK { Ok(text) } else { Err(text) })
}

fn label_from(code: u8) -> io::Result<Label> {
    Ok(match code {
        0 => Label::Background,
        1 => Label::Foreground,
        2 => Label::BoxTopLeft,
        3 => Label::BoxBottomRight,
        _ => return Err(bad("unknown point label")),
    })
}

pub fn write_request(w: &mut impl Write, req: &Request) -> io::Result<()> {
    let mut buf = Vec::with_capacity(16 + req.rgba8.len() + req.points.len() * 9 + MASK_SIDE * MASK_SIDE * 4);
    buf.push(OP_SEGMENT);
    buf.extend_from_slice(&req.w.to_le_bytes());
    buf.extend_from_slice(&req.h.to_le_bytes());
    buf.extend_from_slice(&req.rgba8);
    buf.extend_from_slice(&(req.points.len() as u32).to_le_bytes());
    for p in &req.points {
        buf.extend_from_slice(&p.x.to_le_bytes());
        buf.extend_from_slice(&p.y.to_le_bytes());
        buf.push(p.label.code() as u8);
    }
    match &req.previous {
        Some(g) => {
            buf.push(1);
            put_f32s(&mut buf, g);
        }
        None => buf.push(0),
    }
    w.write_all(&buf)?;
    w.flush()
}

pub fn write_quit(w: &mut impl Write) -> io::Result<()> {
    w.write_all(&[OP_QUIT])?;
    w.flush()
}

/// Read one request; `Ok(None)` on [`OP_QUIT`] or a closed pipe.
pub fn read_request(r: &mut impl Read) -> io::Result<Option<Request>> {
    let op = match read_u8(r) {
        Ok(op) => op,
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    };
    match op {
        OP_QUIT => return Ok(None),
        OP_SEGMENT => {}
        _ => return Err(bad("unknown request")),
    }
    let (w, h) = (read_u32(r)?, read_u32(r)?);
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err(bad("frame size out of range"));
    }
    let mut rgba8 = vec![0u8; w as usize * h as usize * 4];
    r.read_exact(&mut rgba8)?;
    let n = read_u32(r)?;
    if n > MAX_POINTS {
        return Err(bad("too many points"));
    }
    let mut points = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let x = f32::from_le_bytes({
            let mut b = [0u8; 4];
            r.read_exact(&mut b)?;
            b
        });
        let y = f32::from_le_bytes({
            let mut b = [0u8; 4];
            r.read_exact(&mut b)?;
            b
        });
        points.push(Point { x, y, label: label_from(read_u8(r)?)? });
    }
    let previous = if read_u8(r)? == 1 { Some(read_f32s(r, MASK_SIDE * MASK_SIDE)?) } else { None };
    Ok(Some(Request { w, h, rgba8, points, previous }))
}

pub fn write_reply(w: &mut impl Write, reply: &Reply) -> io::Result<()> {
    match reply {
        Reply::Mask { side, probs } => {
            let mut buf = Vec::with_capacity(5 + probs.len() * 4);
            buf.push(OK);
            buf.extend_from_slice(&side.to_le_bytes());
            put_f32s(&mut buf, probs);
            w.write_all(&buf)?;
            w.flush()
        }
        Reply::Absent => {
            w.write_all(&[ABSENT])?;
            w.flush()
        }
        Reply::Failed(msg) => write_text(w, FAILED, msg),
    }
}

pub fn read_reply(r: &mut impl Read) -> io::Result<Reply> {
    match read_u8(r)? {
        OK => {
            let side = read_u32(r)?;
            if side == 0 || side > 4096 {
                return Err(bad("mask side out of range"));
            }
            Ok(Reply::Mask { side, probs: read_f32s(r, side as usize * side as usize)? })
        }
        ABSENT => Ok(Reply::Absent),
        FAILED => Ok(Reply::Failed(read_string(r)?)),
        _ => Err(bad("unknown reply")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_and_replies_survive_the_pipe() {
        let req = Request {
            w: 3,
            h: 2,
            rgba8: (0..24).collect(),
            points: vec![Point { x: 0.25, y: 0.5, label: Label::Foreground }, Point { x: 0.9, y: 0.1, label: Label::BoxBottomRight }],
            previous: Some(vec![0.5; MASK_SIDE * MASK_SIDE]),
        };
        let mut pipe = Vec::new();
        write_request(&mut pipe, &req).unwrap();
        write_quit(&mut pipe).unwrap();
        let mut r = pipe.as_slice();
        assert_eq!(read_request(&mut r).unwrap(), Some(req));
        assert_eq!(read_request(&mut r).unwrap(), None);

        for reply in [Reply::Mask { side: 2, probs: vec![0.0, 0.25, 0.5, 1.0] }, Reply::Absent, Reply::Failed("no GPU".into())] {
            let mut pipe = Vec::new();
            write_reply(&mut pipe, &reply).unwrap();
            assert_eq!(read_reply(&mut pipe.as_slice()).unwrap(), reply);
        }
    }

    #[test]
    fn a_hostile_request_is_refused_not_allocated() {
        let mut pipe = vec![OP_SEGMENT];
        pipe.extend_from_slice(&u32::MAX.to_le_bytes());
        pipe.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(read_request(&mut pipe.as_slice()).is_err());
        assert!(read_reply(&mut [OK, 0xFF, 0xFF, 0xFF, 0xFF].as_slice()).is_err());
    }
}
