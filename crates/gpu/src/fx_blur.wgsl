// ---- Bokeh Blur works on the top-left `r` pixels of the textures (the halved image)

// `Image::get_clamped` within `r`
fn ld_in(p: vec2<i32>, r: vec2<i32>) -> vec4<f32> {
    return textureLoad(src, clamp(p, vec2(0), r - 1), 0);
}

// Bokeh Blur's passes (`vfx::bokeh`); i1.xy = the size of the image they read.
fn bokeh(op: u32, p: vec2<i32>) -> vec4<f32> {
    let r = vec2<i32>(i32(u.i1.x), i32(u.i1.y));
    switch op {
        case OP_BOKEH_DOWN: {
            // `Image::downsample2`: the mean of each 2x2 block (edge-clamped)
            let o = max(r / 2, vec2(1));
            if p.x >= o.x || p.y >= o.y {
                return vec4(0.0);
            }
            let q = p * 2;
            return (ld_in(q, r) + ld_in(q + vec2(1, 0), r) + ld_in(q + vec2(0, 1), r) + ld_in(q + vec2(1, 1), r)) * 0.25;
        }
        case OP_BOKEH_BOOST: {
            if p.x >= r.x || p.y >= r.y {
                return vec4(0.0);
            }
            let o = ld(p);
            if o.a <= 1e-6 {
                return o;
            }
            let l = luma709(enc(o.rgb / o.a));
            let k = 1.0 + u.p0.x * smoothstep_fx(u.p0.y, 1.0, l);
            return vec4(o.rgb * k, o.a);
        }
        case OP_BOKEH: {
            // the iris gather through its kernel (`vfx::bokeh_kernel`): i1.z entries in aux,
            // 64 a row, each (dx, dy, weight); the reads edge-clamped within the halved image
            if p.x >= r.x || p.y >= r.y {
                return vec4(0.0);
            }
            var acc = vec4(0.0);
            for (var k = 0u; k < u.i1.z; k++) {
                let c = textureLoad(aux, vec2(i32(k % 64u), i32(k / 64u)), 0);
                acc += ld_in(p + vec2<i32>(c.xy), r) * c.z;
            }
            return acc;
        }
        default: {
            // OP_BOKEH_UP: `Image::transformed` by the scale back to the whole image
            let pc = vec2<f32>(p) + 0.5;
            let uu = u.p0.x * pc.x + u.p0.z;
            let vv = u.p0.y * pc.y + u.p0.w;
            if uu < -1.0 || vv < -1.0 || uu > f32(r.x) + 1.0 || vv > f32(r.y) + 1.0 {
                return vec4(0.0);
            }
            return sample_bilinear_in(uu, vv, r);
        }
    }
}

fn soft_clip_glow(v: f32) -> f32 {
    if v <= 0.8 {
        return v;
    }
    return 0.8 + 0.2 * (1.0 - exp(-(v - 0.8) / 0.2));
}

