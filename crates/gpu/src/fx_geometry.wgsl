// Turbulent Displace's noise for channel `ch`: p1 = (complexity, evolution shift), i1.zw = seed
fn turb_n(x: f32, y: f32, ch: f32) -> f32 {
    return fbm(x + u.p1.y + ch * 31.7, y + u.p1.z, u.p1.w + ch * 3.1, u.p1.x, u.i1.zw);
}

fn turb_edge(d: f32, len: f32) -> f32 {
    return smoothstep_fx(1.0, max(len * 0.1, 2.0), d);
}

// One output pixel of every op but the running-sum box blur.
fn sample_edges(x: f32, y: f32, edges: u32) -> vec4<f32> {
    let s = vec2<f32>(size());
    switch edges {
        case 0u: { return sample_bilinear(x, y); }
        case 1u: { return sample_clamped(x, y); }
        case 2u: { return sample_clamped(rem_euclid(x, s.x), rem_euclid(y, s.y)); }
        default: {
            let px = rem_euclid(x, 2.0 * s.x);
            let py = rem_euclid(y, 2.0 * s.y);
            let mx = select(2.0 * s.x - px, px, px < s.x);
            let my = select(2.0 * s.y - py, py, py < s.y);
            return sample_clamped(mx, my);
        }
    }
}

