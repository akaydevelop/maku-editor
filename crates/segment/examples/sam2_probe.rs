//! Segments a drawn disc with SAM 2.1 and prints timings and the overlap with the true disc:
//! `cargo run -p filmcraft-segment --features sam2 --example sam2_probe -- <models dir> [cpu]`.
use std::time::Instant;

use filmcraft_segment::sam2::Sam2;
use filmcraft_segment::{Label, MASK_SIDE, Point, prompts};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(args.next().ok_or("models dir")?);
    let gpu = args.next().as_deref() != Some("cpu");
    let t = Instant::now();
    let mut sam = if dir.join(filmcraft_segment::catalog::ENCODER).is_file() {
        Sam2::load_from_dir(&dir, gpu)?
    } else {
        Sam2::load(&dir, gpu)?
    };
    println!("load {:?} on {} ({})", t.elapsed(), sam.device().name(), sam.backend());

    let (w, h) = (640usize, 360usize);
    let (cx, cy, r) = (400.0f32, 170.0f32, 80.0f32);
    let mut rgba = vec![0u8; w * h * 4];
    let mut seed = 7u32;
    for y in 0..h {
        for x in 0..w {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (seed >> 24) as u8 / 4;
            let inside = (x as f32 - cx).hypot(y as f32 - cy) < r;
            let px = if inside { [230, 60, 90] } else { [30 + noise, 70 + noise, 160 + noise] };
            rgba[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&[px[0], px[1], px[2], 255]);
        }
    }
    let truth: Vec<f32> = (0..MASK_SIDE * MASK_SIDE)
        .map(|i| {
            let x = (i % MASK_SIDE) as f32 + 0.5;
            let y = (i / MASK_SIDE) as f32 + 0.5;
            let d = (x * w as f32 / MASK_SIDE as f32 - cx).hypot(y * h as f32 / MASK_SIDE as f32 - cy);
            if d < r { 1.0 } else { 0.0 }
        })
        .collect();

    for k in 0..3 {
        let t = Instant::now();
        let emb = sam.encode(w, h, &rgba)?;
        let te = t.elapsed();
        let t = Instant::now();
        let click = [Point { x: cx / w as f32, y: cy / h as f32, label: Label::Foreground }];
        let cands = sam.decode(&emb, &click)?;
        let td = t.elapsed();
        let best = prompts::pick(&cands, None, &click).ok_or("no candidate")?;
        println!(
            "run {k}: encode {te:?} decode {td:?} iou {:.3} scores {:?}",
            iou(&cands[best].logits, &truth),
            cands.iter().map(|c| c.score).collect::<Vec<_>>()
        );
        if k == 2 {
            let carried = prompts::from_previous(&truth);
            let cands = sam.decode(&emb, &carried)?;
            let best = prompts::pick(&cands, Some(&truth), &carried).ok_or("no candidate")?;
            println!("carried prompts ({} points incl. box): iou {:.3}", carried.len(), iou(&cands[best].logits, &truth));
        }
    }
    Ok(())
}

fn iou(logits: &[f32], truth: &[f32]) -> f32 {
    let (mut both, mut either) = (0u32, 0u32);
    for (&l, &t) in logits.iter().zip(truth) {
        both += u32::from(l > 0.0 && t > 0.5);
        either += u32::from(l > 0.0 || t > 0.5);
    }
    both as f32 / either.max(1) as f32
}
