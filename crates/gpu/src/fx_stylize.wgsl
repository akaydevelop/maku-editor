fn hash3(x: u32, y: u32, z: vec2<u32>) -> f32 {
    var h = mul64(vec2(x, 0u), vec2(0x7F4A7C15u, 0x9E3779B9u)) ^ mul64(vec2(y, 0u), vec2(0x27D4EB4Fu, 0xC2B2AE3Du)) ^ mul64(z, vec2(0x9E3779F9u, 0x165667B1u));
    h = h ^ shr64(h, 31u);
    h = mul64(h, vec2(0x1CE4E5B9u, 0xBF58476Du));
    h = h ^ shr64(h, 29u);
    return f32(h.y >> 8u) / 16777216.0;
}

// Mosaic: tile (i, j)'s colour, `vfx::mosaic_px`'s small image (sampled at the tile centre)
fn mosaic_tile(i: i32, j: i32) -> vec4<f32> {
    return sample_clamped((f32(i) + 0.5) * u.p0.x, (f32(j) + 0.5) * u.p0.y);
}

fn pixel(op: u32, p: vec2<i32>) -> vec4<f32> {
    let s = size();
    let pc = vec2<f32>(p) + 0.5;
    switch op {
        case OP_RGB_SPLIT: {
            // p0 = (amt, cos·amt, sin·amt, blend), p1 = (centre x, y, half diagonal), i1.x = radial
            var off = u.p0.yz;
            if u.i1.x != 0u {
                off = (pc - u.p1.xy) / u.p1.z * u.p0.x;
            }
            let r = sample_bilinear(pc.x - off.x, pc.y - off.y);
            let g = ld(p);
            let b = sample_bilinear(pc.x + off.x, pc.y + off.y);
            let o = vec4(r.r, g.g, b.b, max(max(r.a, g.a), b.a));
            return o + (g - o) * u.p0.w;
        }
        case OP_MOSAIC: {
            // p0 = (block w, block h, softness), i1 = (tiles across, down)
            let bw = u.p0.x; let bh = u.p0.y; let soft = u.p0.z;
            let n = vec2<i32>(i32(u.i1.x), i32(u.i1.y));
            let ti = min(i32(u32(f32(p.x) / bw)), n.x - 1);
            let tj = min(i32(u32(f32(p.y) / bh)), n.y - 1);
            let sharp = mosaic_tile(ti, tj);
            if soft <= 0.0 {
                return sharp;
            }
            // `Image::sample_bilinear_clamped` on the tile image
            let fx = clamp(pc.x / bw - 0.5, 0.0, f32(n.x) - 1.0);
            let fy = clamp(pc.y / bh - 0.5, 0.0, f32(n.y) - 1.0);
            let x0 = i32(floor(fx)); let y0 = i32(floor(fy));
            let x1 = min(x0 + 1, n.x - 1); let y1 = min(y0 + 1, n.y - 1);
            let tx = fx - f32(x0); let ty = fy - f32(y0);
            let a = mosaic_tile(x0, y0); let b = mosaic_tile(x1, y0);
            let c = mosaic_tile(x0, y1); let d = mosaic_tile(x1, y1);
            let top = a + (b - a) * tx;
            let bot = c + (d - c) * tx;
            let sm = top + (bot - top) * ty;
            return sharp + (sm - sharp) * soft;
        }
        case OP_ALPHA_PLANE: {
            // `vfx::blur_plane`'s image: the alpha in red, nothing else
            return vec4(ld(p).a, 0.0, 0.0, 0.0);
        }
        case OP_ALPHA_GLOW: {
            // src: the blurred alpha (red), aux: the original. p0 = (brightness, start rgb),
            // p1.xyz = end rgb, i1 = (use end colour, fade out)
            let o = textureLoad(aux, p, 0);
            let gv = min(ld(p).r * 2.0, 1.0);
            var k = 0.0;
            if u.i1.y != 0u {
                k = gv * u.p0.x;
            } else if gv > 0.02 {
                k = u.p0.x;
            }
            if k <= 0.0 || o.a >= 1.0 {
                return o;
            }
            var col = u.p0.yzw;
            if u.i1.x != 0u {
                col = u.p1.xyz + (u.p0.yzw - u.p1.xyz) * gv;
            }
            // the glow behind the layer: front over under
            return o + vec4(col * k, k) * (1.0 - o.a);
        }
        case OP_LENS_FLARE: {
            // `vfx::LensFlare::apply`. p0 = (centre, scale, core k), p1 = (gain, tint rgb),
            // i1 = (lens type, ghosts); aux row 0: per ghost (centre, radius), (colour)
            let c = u.p0.xy; let scale = u.p0.z; let lens = u.i1.x;
            let d = length(pc - c) / scale;
            var add = vec3(0.35 * exp(-d * u.p0.w) + 0.08 * exp(-d * 3.0));
            if lens == 1u || lens == 2u {
                let ring = max(1.0 - abs((d - 0.12) / 0.012), 0.0) * 0.08;
                add += ring * vec3(0.6, 0.8, 1.0);
            }
            if lens == 3u {
                let st = exp(-(abs(pc.y - c.y) / scale) * 160.0) * exp(-(abs(pc.x - c.x) / scale) * 2.0) * 0.5;
                add += st * vec3(0.5, 0.7, 1.0);
            }
            for (var i = 0u; i < u.i1.y; i++) {
                let gq = textureLoad(aux, vec2(i32(2u * i), 0), 0);
                let hue = textureLoad(aux, vec2(i32(2u * i + 1u), 0), 0).rgb;
                let dd = length(pc - gq.xy) / scale;
                var g = max(1.0 - abs((dd - gq.z) / 0.01), 0.0) * 0.12;
                if dd < gq.z {
                    g += 0.05;
                }
                add += hue * g;
            }
            let l = add * u.p1.yzw * u.p1.x;
            // `vfx::add_light`
            let o = ld(p);
            let m = clamp(max(max(l.r, l.g), l.b), 0.0, 1.0);
            return vec4(o.rgb + l, o.a + (1.0 - o.a) * m);
        }
        case OP_GRADIENT: {
            // `vfx::Gradient::apply`. p0 = (start, start→end), p1.xyz = (gamma, blend,
            // scatter), p2 = start colour, p3 = end colour (sRGB, straight), i1.x = shape
            let v = u.p0.zw;
            let l2 = max(dot(v, v), 1e-6);
            let d = pc - u.p0.xy;
            let along = dot(d, v) / l2;
            let across = (-d.x * v.y + d.y * v.x) / l2;
            var t = along;
            switch u.i1.x {
                case 1u: { t = length(d) / sqrt(l2); }
                case 2u: { t = abs(along); }
                case 3u: { t = abs(along) + abs(across); }
                default: {}
            }
            if u.p1.z > 0.0 {
                // Scatter: `hash01(x as i64, y as i64, 0, 13)` of the pixel centre
                t += (hash01_u(i32(trunc(pc.x)), i32(trunc(pc.y)), 0, vec2(13u, 0u)) - 0.5) * u.p1.z * 0.1;
            }
            t = powf(clamp(t, 0.0, 1.0), u.p1.x);
            let c = dec(u.p2.rgb + (u.p3.rgb - u.p2.rgb) * t);
            let a = u.p2.a + (u.p3.a - u.p2.a) * t;
            let g = vec4(c * a, a);
            return g + (ld(p) - g) * u.p1.y;
        }
        case OP_CHECKERBOARD: {
            // `vfx::Checkerboard::apply`, Normal and Over. p0 = (anchor, cell w, h),
            // p1 = (colour, feather), p2.x = opacity, i1.x = mode
            let q = (pc - u.p0.xy) / u.p0.zw;
            let fl = floor(q);
            let par = f32((i32(fl.x) + i32(fl.y)) & 1);
            var edge = 1.0;
            if u.p1.w > 0.0 {
                let du = abs(q.x - round_away(q.x)) * u.p0.z;
                let dv = abs(q.y - round_away(q.y)) * u.p0.w;
                edge = smoothstep_fx(0.0, u.p1.w, min(du, dv));
            }
            let k = par * edge * u.p2.x;
            let s = vec4(u.p1.rgb * k, k);
            if u.i1.x == 0u {
                return s;
            }
            let o = ld(p);
            if u.i1.x == 1u {
                return s + o * (1.0 - s.a);
            }
            // the blend modes: Add, Multiply, Screen, Overlay
            var bms = array<u32, 6>(0u, 0u, 1u, 3u, 2u, 4u);
            let base = unpremul(o);
            let bm = blend_simple(bms[min(u.i1.x, 5u)], base, u.p1.rgb);
            return vec4((base + (bm - base) * k) * o.a, o.a);
        }
        case OP_ELLIPSE: {
            // `vfx::Ellipse::apply`. p0 = (centre, radii), p1 = (inside, thickness),
            // p2 = (outside, softness), i1.x = composite
            let q = (pc - u.p0.xy) / u.p0.zw;
            let d = abs(length(q) - 1.0) * min(u.p0.z, u.p0.w);
            let half = u.p1.w / 2.0;
            let a = 1.0 - smoothstep_fx(half * (1.0 - u.p2.w) - 0.5, half + 0.5, d);
            let inner = 1.0 - smoothstep_fx(0.0, half, d);
            let col = u.p2.rgb + (u.p1.rgb - u.p2.rgb) * inner;
            let s = vec4(col * a, a);
            if u.i1.x == 0u {
                return s;
            }
            let o = ld(p);
            return s + o * (1.0 - s.a);
        }
        case OP_CELL_PATTERN: {
            // `vfx::CellPattern::apply`. p0 = (contrast, disperse, size, evolution), p1.xy =
            // offset, i1 = (pattern, overflow | invert << 8, seed)
            let seed = u.i1.zw;
            let disperse = u.p0.y; let evo = u.p0.w;
            let q = (pc + u.p1.xy) / u.p0.z;
            let c = vec2<i32>(floor(q));
            var f1 = 3.0e38; var f2 = 3.0e38; var id = 0.0;
            for (var dj = -1; dj <= 1; dj++) {
                for (var di = -1; di <= 1; di++) {
                    let gi = c.x + di; let gj = c.y + dj;
                    let ph = hash01_u(gi, gj, 9, seed) * 6.2831855;
                    let jx = 0.5 + (hash01_u(gi, gj, 0, seed) - 0.5) * disperse + cos(evo + ph) * 0.15 * disperse;
                    let jy = 0.5 + (hash01_u(gi, gj, 1, seed) - 0.5) * disperse + sin(evo + ph) * 0.15 * disperse;
                    let ex = f32(gi) + jx - q.x; let ey = f32(gj) + jy - q.y;
                    let dd = sqrt(ex * ex + ey * ey);
                    if dd < f1 {
                        f2 = f1;
                        f1 = dd;
                        id = hash01_u(gi, gj, 2, seed);
                    } else if dd < f2 {
                        f2 = dd;
                    }
                }
            }
            var val = 0.0;
            switch u.i1.x {
                case 0u: { val = max(1.0 - f1 * 1.4, 0.0); }
                case 1u: { val = (f2 - f1) * 2.0; }
                case 2u, 3u: { val = id; }
                case 4u: { val = id * smoothstep_fx(0.0, 0.12, f2 - f1); }
                case 5u: { val = (f2 - f1) / max(f2 + f1, 1e-4) * 2.0; }
                case 6u: { val = ((f2 - f1) * 2.0 + id) * 0.5; }
                default: { val = 1.0 - smoothstep_fx(0.0, 0.12, abs(f1 - 0.35)); }
            }
            val = (val - 0.5) * u.p0.x + 0.5;
            switch u.i1.y & 0xffu {
                case 1u: { val = 1.0 / (1.0 + exp(-(val - 0.5) * 4.0)); }
                case 2u: {
                    let m = rem_euclid(val, 2.0);
                    val = select(m, 2.0 - m, m > 1.0);
                }
                default: { val = clamp(val, 0.0, 1.0); }
            }
            if (u.i1.y >> 8u) != 0u {
                val = 1.0 - val;
            }
            return vec4(vec3(srgb_to_linear1(val)), 1.0);
        }
        case OP_LIGHT_LEAKS: {
            // `vfx::LightLeaks::apply`. p0 = (colour 1, intensity), p1 = (colour 2, scale),
            // p2 = (direction, time), i1 = (mode, -, seed)
            let seed = u.i1.zw;
            let s = vec2<f32>(size());
            let scale = u.p1.w; let dx = u.p2.x; let dy = u.p2.y; let t = u.p2.z;
            let uu = pc.x / scale; let vv = pc.y / scale;
            let along = ((pc.x / s.x - 0.5) * dx + (pc.y / s.y - 0.5) * dy) * 2.0;
            let bias = smoothstep_fx(-0.2, 1.0, -along);
            let n = fbm(uu + dx * t * 0.3, vv + dy * t * 0.3, t * 0.15, 3.0, seed) * 0.5 + 0.5;
            let m = fbm(uu * 0.7 + 5.2, vv * 0.7, t * 0.1 + 9.0, 2.0, seed) * 0.5 + 0.5;
            let k = smoothstep_fx(0.35, 0.85, n) * bias * u.p0.w;
            let light = (u.p0.xyz + (u.p1.xyz - u.p0.xyz) * m) * k;
            let o = ld(p);
            let base = unpremul(o);
            var c = blend_simple(2u, base, light);
            if u.i1.x == 1u {
                c = base + light;
            } else if u.i1.x == 2u {
                c = blend_simple(4u, base, base + (light + 0.5 - base) * min(k, 1.0));
            }
            let a = o.a + (1.0 - o.a) * min(k, 1.0);
            return vec4(c * a, a);
        }
        case OP_RAYS: {
            // Volumetric Rays' gather on the (halved) image in the top-left i1.xy: i1.z samples
            // towards the centre p0.xy over length p0.z, nearer ones weighing more
            let r = vec2<i32>(i32(u.i1.x), i32(u.i1.y));
            if p.x >= r.x || p.y >= r.y {
                return vec4(0.0);
            }
            let n = u.i1.z;
            var acc = vec4(0.0);
            var wsum = 0.0;
            for (var i = 0u; i < n; i++) {
                let t = f32(i) / f32(n) * u.p0.z;
                let sp = sample_bilinear_in(pc.x + (u.p0.x - pc.x) * t, pc.y + (u.p0.y - pc.y) * t, r);
                let wgt = 1.0 - f32(i) / f32(n) * 0.6;
                acc += sp * wgt;
                wsum += wgt;
            }
            return acc / wsum;
        }
        case OP_COLOR_EMBOSS: {
            // `vfx::ColorEmboss::apply` (on straight colour, as `Image::map_rgb`). p0 = (relief
            // offset, contrast, blend)
            let o = ld(p);
            if o.a <= 1e-6 {
                return o;
            }
            let a = sample_clamped(pc.x + u.p0.x, pc.y + u.p0.y);
            let b = sample_clamped(pc.x - u.p0.x, pc.y - u.p0.y);
            let d = luma709(unpremul(a)) - luma709(unpremul(b));
            let v = enc(o.rgb / o.a);
            let e = clamp(v + d * u.p0.z * 2.0, vec3(0.0), vec3(1.0));
            return vec4(dec(e + (v - e) * u.p0.w) * o.a, o.a);
        }
        case OP_BRUSH_STROKES: {
            // `vfx::BrushStrokes::apply`. p0 = (angle, size, length, randomness), p1.xy = (cell,
            // blend), i1 = (steps, surface)
            let size = u.p0.y; let len = u.p0.z; let cell = u.p1.x;
            let ci = vec2<i32>(floor(pc / cell));
            let jit = (hash01_u(ci.x, ci.y, 1, vec2(77u, 0u)) - 0.5) * u.p0.w * 1.5707964;
            let a = u.p0.x + jit;
            let dir = vec2(cos(a), -sin(a));
            let nrm = vec2(-dir.y, dir.x);
            let steps = u.i1.x;
            var acc = vec4(0.0);
            var n = 0.0;
            for (var i = 0u; i < steps; i++) {
                let t = (f32(i) / f32(steps - 1u) - 0.5) * len;
                for (var j = 0; j < 3; j++) {
                    let sv = f32(j - 1) * 0.5;
                    let q = pc + dir * t + nrm * sv * size;
                    acc += sample_clamped(q.x, q.y);
                    n += 1.0;
                }
            }
            let perp = dot(pc, nrm);
            let bristle = 1.0 + 0.1 * noise3(perp / max(size, 1.0), dot(pc, dir) / max(len, 1.0), f32(ci.x) * 0.37, vec2(5u, 0u));
            var o = acc / n;
            o = vec4(o.rgb * bristle, o.a);
            let cov = min(0.75 + 0.25 * hash01_u(ci.x, ci.y, 3, vec2(77u, 0u)), 1.0);
            switch u.i1.y {
                case 1u: { o *= cov; }
                case 2u, 3u: {
                    let bg = select(0.0, 1.0, u.i1.y == 2u);
                    let f = o * cov;
                    o = f + vec4(bg, bg, bg, 1.0) * (1.0 - f.a);
                }
                default: {}
            }
            let orig = ld(p);
            return o + (orig - o) * u.p1.y;
        }
        case OP_ROUGHEN: {
            // `vfx::RoughenEdges::apply`. src: the border depth (red), aux: the original.
            // p0 = (sharpness, influence, scale, stretch), p1 = (offset, complexity, evolution),
            // p2.xyz = edge colour, i1 = (edge type, -, seed)
            var o = textureLoad(aux, p, 0);
            if o.a <= 1e-6 {
                return o;
            }
            let kind = u.i1.x; let seed = u.i1.zw;
            let scale = u.p0.z; let stretch = u.p0.w;
            let uu = (f32(p.x) + u.p1.x) / (scale * stretch);
            let vv = (f32(p.y) + u.p1.y) * stretch / scale;
            var n = fbm(uu, vv, u.p1.w, u.p1.z, seed);
            if kind == 3u {
                n = 1.0 - 2.0 * abs(n);
            }
            let d = ld(p).r;
            var k = clamp((d - 0.5 + n * u.p0.y * 0.5) * (1.0 + u.p0.x * 4.0) + 0.5, 0.0, 1.0);
            if kind == 2u {
                k = select(0.0, 1.0, k > 0.5);
            }
            if kind >= 4u && kind <= 7u {
                let hole = fbm(uu * 2.3 + 11.0, vv * 2.3, u.p1.w, u.p1.z, add64(seed, 1u));
                if d < 0.97 && hole > 0.25 {
                    k *= 1.0 - smoothstep_fx(0.25, 0.4, hole) * (1.0 - d);
                }
            }
            if (kind == 1u || kind == 5u || kind == 7u) && d < 0.97 {
                let t = min((1.0 - d) * 1.5, 1.0);
                let c = unpremul(o);
                o = vec4((c + (u.p2.xyz - c) * t) * o.a, o.a);
            }
            if kind == 6u {
                let l = select(0.0, 1.0, luma709(enc(unpremul(o))) > 0.5);
                o = vec4(vec3(l * o.a), o.a);
            }
            return o * k;
        }
        case OP_EDGES: {
            // `edges` (lights.rs, Sobel on display luma, edges clamped) through the threshold's
            // smoothstep, in red. p0.x = threshold
            let s = size();
            var lv: array<f32, 9>;
            for (var j = 0; j < 3; j++) {
                for (var i = 0; i < 3; i++) {
                    let q = textureLoad(src, clamp(p + vec2(i - 1, j - 1), vec2(0), s - vec2(1)), 0);
                    lv[j * 3 + i] = linear_to_srgb1(clamp(luma709(q.rgb), 0.0, 1.0)) * min(q.a, 1.0);
                }
            }
            let gx = lv[2] + 2.0 * lv[5] + lv[8] - lv[0] - 2.0 * lv[3] - lv[6];
            let gy = lv[6] + 2.0 * lv[7] + lv[8] - lv[0] - 2.0 * lv[1] - lv[2];
            let v = sqrt(gx * gx + gy * gy) / 4.0;
            return vec4(smoothstep_fx(u.p0.x, u.p0.x + 0.1, v), 0.0, 0.0, 0.0);
        }
        case OP_EDGE_FIX: {
            return vec4(min(ld(p).r * 3.0, 1.0), 0.0, 0.0, 0.0);
        }
        case OP_EDGE_LIGHT: {
            // src: the halo, aux: the core (red). p0 = (intensity, colour)
            let v = (textureLoad(aux, p, 0).r * 0.6 + ld(p).r * 1.6) * u.p0.x;
            return vec4(u.p0.yzw * v, min(v, 1.0));
        }
        case OP_NOISE: {
            // p0 = (amount, grain), i1 = (colored, clip, seed lo, seed hi)
            let o = ld(p);
            let a = o.a;
            if a <= 0.0 {
                return o;
            }
            let grain = u.p0.y;
            let gx = u32(f32(p.x) / grain);
            let gy = u32(f32(p.y) / grain);
            let seed = vec2(u.i1.z, u.i1.w);
            let n0 = hash3(gx, gy, seed) - 0.5;
            var ns = vec3(n0);
            if u.i1.x != 0u {
                ns = vec3(n0, hash3(gx, gy, add64(seed, 7777u)) - 0.5, hash3(gx, gy, add64(seed, 99991u)) - 0.5);
            }
            var e = enc(o.rgb / a) + ns * u.p0.x;
            if u.i1.y != 0u {
                e = clamp(e, vec3(0.0), vec3(1.0));
            }
            return vec4(dec(e) * a, a);
        }
        default: { return ld(p); }
    }
}