fn pixel(op: u32, p: vec2<i32>) -> vec4<f32> {
    let s = size();
    let pc = vec2<f32>(p) + 0.5;
    switch op {
        case OP_CROP: {
            let x0 = u.p0.x; let x1 = u.p0.y; let y0 = u.p0.z; let y1 = u.p0.w; let fe = u.p1.x;
            let d = min(min(pc.x - x0, x1 - pc.x), min(pc.y - y0, y1 - pc.y));
            var a: f32;
            if fe > 0.0 {
                a = clamp(d / fe, 0.0, 1.0);
            } else {
                a = clamp(d + 0.5, 0.0, 1.0);
            }
            let o = ld(p);
            return select(o, o * a, a < 1.0);
        }
        case OP_RESAMPLE: {
            // inverse map p0 = (a b c d), p1 = (e f opacity valid), p2 = (sw sh 0 0); rect i1 = x0 x1 y0 y1
            if u.p1.w == 0.0 || u32(p.x) < u.i1.x || u32(p.x) >= u.i1.y || u32(p.y) < u.i1.z || u32(p.y) >= u.i1.w {
                return vec4(0.0);
            }
            let sr = vec2<i32>(i32(u.p2.x), i32(u.p2.y));
            let m0 = u.p0; let m1 = u.p1;
            let uu = m0.x * pc.x + m0.z * pc.y + m1.x;
            let vv = m0.y * pc.x + m0.w * pc.y + m1.y;
            if uu < -1.0 || vv < -1.0 || uu > f32(sr.x) + 1.0 || vv > f32(sr.y) + 1.0 {
                return vec4(0.0);
            }
            return sample_bilinear_in(uu, vv, sr) * m1.z;
        }
        case OP_MOTION_RESAMPLE: {
            // i1 = (count, sw, sh, 0); aux holds 3 texels per sample k in row 0:
            // (3k+0): (a, b, c, d), (3k+1): (e, f, opacity, valid), (3k+2): (x0, x1, y0, y1)
            let count = u.i1.x;
            if count == 0u {
                return vec4(0.0);
            }
            let sr = vec2<i32>(i32(u.i1.y), i32(u.i1.z));
            let px = f32(p.x);
            let py = f32(p.y);
            var acc = vec4(0.0);
            for (var k = 0u; k < count; k++) {
                let base = i32(k * 3u);
                let m1 = textureLoad(aux, vec2(base + 1, 0), 0);
                if m1.w == 0.0 {
                    continue;
                }
                let rc = textureLoad(aux, vec2(base + 2, 0), 0);
                if px < rc.x || px >= rc.y || py < rc.z || py >= rc.w {
                    continue;
                }
                let m0 = textureLoad(aux, vec2(base, 0), 0);
                let uu = m0.x * pc.x + m0.z * pc.y + m1.x;
                let vv = m0.y * pc.x + m0.w * pc.y + m1.y;
                if uu < -1.0 || vv < -1.0 || uu > f32(sr.x) + 1.0 || vv > f32(sr.y) + 1.0 {
                    continue;
                }
                acc += sample_bilinear_in(uu, vv, sr) * m1.z;
            }
            return acc / f32(count);
        }
        case OP_HFLIP: {
            return ld(vec2(s.x - 1 - p.x, p.y));
        }
        case OP_WARP: {
            // `gpufx::WarpMap::map`, then `Image::sample_bilinear`; i1.x picks the map
            var q = pc;
            switch u.i1.x {
                case 0u: {
                    // Twirl: p0 = (centre, angle, radius)
                    let d = pc - u.p0.xy;
                    let r = length(d);
                    if r < u.p0.w {
                        let k = 1.0 - r / u.p0.w;
                        let a = u.p0.z * k * k;
                        let sn = sin(a); let cs = cos(a);
                        q = u.p0.xy + vec2(d.x * cs - d.y * sn, d.x * sn + d.y * cs);
                    }
                }
                case 1u: {
                    // Wave Warp: p0 = (height, width, phase in cycles, ux), p1.x = uy
                    let uv = vec2(u.p0.w, u.p1.x);
                    let t = fract(dot(pc, uv) / u.p0.y - u.p0.z);
                    let off = u.p0.x * sin(t * 6.283185307179586);
                    q = pc + vec2(-uv.y * off, uv.x * off);
                }
                case 2u: {
                    // Lens Distortion: p0 = (k, centre, norm)
                    let d = (pc - u.p0.yz) / u.p0.w;
                    let sc = 1.0 - u.p0.x * dot(d, d);
                    q = u.p0.yz + d * sc * u.p0.w;
                }
                default: {
                    // Spherize: p0 = (centre, radius)
                    let d = pc - u.p0.xy;
                    let r = length(d);
                    if r < u.p0.z && r >= 1e-9 {
                        let n = r / u.p0.z;
                        q = u.p0.xy + d * (1.0 - 0.5 * sqrt(1.0 - n * n));
                    }
                }
            }
            return sample_bilinear(q.x, q.y);
        }
        case OP_TURBULENT: {
            // `vfx::Turbulent::map`, then `Image::sample_bilinear`. p0 = (amount, size, offset),
            // p2.xy = image size, i1 = (kind, pinning, seed)
            let size = u.p0.y;
            let uu = pc.x / size + u.p0.z;
            let vv = pc.y / size + u.p0.w;
            let kind = u.i1.x;
            var d = vec2(0.0);
            switch kind {
                case 0u, 3u: { d = vec2(turb_n(uu, vv, 0.0), turb_n(uu, vv, 1.0)); }
                case 1u, 2u, 4u, 5u: {
                    let eps = 0.05;
                    let gx = (turb_n(uu + eps, vv, 0.0) - turb_n(uu - eps, vv, 0.0)) / (2.0 * eps);
                    let gy = (turb_n(uu, vv + eps, 0.0) - turb_n(uu, vv - eps, 0.0)) / (2.0 * eps);
                    if kind == 1u || kind == 4u {
                        d = vec2(gx * 0.3, gy * 0.3);
                    } else {
                        d = vec2(-gy * 0.3, gx * 0.3);
                    }
                }
                case 6u: { d = vec2(0.0, turb_n(uu, vv, 0.0)); }
                case 7u: { d = vec2(turb_n(uu, vv, 0.0), 0.0); }
                default: {
                    let q = turb_n(uu, vv, 0.0);
                    d = vec2(q, q);
                }
            }
            let w = u.p2.x; let h = u.p2.y;
            var k = 1.0;
            switch u.i1.y {
                case 1u: { k = min(turb_edge(min(pc.x, w - pc.x), w), turb_edge(min(pc.y, h - pc.y), h)); }
                case 2u: { k = turb_edge(min(pc.x, w - pc.x), w); }
                case 3u: { k = turb_edge(min(pc.y, h - pc.y), h); }
                default: {}
            }
            return sample_bilinear(pc.x - d.x * u.p0.x * k, pc.y - d.y * u.p0.x * k);
        }
        case OP_MAGNIFY: {
            // `vfx::Magnify::apply`. p0 = (centre, magnification, size), p1.xy = (feather,
            // opacity), i1 = (square, blend mode)
            let d2 = pc - u.p0.xy;
            var d = length(d2);
            if u.i1.x != 0u {
                d = max(abs(d2.x), abs(d2.y));
            }
            let r = u.p0.w; let fe = u.p1.x;
            var k = clamp(r - d + 0.5, 0.0, 1.0);
            if fe > 0.0 {
                k = clamp((r - d) / fe, 0.0, 1.0);
            }
            k *= u.p1.y;
            let o = ld(p);
            if k <= 0.0 {
                return o;
            }
            let q = u.p0.xy + d2 / u.p0.z;
            let s = sample_bilinear(q.x, q.y);
            let mixed = blend_simple(u.i1.y, unpremul(o), unpremul(s));
            let res = vec4(mixed * s.a, s.a);
            return o + (res - o) * k;
        }
        case OP_VFLIP: {
            return ld(vec2(p.x, s.y - 1 - p.y));
        }
        case OP_MIRROR: {
            let c = u.p0.xy; let nrm = u.p0.zw;
            let d = (pc.x - c.x) * nrm.x + (pc.y - c.y) * nrm.y;
            if d > 0.0 {
                return sample_bilinear(pc.x - 2.0 * d * nrm.x, pc.y - 2.0 * d * nrm.y);
            }
            return ld(p);
        }
        case OP_OFFSET: {
            let w = f32(s.x); let h = f32(s.y);
            // dx, dy in 0..w / 0..h, so the shifted coordinate is within (-w, w + 0.5)
            var uu = pc.x - u.p0.x;
            var vv = pc.y - u.p0.y;
            if uu < 0.0 { uu += w; }
            if uu >= w { uu -= w; }
            if vv < 0.0 { vv += h; }
            if vv >= h { vv -= h; }
            let q = sample_clamped(uu, vv);
            let o = ld(p);
            return q + (o - q) * u.p0.z;
        }
        case OP_HOMOGRAPHY: {
            let denom = u.p1.z * pc.x + u.p1.w * pc.y + u.p2.x;
            if abs(denom) < 1e-6 {
                return vec4(0.0);
            }
            let uu = (u.p0.x * pc.x + u.p0.y * pc.y + u.p0.z) / denom;
            let vv = (u.p0.w * pc.x + u.p1.x * pc.y + u.p1.y) / denom;
            if u.i1.x != 0u {
                if uu < -1e-3 || vv < -1e-3 || uu > 1.0 + 1e-3 || vv > 1.0 + 1e-3 {
                    return vec4(0.0);
                }
                return sample_bilinear(uu * u.p2.y, vv * u.p2.z);
            }
            return sample_edges(uu, vv, u.i1.y);
        }
        case OP_SHUTTER_AFFINE: {
            let n = u.i1.x;
            let glitch = u.i1.y != 0u;
            let edges = u.i1.z;
            if n == 0u {
                return ld(p);
            }
            if !glitch {
                var acc = vec4(0.0);
                for (var i = 0u; i < n; i++) {
                    let r0 = aux_at(i * 2u);
                    let r1 = aux_at(i * 2u + 1u);
                    let uu = r0.x * pc.x + r0.y * pc.y + r0.z;
                    let vv = r1.x * pc.x + r1.y * pc.y + r1.z;
                    acc += sample_edges(uu, vv, edges) * r0.w;
                }
                return acc / f32(n);
            }
            let subframes = max(n / 3u, 1u);
            var acc = vec4(0.0);
            for (var i = 0u; i < subframes; i++) {
                let r0 = aux_at((i * 3u) * 2u); let r1 = aux_at((i * 3u) * 2u + 1u);
                let g0 = aux_at((i * 3u + 1u) * 2u); let g1 = aux_at((i * 3u + 1u) * 2u + 1u);
                let b0 = aux_at((i * 3u + 2u) * 2u); let b1 = aux_at((i * 3u + 2u) * 2u + 1u);
                let sr = sample_edges(r0.x * pc.x + r0.y * pc.y + r0.z, r1.x * pc.x + r1.y * pc.y + r1.z, edges);
                let sg = sample_edges(g0.x * pc.x + g0.y * pc.y + g0.z, g1.x * pc.x + g1.y * pc.y + g1.z, edges);
                let sb = sample_edges(b0.x * pc.x + b0.y * pc.y + b0.z, b1.x * pc.x + b1.y * pc.y + b1.z, edges);
                acc += vec4(sr.r, sg.g, sb.b, max(sg.a, max(sr.a, sb.a)));
            }
            return acc / f32(subframes);
        }
        case OP_FC_TURBULENCE: {
            let amount = u.p0.x;
            let sz = u.p0.y;
            let cplx = u.p0.z;
            let tau = u.p0.w;
            let ox = u.p1.x;
            let oy = u.p1.y;
            let seed = vec2<u32>(u.i1.w, bitcast<u32>(u.p1.z));
            let uu = pc.x / sz + ox;
            let vv = pc.y / sz + oy;
            var dx = fbm(uu, vv, tau, cplx, seed) * amount;
            var dy = fbm(uu + 31.7, vv - 17.3, tau, cplx, add64(seed, 1u)) * amount;
            if u.i1.x == 1u { dy = 0.0; }
            if u.i1.x == 2u { dx = 0.0; }
            let sw = f32(s.x); let sh = f32(s.y);
            let fall = max(sz, 8.0);
            let lr = smoothstep_fx(0.0, fall, min(pc.x, sw - pc.x));
            let tb = smoothstep_fx(0.0, fall, min(pc.y, sh - pc.y));
            var keep = 1.0;
            switch u.i1.y {
                case 1u: { keep = lr * tb; }
                case 2u: { keep = lr; }
                case 3u: { keep = tb; }
                default: {}
            }
            return sample_edges(pc.x + dx * keep, pc.y + dy * keep, u.i1.z);
        }
        case OP_FC_DISPLACE: {
            let mode = u.i1.x;
            let edges = u.i1.y;
            let seed = vec2<u32>(u.i1.z, u.i1.w);
            let mh = u.p0.x; let mv = u.p0.y; let sz = u.p0.z; let spd = u.p0.w; let tt = u.p1.x;
            var q = pc;
            switch mode {
                case 1u: {
                    let uu = pc.x / sz; let vv = pc.y / sz + tt * spd;
                    let lift = 0.4 + 0.6 * (1.0 - pc.y / f32(s.y));
                    q = vec2(pc.x + fbm(uu, vv, tt * 0.4, 3.0, seed) * mh * lift, pc.y + fbm(uu + 19.1, vv, tt * 0.4, 3.0, add64(seed, 1u)) * mv * lift);
                }
                case 2u: {
                    let tau = 6.28318530718;
                    let ph = tt * spd * tau;
                    let uu = pc.x / sz * tau; let vv = pc.y / sz * tau;
                    let dx = sin(vv + ph) * 0.7 + sin(uu * 0.37 + vv * 0.61 + ph * 1.3) * 0.3;
                    let dy = sin(uu + ph * 0.8) * 0.7 + sin(uu * 0.53 - vv * 0.29 + ph * 1.1) * 0.3;
                    q = vec2(pc.x + dx * mh, pc.y + dy * mv);
                }
                case 3u: {
                    let cell = max(sz / 30.0, 1.0);
                    let cx_ = i32(trunc(pc.x / cell)); let cy_ = i32(trunc(pc.y / cell));
                    let rx = hash01_u(cx_, cy_, 0, seed) * 2.0 - 1.0;
                    let ry = hash01_u(cx_, cy_, 1, seed) * 2.0 - 1.0;
                    q = vec2(pc.x + rx * mh, pc.y + ry * mv);
                }
                default: {
                    let band = max(sz / 4.0, 2.0);
                    let step_i = i32(floor(tt * max(spd, 0.01) * 6.0));
                    let b = i32(trunc(pc.y / band));
                    if hash01_u(b, step_i, 2, seed) > 0.7 {
                        let dx = (hash01_u(b, step_i, 3, seed) * 2.0 - 1.0) * mh;
                        let dy = (hash01_u(b, step_i, 4, seed) * 2.0 - 1.0) * mv * 0.2;
                        q = vec2(pc.x + dx, pc.y + dy);
                    }
                }
            }
            return sample_edges(q.x, q.y, edges);
        }
        default: { return ld(p); }
    }
}