fn pixel(op: u32, p: vec2<i32>) -> vec4<f32> {
    let s = size();
    let pc = vec2<f32>(p) + 0.5;
    if op >= OP_BOKEH_DOWN && op <= OP_BOKEH_UP {
        return bokeh(op, p);
    }
    switch op {
        case OP_BOX: {
            // one box pass along x (i1.z = 0) or y (1): mean over 2r+1 pixels, clamped to the
            // edge (repeat) or skipping pixels outside, as `effects::box_rows`
            let r = i32(u.i1.x);
            let repeat = u.i1.y != 0u;
            let vertical = u.i1.z != 0u;
            let n = select(s.x, s.y, vertical);
            let x = select(p.x, p.y, vertical);
            var acc = vec4(0.0);
            for (var i = x - r; i <= x + r; i++) {
                if repeat || (i >= 0 && i < n) {
                    let j = clamp(i, 0, n - 1);
                    acc += ld(select(vec2(j, p.y), vec2(p.x, j), vertical));
                }
            }
            return box_masked(acc * (1.0 / f32(2 * r + 1)), ld(p));
        }
        case OP_DIRECTIONAL: {
            let steps = u.i1.x;
            let dx = u.p0.x; let dy = u.p0.y;
            var acc = vec4(0.0);
            for (var i = 0u; i < steps; i++) {
                let t = f32(i) / f32(steps - 1u) - 0.5;
                acc += sample_clamped(pc.x + dx * t, pc.y + dy * t);
            }
            return acc / f32(steps);
        }
        case OP_UNSHARP: {
            // src: the blurred image, aux: the original. Each colour channel on its own, as
            // `effects::unsharp_boxes`, written as vector math: FXC (DX12 without dxcompiler.dll)
            // aborts on a write to `o[k]` inside a loop ("internal error: compilation aborted
            // unexpectedly"), which took the whole `fx` pipeline down with it.
            let o = textureLoad(aux, p, 0);
            let bq = ld(p);
            let amount = u.p0.x; let th = u.p0.y;
            let d = o.rgb - bq.rgb;
            let sharpened = max(o.rgb + d * amount, vec3(0.0));
            return vec4(select(o.rgb, sharpened, abs(d) >= vec3(th * o.a)), o.a);
        }
        case OP_HIGHLIGHTS: {
            // `vfx::highlights`, then `saturate_image` and `tint` (lights.rs). p0 = (threshold,
            // softness, saturation, tint amount), p1.xyz = tint colour
            var o = ld(p);
            if o.a <= 1e-6 {
                return vec4(0.0);
            }
            let l = luma709(enc(o.rgb / o.a));
            o *= smoothstep_fx(u.p0.x, u.p0.x + max(u.p0.y, 1e-3), l);
            if abs(u.p0.z - 1.0) >= 1e-4 {
                let m = luma709(o.rgb);
                o = vec4(max(m + (o.rgb - m) * u.p0.z, vec3(0.0)), o.a);
            }
            if u.p0.w > 0.0 {
                let m = luma709(o.rgb);
                o = vec4(o.rgb + (m * u.p1.xyz * 1.5 - o.rgb) * u.p0.w, o.a);
            }
            return o;
        }
        case OP_ACC: {
            // a glow's running sum: src × weight (+ aux, the sum so far, when i1.x)
            var o = ld(p) * u.p0.x;
            if u.i1.x != 0u {
                o = textureLoad(aux, p, 0) + o;
            }
            return o;
        }
        case OP_GLOW_ADD: {
            // `add_image` (lights.rs): src, the light (`tint`ed to p1.xyz by p0.w), onto aux,
            // the original (cleared first when i1.y), × p0.xyz; screened when i1.x
            var l = ld(p);
            if u.p0.w > 0.0 {
                let m = luma709(l.rgb);
                l = vec4(l.rgb + (m * u.p1.xyz * 1.5 - l.rgb) * u.p0.w, l.a);
            }
            var o = textureLoad(aux, p, 0);
            if u.i1.y != 0u {
                o = vec4(0.0);
            }
            let add = l.rgb * u.p0.xyz;
            if u.i1.x != 0u {
                let a = min(add, vec3(1.0));
                return vec4(o.rgb + a - min(o.rgb, vec3(1.0)) * a, o.a + (1.0 - o.a) * max(max(a.r, a.g), a.b));
            }
            let m = clamp(max(max(add.r, add.g), add.b), 0.0, 1.0);
            return vec4(o.rgb + add, o.a + (1.0 - o.a) * m);
        }
        case OP_SHADOW_INIT: {
            // distance 0 on the opaque parts, "infinite" elsewhere (red)
            return vec4(select(3.0e38, 0.0, ld(p).a > 0.5), 0.0, 0.0, 0.0);
        }
        case OP_SHADOW_PASS: {
            // one doubling pass: the distance s back along the shadow, + s. p0 = (direction, s)
            var v = ld(p).r;
            let s = u.p0.z;
            let sx = round_away(f32(p.x) - u.p0.x * s);
            let sy = round_away(f32(p.y) - u.p0.y * s);
            let sz = vec2<f32>(size());
            if sx >= 0.0 && sy >= 0.0 && sx < sz.x && sy < sz.y {
                v = min(v, ld(vec2<i32>(i32(sx), i32(sy))).r + s);
            }
            return vec4(v, 0.0, 0.0, 0.0);
        }
        case OP_SHADOW_SHADE: {
            // p0 = (reach, length, opacity), i1.x = fade
            let v = ld(p).r;
            var k = 0.0;
            if v <= u.p0.x {
                k = select(1.0, 1.0 - v / u.p0.y, u.i1.x != 0u) * u.p0.z;
            }
            return vec4(k, 0.0, 0.0, 0.0);
        }
        case OP_SHADOW_COMBINE: {
            // src: the softened shadow (red), aux: the original; p0.xyz = colour, i1.x = only
            let a = ld(p).r;
            let sh = vec4(u.p0.xyz * a, a);
            if u.i1.x != 0u {
                return sh;
            }
            let o = textureLoad(aux, p, 0);
            return o + sh * (1.0 - o.a);
        }
        case OP_STREAK: {
            // one of `streak`'s doubling passes: + the image p0.xy back, × p0.z
            return ld(p) + sample_bilinear(pc.x - u.p0.x, pc.y - u.p0.y) * u.p0.z;
        }
        case OP_FC_GLOW_SRC: {
            let o = ld(p);
            let a = o.a;
            let un = select(vec3(0.0), o.rgb / a, a > 1e-6);
            var m = 0.0;
            if u.i1.x == 1u {
                m = a;
            } else if u.i1.x == 2u {
                let d = length(un - u.p1.xyz);
                m = (1.0 - smoothstep_fx(u.p0.z * 0.5, u.p0.z, d)) * a;
            } else {
                let l = linear_to_srgb1(clamp(luma709(un), 0.0, 1.0));
                m = smoothstep_fx(u.p0.x, u.p0.y, l) * a;
            }
            if u.i1.y != 0u {
                m = a - m;
            }
            let c = select(un * m, u.p2.xyz * m, u.i1.z == 1u || u.i1.z == 2u);
            return vec4(c, m);
        }
        case OP_FC_GLOW_FINISH: {
            let orig = textureLoad(aux, p, 0);
            var q = ld(p);
            let col_src = u.i1.x;
            let chroma = u.p0.w;
            if col_src == 2u {
                let iv = clamp(q.a, 0.0, 1.0);
                q = vec4((u.p2.xyz + (u.p1.xyz - u.p2.xyz) * sqrt(iv)) * iv, q.a);
            }
            if chroma > 0.05 {
                var qr = sample_bilinear(pc.x - chroma, pc.y);
                var qb = sample_bilinear(pc.x + chroma, pc.y);
                if col_src == 2u {
                    let ir = clamp(qr.a, 0.0, 1.0);
                    qr.r = (u.p2.x + (u.p1.x - u.p2.x) * sqrt(ir)) * ir;
                    let ib = clamp(qb.a, 0.0, 1.0);
                    qb.b = (u.p2.z + (u.p1.z - u.p2.z) * sqrt(ib)) * ib;
                }
                q = vec4(qr.r, q.g, qb.b, q.a);
            }
            let l = luma709(q.rgb);
            let l1 = min(l, 1.0);
            let sat = u.p0.x; let hot = u.p0.y; let gain = u.p0.z;
            let sat_rgb = vec3(l) + (q.rgb - vec3(l)) * sat;
            let g_rgb = max(sat_rgb + (vec3(l1) - sat_rgb) * hot * l1, vec3(0.0)) * gain;
            let cover = select(1.0, 1.0 - orig.a, u.i1.y != 0u);
            let add_c = g_rgb * cover;
            var out_rgb = vec3(0.0);
            switch u.i1.z {
                case 0u: { out_rgb = orig.rgb + add_c; }
                case 2u: { out_rgb = max(orig.rgb, add_c); }
                default: { out_rgb = orig.rgb + add_c - min(orig.rgb, vec3(1.0)) * min(add_c, vec3(1.0)); }
            }
            if u.i1.w != 0u {
                out_rgb = vec3(soft_clip_glow(out_rgb.r), soft_clip_glow(out_rgb.g), soft_clip_glow(out_rgb.b));
            }
            let lift = max(add_c.r, max(add_c.g, add_c.b));
            let out_a = min(orig.a + min(lift, 1.0) * (1.0 - orig.a), 1.0);
            return vec4(out_rgb, out_a);
        }
        default: { return ld(p); }
    }
}
