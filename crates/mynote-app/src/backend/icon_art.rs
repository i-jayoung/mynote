//! Procedural 4x4 supersampled anti-aliased RGBA renderer for the MyNote brand logo.
//! Matches `assets/mynote-logo.svg` for crisp Windows Taskbar (64x64), Window (32x32), and Tray icons.

/// Renders the MyNote logo at `size x size` pixels as a valid 32-bit RGBA PNG (zero extra deps).
pub fn render_logo_png(size: u32) -> Vec<u8> {
    let rgba = render_logo_rgba(size);
    encode_rgba_png(&rgba, size, size)
}

fn encode_rgba_png(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    // Build raw scanlines: each row prefixed by filter byte 0 (None)
    let stride = (w as usize) * 4;
    let mut raw = Vec::with_capacity((stride + 1) * (h as usize));
    for y in 0..(h as usize) {
        raw.push(0u8);
        raw.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
    }

    // Wrap raw scanlines in valid stored (uncompressed) zlib stream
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
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]); // PNG signature

    // IHDR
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
                    // Map pixel subsample into the 64x64 SVG coordinate space
                    let px = ((x as f32) + (sx as f32 + 0.5) / (SS as f32)) * (64.0 / size as f32);
                    let py = ((y as f32) + (sy as f32 + 0.5) / (SS as f32)) * (64.0 / size as f32);
                    let [r, g, b, a] = sample_logo(px, py);
                    // Premultiplied accumulation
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

fn sd_rounded_rect(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> f32 {
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let hx = (x1 - x0) * 0.5 - r;
    let hy = (y1 - y0) * 0.5 - r;
    let dx = (px - cx).abs() - hx;
    let dy = (py - cy).abs() - hy;
    let outside = (dx.max(0.0).hypot(dy.max(0.0))) - r;
    let inside = dx.max(dy).min(0.0);
    outside + inside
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

fn sample_logo(px: f32, py: f32) -> [f32; 4] {
    // 1. Rounded dark charcoal squircle (3..61, r=15)
    let d_bg = sd_rounded_rect(px, py, 3.0, 3.0, 61.0, 61.0, 15.0);
    if d_bg > 0.5 {
        return [0.0, 0.0, 0.0, 0.0];
    }

    let t_bg = ((px - 6.0) + (py - 4.0)) / 108.0;
    let bg_rgb = lerp3([0x28 as f32 / 255.0, 0x2c as f32 / 255.0, 0x38 as f32 / 255.0],
                       [0x15 as f32 / 255.0, 0x17 as f32 / 255.0, 0x1e as f32 / 255.0], t_bg);
    let mut col = [bg_rgb[0], bg_rgb[1], bg_rgb[2], 1.0];

    // Subtle warm amber rim border (2px stroke)
    if d_bg >= -2.1 {
        let rim = [0xe3 as f32 / 255.0, 0xb2 as f32 / 255.0, 0x5f as f32 / 255.0, 0.52];
        col = blend_over(col, rim);
    }

    // 2. Folded golden-amber note sheet (16..48, 13..51, r=4, cut top-right corner x+y > 61)
    let d_page = sd_rounded_rect(px, py, 16.0, 13.0, 48.0, 51.0, 4.0);
    let in_cut = (px - 38.0) + (13.0 - py) > 0.0 && px >= 38.0 && py <= 23.0 && (px + (23.0 - py)) > 48.0;
    let below_diag = (px - 38.0) - (py - 13.0) <= 0.0;
    let in_page = d_page <= 0.0 && (px < 38.0 || py > 23.0 || below_diag);
    let _ = in_cut;

    if in_page {
        let t_p = ((px - 16.0) + (py - 12.0)) / 72.0;
        let page_rgb = lerp3(
            [0xf5 as f32 / 255.0, 0xcf as f32 / 255.0, 0x86 as f32 / 255.0],
            [0xc9 as f32 / 255.0, 0x91 as f32 / 255.0, 0x3b as f32 / 255.0],
            t_p,
        );
        col = [page_rgb[0], page_rgb[1], page_rgb[2], 1.0];

        // Dog-ear folded corner triangle (x >= 38, y <= 23, below diagonal)
        if px >= 38.0 && py <= 23.0 && below_diag {
            let fold_rgb = [0x99 as f32 / 255.0, 0x6a as f32 / 255.0, 0x20 as f32 / 255.0];
            col = [fold_rgb[0], fold_rgb[1], fold_rgb[2], 1.0];
        }

        // Minimalist dark note lines
        if sd_rounded_rect(px, py, 22.0, 29.0, 38.0, 32.4, 1.6) <= 0.0 {
            col = blend_over(col, [0.094, 0.102, 0.129, 0.84]);
        } else if sd_rounded_rect(px, py, 22.0, 36.0, 42.0, 39.4, 1.6) <= 0.0 {
            col = blend_over(col, [0.094, 0.102, 0.129, 0.70]);
        } else if sd_rounded_rect(px, py, 22.0, 43.0, 34.0, 46.4, 1.6) <= 0.0 {
            col = blend_over(col, [0.094, 0.102, 0.129, 0.54]);
        }

        // Teal AI spark dot at (42, 44.6), r = 2.7
        if (px - 42.0).hypot(py - 44.6) <= 2.7 {
            col = [0x6f as f32 / 255.0, 0xc3 as f32 / 255.0, 0xb2 as f32 / 255.0, 1.0];
        }
    }

    col
}
