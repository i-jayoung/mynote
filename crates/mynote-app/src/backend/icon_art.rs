//! Procedural 4x4 supersampled anti-aliased RGBA renderer for the MyNote brand logo.
//! Obsidian Squircle + Sculpted Champagne-Gold Fountain Pen Nib.
//! Matches `assets/mynote-logo.svg` for crisp macOS `.icns`, Windows `.ico`, Window, and Tray icons.

/// Renders the MyNote logo at `size x size` pixels as a valid 32-bit RGBA PNG (zero extra deps).
pub fn render_logo_png(size: u32) -> Vec<u8> {
    let rgba = render_logo_rgba(size);
    encode_rgba_png(&rgba, size, size)
}

fn encode_rgba_png(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    let stride = (w as usize) * 4;
    let mut raw = Vec::with_capacity((stride + 1) * (h as usize));
    for y in 0..(h as usize) {
        raw.push(0u8);
        raw.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
    }

    let mut zlib = Vec::with_capacity(raw.len() + 64);
    zlib.push(0x78); // CMF: deflate, 32K window
    zlib.push(0x01); // FLG: no dict, check bits (0x7801 % 31 == 0)
    let mut pos = 0usize;
    while pos < raw.len() {
        let chunk_len = (raw.len() - pos).min(65535);
        let is_final = pos + chunk_len >= raw.len();
        zlib.push(if is_final { 0x01 } else { 0x00 });
        let len_u16 = chunk_len as u16;
        let nlen_u16 = !len_u16;
        zlib.extend_from_slice(&len_u16.to_le_bytes());
        zlib.extend_from_slice(&nlen_u16.to_le_bytes());
        zlib.extend_from_slice(&raw[pos..pos + chunk_len]);
        pos += chunk_len;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 128);
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // color type RGBA
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &zlib);
    write_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(chunk_type);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in data {
        a = (a + byte as u32) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

/// Renders the MyNote logo at `size x size` pixels in straight RGBA8 format.
pub fn render_logo_rgba(size: u32) -> Vec<u8> {
    let n = size as usize;
    let mut out = vec![0u8; n * n * 4];
    const SS: usize = 4; // 4x4 supersampling for silky anti-aliased edges

    for y in 0..n {
        for x in 0..n {
            let mut r_acc = 0.0_f32;
            let mut g_acc = 0.0_f32;
            let mut b_acc = 0.0_f32;
            let mut a_acc = 0.0_f32;

            for sy in 0..SS {
                for sx in 0..SS {
                    let px = ((x as f32) + (sx as f32 + 0.5) / (SS as f32)) * (64.0 / size as f32);
                    let py = ((y as f32) + (sy as f32 + 0.5) / (SS as f32)) * (64.0 / size as f32);
                    let [r, g, b, a] = sample_logo(px, py);
                    r_acc += r * a;
                    g_acc += g * a;
                    b_acc += b * a;
                    a_acc += a;
                }
            }

            let samples = (SS * SS) as f32;
            let a = (a_acc / samples).clamp(0.0, 1.0);
            let (r, g, b) = if a > 1e-4 {
                (
                    (r_acc / a_acc).clamp(0.0, 1.0),
                    (g_acc / a_acc).clamp(0.0, 1.0),
                    (b_acc / a_acc).clamp(0.0, 1.0),
                )
            } else {
                (0.0, 0.0, 0.0)
            };

            let idx = (y * n + x) * 4;
            out[idx] = (r * 255.0).round() as u8;
            out[idx + 1] = (g * 255.0).round() as u8;
            out[idx + 2] = (b * 255.0).round() as u8;
            out[idx + 3] = (a * 255.0).round() as u8;
        }
    }
    out
}

fn hex(rgb: u32) -> [f32; 3] {
    [
        ((rgb >> 16) & 0xff) as f32 / 255.0,
        ((rgb >> 8) & 0xff) as f32 / 255.0,
        (rgb & 0xff) as f32 / 255.0,
    ]
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn blend_over(dst: [f32; 4], src: [f32; 4]) -> [f32; 4] {
    let a = src[3] + dst[3] * (1.0 - src[3]);
    if a <= 1e-5 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    [
        (src[0] * src[3] + dst[0] * dst[3] * (1.0 - src[3])) / a,
        (src[1] * src[3] + dst[1] * dst[3] * (1.0 - src[3])) / a,
        (src[2] * src[3] + dst[2] * dst[3] * (1.0 - src[3])) / a,
        a,
    ]
}

/// Smooth macOS-style continuous-curvature squircle SDF centered at (32, 32) with half-extent `half`.
fn sd_squircle(px: f32, py: f32, half: f32) -> f32 {
    let dx = (px - 32.0).abs() / half;
    let dy = (py - 32.0).abs() / half;
    let p = 5.4_f32;
    let norm = (dx.powf(p) + dy.powf(p)).powf(1.0 / p);
    (norm - 1.0) * half
}

/// Signed distance to a line segment AB.
fn sd_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let h = ((pax * bax + pay * bay) / (bax * bax + bay * bay).max(1e-6)).clamp(0.0, 1.0);
    (pax - bax * h).hypot(pay - bay * h)
}

/// Outer half-width of the fountain pen nib silhouette at vertical coordinate `y` (12.2..=49.8).
fn nib_half_width(y: f32) -> Option<f32> {
    if !(12.2..=49.8).contains(&y) {
        return None;
    }
    if y <= 33.8 {
        let t = ((y - 12.2) / (33.8 - 12.2)).clamp(0.0, 1.0);
        let curve = 0.24 * t + 0.76 * t.powf(1.58);
        Some(2.05 + (14.4 - 2.05) * curve)
    } else if y <= 45.2 {
        let t = ((y - 33.8) / (45.2 - 33.8)).clamp(0.0, 1.0);
        let waist = (t * (1.0 - t)) * 1.4;
        Some(14.4 + (9.4 - 14.4) * t - waist)
    } else {
        let t = ((y - 45.2) / (49.8 - 45.2)).clamp(0.0, 1.0);
        Some(9.4 * (1.0 - t))
    }
}

/// Fast, artifact-free signed distance (negative inside) to the sculpted fountain pen nib silhouette,
/// including softly rounded edges and the vertical slit down to the breather hole.
fn sd_nib(px: f32, py: f32) -> f32 {
    let ax = (px - 32.0).abs();
    if ax > 19.5 || !(7.5..=54.5).contains(&py) {
        return 10.0;
    }

    let inside_outer = nib_half_width(py).is_some_and(|hw| ax <= hw);

    let mut min_d = sd_segment(ax, py, 0.72, 12.2, 2.05, 12.2)
        .min(sd_segment(ax, py, 9.4, 45.2, 0.0, 49.8));

    let y0 = (py - 4.2).max(12.2);
    let y1 = (py + 4.2).min(45.2);
    if y1 >= y0 {
        let steps = 20;
        let inv = 1.0 / (steps as f32);
        let mut prev_x = nib_half_width(y0).unwrap();
        let mut prev_y = y0;
        for i in 1..=steps {
            let y = y0 + (y1 - y0) * (i as f32 * inv);
            let x = nib_half_width(y).unwrap();
            let d = sd_segment(ax, py, prev_x, prev_y, x, y);
            if d < min_d {
                min_d = d;
            }
            prev_x = x;
            prev_y = y;
        }
    }

    let body_d = if inside_outer { -min_d } else { min_d } + 0.35;
    let slit_d = sd_segment(px, py, 32.0, 10.0, 32.0, 35.6) - 0.78;
    body_d.max(-slit_d)
}

fn sample_logo(px: f32, py: f32) -> [f32; 4] {
    // 1. Deep obsidian matte-glass macOS squircle (centered 32,32, half-size 28.5 => 3.5..60.5)
    let d_bg = sd_squircle(px, py, 28.5);
    if d_bg > 0.6 {
        return [0.0, 0.0, 0.0, 0.0];
    }

    let bg_alpha = 1.0 - smoothstep(-0.25, 0.35, d_bg);
    let t_bg = ((px - 8.0) * 0.4 + (py - 6.0) * 0.85) / 68.0;
    let base_rgb = lerp3(hex(0x242733), hex(0x12141b), t_bg);
    let mut col = [base_rgb[0], base_rgb[1], base_rgb[2], bg_alpha];

    // Subtle warm-amber tinted rim highlight
    if d_bg > -1.7 {
        let rim_t = smoothstep(-1.7, -0.15, d_bg);
        let rim_c = lerp3(hex(0x343848), hex(0xe3b25f), 0.32);
        col = blend_over(col, [rim_c[0], rim_c[1], rim_c[2], rim_t * 0.48 * bg_alpha]);
    }

    // 2. Soft ambient shadow beneath the golden nib
    let d_nib_shadow = sd_nib(px - 0.15, py - 1.6);
    if d_nib_shadow < 4.0 {
        let sh = (1.0 - smoothstep(-0.3, 4.0, d_nib_shadow)).powf(1.5) * 0.42 * bg_alpha;
        col = blend_over(col, [0.0, 0.0, 0.0, sh]);
    }

    // 3. Sculpted champagne-gold fountain pen nib
    let d_nib = sd_nib(px, py);
    let ax = (px - 32.0).abs();

    if d_nib < 0.45 {
        let nib_a = (1.0 - smoothstep(-0.28, 0.32, d_nib)) * bg_alpha;
        let wing_ridge_y = 35.6 - (ax / 14.4).clamp(0.0, 1.0) * 1.8;
        let upper_inner_ridge = 1.6 + ((py - 12.2).max(0.0) / 22.0).powf(1.32) * 5.2;
        let collar_ridge_y = 46.6 - (ax / 9.4).clamp(0.0, 1.0) * 3.1;
        let is_left = px < 32.0;
        let yn = ((py - 12.2) / 37.6).clamp(0.0, 1.0);

        let mut nib_rgb = if py < wing_ridge_y {
            let wb = smoothstep(upper_inner_ridge - 0.35, upper_inner_ridge + 0.35, ax);
            let inner = if is_left {
                lerp3(hex(0xf8db95), hex(0xe4b255), yn)
            } else {
                lerp3(hex(0xebc06b), hex(0xd19938), yn)
            };
            let wt = ((ax - upper_inner_ridge).max(0.0) / 9.0).clamp(0.0, 1.0);
            let outer = if is_left {
                lerp3(hex(0xfce6b0), hex(0xe7b85e), wt * 0.65 + yn * 0.35)
            } else {
                lerp3(hex(0xdfab4d), hex(0xc18527), wt * 0.65 + yn * 0.35)
            };
            lerp3(inner, outer, wb)
        } else {
            let lt = ((py - wing_ridge_y) / 14.5).clamp(0.0, 1.0);
            let body = if is_left {
                lerp3(hex(0xdca546), hex(0xb97d22), lt)
            } else {
                lerp3(hex(0xc88d31), hex(0x9e6616), lt)
            };
            let cb = smoothstep(collar_ridge_y - 0.35, collar_ridge_y + 0.35, py);
            let collar = if is_left {
                lerp3(hex(0xb0751e), hex(0x8a5811), lt)
            } else {
                lerp3(hex(0x9c6416), hex(0x76490c), lt)
            };
            lerp3(body, collar, cb)
        };

        // Crisp sunlit gold bevel along the top-left blade edge
        if d_nib > -1.1 && py < wing_ridge_y && is_left {
            nib_rgb = lerp3(
                nib_rgb,
                hex(0xfff5d6),
                smoothstep(-1.1, -0.05, d_nib) * 0.45,
            );
        }

        col = blend_over(col, [nib_rgb[0], nib_rgb[1], nib_rgb[2], nib_a]);
    }

    // 4. Deep obsidian breather hole at the base of the slit (32.0, 35.6)
    let r_dot = (px - 32.0).hypot(py - 35.6);
    if r_dot < 3.0 {
        let dot_a = (1.0 - smoothstep(2.35, 2.85, r_dot)) * bg_alpha;
        let dot_rgb = lerp3(hex(0x1c202a), hex(0x11131a), (r_dot / 2.8).clamp(0.0, 1.0));
        col = blend_over(col, [dot_rgb[0], dot_rgb[1], dot_rgb[2], dot_a]);
    }

    col
}
