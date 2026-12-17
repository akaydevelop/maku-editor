fn mask_pt(pt_base: u32, idx: u32) -> vec2<f32> {
    let t = aux_at(pt_base + (idx >> 1u));
    return select(t.zw, t.xy, (idx & 1u) == 0u);
}

fn mask_falloff(s: f32, feather: f32) -> f32 {
    let w = max(feather, 1.0);
    let uu = clamp(s / w + 0.5, 0.0, 1.0);
    let sm = uu * uu * (3.0 - 2.0 * uu);
    return uu + (sm - uu) * min(feather, 1.0);
}

fn mask_mode_start(mode: u32) -> f32 {
    if mode == 2u || mode == 3u || mode == 5u {
        return 1.0;
    }
    return 0.0;
}

fn mask_combine(mode: u32, a: f32, m: f32) -> f32 {
    switch mode {
        case 1u: { return a + m - a * m; }
        case 2u: { return a * (1.0 - m); }
        case 3u: { return a * m; }
        case 4u: { return max(a, m); }
        case 5u: { return min(a, m); }
        case 6u: { return a + m - 2.0 * a * m; }
        default: { return a; }
    }
}

fn mask_seg_dist2(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let d = b - a;
    let q = p - a;
    let l2 = dot(d, d);
    var tt = 0.0;
    if l2 > 0.0 {
        tt = clamp(dot(q, d) / l2, 0.0, 1.0);
    }
    let e = q - d * tt;
    return dot(e, e);
}

fn pixel(op: u32, p: vec2<i32>) -> vec4<f32> {
    let s = size();
    let pc = vec2<f32>(p) + 0.5;
    switch op {
        case OP_GRADIENT_WIPE: {
            // Gradient Wipe by the layer's own display luma, `wipe_alpha`. p0.xy = (completion,
            // softness), i1.x = invert
            let o = ld(p);
            var g = linear_to_srgb1(clamp(luma709(o.rgb), 0.0, 1.0));
            if u.i1.x != 0u {
                g = 1.0 - g;
            }
            let c = u.p0.x; let soft = u.p0.y;
            var a = 0.0;
            if soft <= 1e-4 {
                a = select(0.0, 1.0, c <= 0.0 || g >= c);
            } else {
                let t = c * (1.0 + soft);
                a = clamp((g - t + soft) / soft, 0.0, 1.0);
            }
            return o * a;
        }
        case OP_BLOCK_DISSOLVE: {
            // `vfx::BlockDissolve::apply`. p0 = (completion, block w, h, feather), i1.x = soft
            let o = ld(p);
            let c = u.p0.x; let fe = u.p0.w;
            if c >= 1.0 {
                return o * 0.0;
            }
            let r = hash01_u(i32(f32(p.x) / u.p0.y), i32(f32(p.y) / u.p0.z), 0, vec2(41u, 0u));
            var a = select(0.0, 1.0, r >= c);
            if u.i1.x != 0u && fe > 0.0 {
                a = smoothstep_fx(c - fe, c + fe, r);
            }
            if a < 1.0 {
                return o * a;
            }
            return o;
        }
        case OP_LINEAR_WIPE: {
            // `vfx::LinearWipe::apply` with `wipe_alpha`. p0 = (completion, direction, low end),
            // p1.xy = (extent, softness)
            let g = (pc.x * u.p0.y + pc.y * u.p0.z - u.p0.w) / u.p1.x;
            let c = u.p0.x; let soft = u.p1.y;
            var a = 0.0;
            if soft <= 1e-4 {
                a = select(0.0, 1.0, c <= 0.0 || g >= c);
            } else {
                let t = c * (1.0 + soft);
                a = clamp((g - t + soft) / soft, 0.0, 1.0);
            }
            return ld(p) * a;
        }
        case OP_MASK_ALPHA: {
            let count = u.i1.x;
            let pt_base = u.i1.y;
            let orig = ld(p);
            if count == 0u {
                return orig;
            }
            let h0 = aux_at(0u);
            var acc = mask_mode_start(bitcast<u32>(h0.z));
            for (var mi = 0u; mi < count; mi++) {
                let h = aux_at(mi * 2u);
                let pf = aux_at(mi * 2u + 1u);
                let start = bitcast<u32>(h.x);
                let mlen = bitcast<u32>(h.y);
                let mode = bitcast<u32>(h.z);
                let inv = bitcast<u32>(h.w);
                let feather = pf.x; let expan = pf.y; let op_m = pf.z;
                let band = abs(expan) + max(feather, 1.0) * 0.5 + 1.0;
                var sd = -band;
                if mlen >= 3u {
                    var wind = 0;
                    var d2 = band * band;
                    for (var i = 0u; i < mlen; i++) {
                        let a = mask_pt(pt_base, start + i);
                        let c = mask_pt(pt_base, start + ((i + 1u) % mlen));
                        if (a.y <= pc.y) != (c.y <= pc.y) {
                            let tt = (pc.y - a.y) / (c.y - a.y);
                            if a.x + (c.x - a.x) * tt < pc.x {
                                if c.y > a.y { wind += 1; } else { wind -= 1; }
                            }
                        }
                        d2 = min(d2, mask_seg_dist2(pc, a, c));
                    }
                    let d = sqrt(d2);
                    sd = select(-d, d, wind != 0);
                }
                let cov = mask_falloff(sd + expan, feather);
                let mv = select(op_m * cov, op_m * (1.0 - cov), inv != 0u);
                acc = clamp(mask_combine(mode, acc, mv), 0.0, 1.0);
            }
            return orig * acc;
        }
        default: { return ld(p); }
    }
}
