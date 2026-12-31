use crate::img::RgbaImage;

const MAX_COLORS: usize = 128;

#[derive(Clone, Copy)]
struct Rgb {
    r: u8,
    g: u8,
    b: u8,
}

/// Fast median-cut palette quantization (up to max_colors) for crisp photographic Sixel art.
fn build_palette(pixels: &[Rgb], max_colors: usize) -> Vec<Rgb> {
    let mut boxes: Vec<Vec<Rgb>> = vec![pixels.to_vec()];
    while boxes.len() < max_colors {
        let Some((split_idx, range)) = boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.len() > 1)
            .map(|(i, b)| {
                let (mut r0, mut r1, mut g0, mut g1, mut b0, mut b1) =
                    (255u8, 0u8, 255u8, 0u8, 255u8, 0u8);
                for p in b {
                    r0 = r0.min(p.r);
                    r1 = r1.max(p.r);
                    g0 = g0.min(p.g);
                    g1 = g1.max(p.g);
                    b0 = b0.min(p.b);
                    b1 = b1.max(p.b);
                }
                let span = (r1 - r0).max(g1 - g0).max(b1 - b0) as usize;
                (i, span)
            })
            .max_by_key(|&(_, span)| span)
        else {
            break;
        };
        if range == 0 {
            break;
        }
        let mut bx = boxes.swap_remove(split_idx);
        let (mut r0, mut r1, mut g0, mut g1, mut b0, mut b1) =
            (255u8, 0u8, 255u8, 0u8, 255u8, 0u8);
        for p in &bx {
            r0 = r0.min(p.r);
            r1 = r1.max(p.r);
            g0 = g0.min(p.g);
            g1 = g1.max(p.g);
            b0 = b0.min(p.b);
            b1 = b1.max(p.b);
        }
        let dr = r1 - r0;
        let dg = g1 - g0;
        let db = b1 - b0;
        if dg >= dr && dg >= db {
            bx.sort_unstable_by_key(|p| p.g);
        } else if dr >= db {
            bx.sort_unstable_by_key(|p| p.r);
        } else {
            bx.sort_unstable_by_key(|p| p.b);
        }
        let mid = bx.len() / 2;
        let right = bx.split_off(mid);
        boxes.push(bx);
        boxes.push(right);
    }

    boxes
        .into_iter()
        .filter(|b| !b.is_empty())
        .map(|b| {
            let n = b.len() as u64;
            let (mut sr, mut sg, mut sb) = (0u64, 0u64, 0u64);
            for p in b {
                sr += p.r as u64;
                sg += p.g as u64;
                sb += p.b as u64;
            }
            Rgb {
                r: (sr / n) as u8,
                g: (sg / n) as u8,
                b: (sb / n) as u8,
            }
        })
        .collect()
}

fn nearest(palette: &[Rgb], r: f32, g: f32, b: f32) -> usize {
    let mut best = 0usize;
    let mut best_d = f32::INFINITY;
    for (i, c) in palette.iter().enumerate() {
        let dr = r - c.r as f32;
        let dg = g - c.g as f32;
        let db = b - c.b as f32;
        let d = 0.299 * dr * dr + 0.587 * dg * dg + 0.114 * db * db;
        if d < best_d {
            best_d = d;
            best = i;
        }
    }
    best
}

fn push_rle(out: &mut String, ch: u8, count: usize) {
    if count >= 4 {
        use std::fmt::Write;
        let _ = write!(out, "!{count}{}", ch as char);
    } else {
        for _ in 0..count {
            out.push(ch as char);
        }
    }
}

/// Query the terminal's actual cell dimensions `(cell_width_px, cell_height_px)` via `TIOCGWINSZ`.
/// Falls back to `(10, 20)` on Windows or terminals that do not report pixel dimensions.
pub fn query_cell_px() -> (u32, u32) {
    #[cfg(unix)]
    {
        #[repr(C)]
        struct WinSize {
            ws_row: u16,
            ws_col: u16,
            ws_xpixel: u16,
            ws_ypixel: u16,
        }
        #[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
        const TIOCGWINSZ: std::ffi::c_ulong = 0x4008_7468;
        #[cfg(not(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd")))]
        const TIOCGWINSZ: std::ffi::c_ulong = 0x5413;

        extern "C" {
            fn ioctl(fd: std::ffi::c_int, request: std::ffi::c_ulong, ...) -> std::ffi::c_int;
        }
        let mut ws = WinSize {
            ws_row: 0,
            ws_col: 0,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let rc = unsafe { ioctl(1, TIOCGWINSZ, &mut ws as *mut WinSize) };
        if rc == 0
            && ws.ws_col > 0
            && ws.ws_row > 0
            && ws.ws_xpixel >= ws.ws_col.saturating_mul(4)
            && ws.ws_ypixel >= ws.ws_row.saturating_mul(6)
        {
            let cw = (ws.ws_xpixel as u32 / ws.ws_col as u32).clamp(4, 48);
            let ch = (ws.ws_ypixel as u32 / ws.ws_row as u32).clamp(8, 96);
            return (cw, ch);
        }
    }
    (10, 20)
}

/// Compute square album-art pixel size and exact occupied `(side_px, cols, rows)` for the given
/// reserved cell rectangle and terminal cell pixel metrics.
/// For Sixel, `side_px` is rounded down to a multiple of 6 (one Sixel band) so the image never
/// overflows into adjacent rows (such as the animated waveform beneath the cover).
pub fn compute_art_geometry(
    area_w: u16,
    area_h: u16,
    cell_w: u32,
    cell_h: u32,
    kitty_gfx: bool,
) -> (u32, u16, u16) {
    let cw = cell_w.max(4);
    let ch = cell_h.max(8);
    let avail_cols = area_w.saturating_sub(2).max(2) as u32;
    let avail_rows = area_h.max(1) as u32;
    let max_w_px = avail_cols * cw;
    let max_h_px = avail_rows * ch;
    let raw_side = max_w_px.min(max_h_px);

    if kitty_gfx {
        let cols = (raw_side / cw).max(2).min(avail_cols) as u16;
        let rows = (raw_side / ch).max(1).min(avail_rows) as u16;
        let side = (cols as u32 * cw).min(rows as u32 * ch).clamp(48, 320);
        (side, cols, rows)
    } else {
        let side = ((raw_side / 6) * 6).clamp(24, 300);
        let cols = side.div_ceil(cw).min(area_w as u32) as u16;
        let rows = side.div_ceil(ch).min(area_h as u32) as u16;
        (side, cols, rows)
    }
}

/// Compute square thumbnail pixel size that strictly fits inside a 2x1 picker cell slot.
pub fn compute_mini_side_px(cell_w: u32, cell_h: u32, kitty_gfx: bool) -> u32 {
    if kitty_gfx {
        return 48;
    }
    let max_px = cell_h.max(8).min(cell_w.max(4) * 2);
    ((max_px / 6) * 6).clamp(12, 24)
}

/// Returns true when the terminal supports the Kitty Graphics Protocol natively (true 32-bit RGBA).
pub fn use_kitty_graphics() -> bool {
    if std::env::var_os("KITTY_WINDOW_ID").is_some()
        || std::env::var_os("GHOSTTY_RESOURCES_DIR").is_some()
    {
        return true;
    }
    let term = std::env::var("TERM").unwrap_or_default().to_ascii_lowercase();
    let prog = std::env::var("TERM_PROGRAM")
        .unwrap_or_default()
        .to_ascii_lowercase();
    term.contains("kitty") || term.contains("ghostty") || prog == "kitty" || prog == "ghostty"
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i];
        let b1 = if i + 1 < input.len() { input[i + 1] } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] } else { 0 };
        out.push(B64[(b0 >> 2) as usize] as char);
        out.push(B64[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if i + 1 < input.len() {
            out.push(B64[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < input.len() {
            out.push(B64[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

/// Encode an RGBA image using the Kitty Graphics Protocol (lossless 32-bit RGBA, chunked at 4096 B).
pub fn encode_kitty(img: &RgbaImage, id: u32, cols: u16, rows: u16) -> String {
    use std::fmt::Write;
    let b64 = base64_encode(&img.data);
    let mut out = String::with_capacity(b64.len() + 128);
    let chunks: Vec<&str> = b64
        .as_bytes()
        .chunks(4096)
        .map(|c| std::str::from_utf8(c).unwrap_or(""))
        .collect();
    for (idx, chunk) in chunks.iter().enumerate() {
        let more = if idx + 1 < chunks.len() { 1 } else { 0 };
        if idx == 0 {
            let _ = write!(
                out,
                "\x1b_Ga=T,f=32,s={},v={},c={cols},r={rows},i={id},C=1,q=2,m={more};{chunk}\x1b\\",
                img.width, img.height
            );
        } else {
            let _ = write!(out, "\x1b_Gm={more};{chunk}\x1b\\");
        }
    }
    out
}

pub fn kitty_delete_all() -> &'static str {
    "\x1b_Ga=d,d=A,q=2\x1b\\"
}

pub fn kitty_delete_id(id: u32) -> String {
    format!("\x1b_Ga=d,d=I,i={id},q=2\x1b\\")
}

/// Encode a square RGBA image as a full-color RLE Sixel sequence matted onto `matte_rgb`.
pub fn encode_sixel(img: &RgbaImage, matte_rgb: [u8; 3]) -> String {
    encode_sixel_opts(img, MAX_COLORS, matte_rgb)
}

/// Encode a 20x20 picker miniature (fits exactly 2x1 cells on Windows Terminal's 10x20 Sixel grid).
pub fn encode_sixel_mini(img: &RgbaImage, matte_rgb: [u8; 3]) -> String {
    encode_sixel_opts(img, 24, matte_rgb)
}

fn encode_sixel_opts(img: &RgbaImage, max_colors: usize, matte_rgb: [u8; 3]) -> String {
    let wi = img.width as usize;
    let hi = img.height as usize;

    let mut work: Vec<[f32; 3]> = Vec::with_capacity(wi * hi);
    let mut sample: Vec<Rgb> = Vec::with_capacity(wi * hi / 4 + 1);
    let stride = if wi * hi > 4000 { 4 } else { 1 };
    for (idx, p) in img.data.chunks_exact(4).enumerate() {
        let a = p[3] as f32 / 255.0;
        let r = p[0] as f32 * a + matte_rgb[0] as f32 * (1.0 - a);
        let g = p[1] as f32 * a + matte_rgb[1] as f32 * (1.0 - a);
        let b = p[2] as f32 * a + matte_rgb[2] as f32 * (1.0 - a);
        work.push([r, g, b]);
        if idx % stride == 0 {
            sample.push(Rgb {
                r: r.clamp(0.0, 255.0) as u8,
                g: g.clamp(0.0, 255.0) as u8,
                b: b.clamp(0.0, 255.0) as u8,
            });
        }
    }

    let palette = build_palette(&sample, max_colors.clamp(2, MAX_COLORS));
    let mut indexed = vec![0u8; wi * hi];
    for y in 0..hi {
        for x in 0..wi {
            let i = y * wi + x;
            let [r, g, b] = work[i];
            let ci = nearest(&palette, r, g, b);
            indexed[i] = ci as u8;
            let pr = palette[ci].r as f32;
            let pg = palette[ci].g as f32;
            let pb = palette[ci].b as f32;
            let er = r - pr;
            let eg = g - pg;
            let eb = b - pb;
            let mut spread = |nx: isize, ny: isize, wt: f32| {
                if nx >= 0 && (nx as usize) < wi && ny >= 0 && (ny as usize) < hi {
                    let ni = ny as usize * wi + nx as usize;
                    work[ni][0] = (work[ni][0] + er * wt).clamp(0.0, 255.0);
                    work[ni][1] = (work[ni][1] + eg * wt).clamp(0.0, 255.0);
                    work[ni][2] = (work[ni][2] + eb * wt).clamp(0.0, 255.0);
                }
            };
            let xi = x as isize;
            let yi = y as isize;
            spread(xi + 1, yi, 7.0 / 16.0);
            spread(xi - 1, yi + 1, 3.0 / 16.0);
            spread(xi, yi + 1, 5.0 / 16.0);
            spread(xi + 1, yi + 1, 1.0 / 16.0);
        }
    }

    use std::fmt::Write;
    let mut out = String::with_capacity(wi * hi / 2);
    let _ = write!(out, "\x1bP0;1;0q\"1;1;{wi};{hi}");
    for (i, c) in palette.iter().enumerate() {
        let r = (c.r as u32 * 100 + 127) / 255;
        let g = (c.g as u32 * 100 + 127) / 255;
        let b = (c.b as u32 * 100 + 127) / 255;
        let _ = write!(out, "#{i};2;{r};{g};{b}");
    }

    let mut present = [false; MAX_COLORS];
    let mut masks = vec![0u8; wi];
    for band in (0..hi).step_by(6) {
        let band_h = (hi - band).min(6);
        present.fill(false);
        for dy in 0..band_h {
            let row = &indexed[(band + dy) * wi..(band + dy + 1) * wi];
            for &c in row {
                present[c as usize] = true;
            }
        }
        let mut first_col = true;
        for ci in 0..palette.len() {
            if !present[ci] {
                continue;
            }
            if !first_col {
                out.push('$');
            }
            first_col = false;
            let _ = write!(out, "#{ci}");
            masks.fill(0);
            for dy in 0..band_h {
                let bit = 1u8 << dy;
                let row = &indexed[(band + dy) * wi..(band + dy + 1) * wi];
                for x in 0..wi {
                    if row[x] as usize == ci {
                        masks[x] |= bit;
                    }
                }
            }
            let mut x = 0usize;
            while x < wi {
                let v = masks[x];
                let mut end = x + 1;
                while end < wi && masks[end] == v {
                    end += 1;
                }
                push_rle(&mut out, b'?' + v, end - x);
                x = end;
            }
        }
        if band + 6 < hi {
            out.push('-');
        }
    }
    out.push_str("\x1b\\");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_valid_sixel_with_raster_attrs_and_terminator() {
        let img = RgbaImage {
            width: 48,
            height: 48,
            data: vec![0u8; 48 * 48 * 4],
        };
        let s = encode_sixel(&img, [0x13, 0x11, 0x15]);
        assert!(s.starts_with("\x1bP0;1;0q\"1;1;48;48"));
        assert!(s.ends_with("\x1b\\"));
        let mini = RgbaImage {
            width: 20,
            height: 20,
            data: vec![0u8; 20 * 20 * 4],
        };
        let m = encode_sixel_mini(&mini, [0x13, 0x11, 0x15]);
        assert!(m.starts_with("\x1bP0;1;0q\"1;1;20;20"));
        assert!(m.ends_with("\x1b\\"));
    }

    #[test]
    fn encodes_valid_kitty_graphics_and_base64() {
        assert_eq!(base64_encode(b"Man"), "TWFu");
        assert_eq!(base64_encode(b"Ma"), "TWE=");
        assert_eq!(base64_encode(b"M"), "TQ==");
        let img = RgbaImage {
            width: 2,
            height: 2,
            data: vec![255u8; 16],
        };
        let k = encode_kitty(&img, 42, 2, 1);
        assert!(k.starts_with("\x1b_Ga=T,f=32,s=2,v=2,c=2,r=1,i=42,C=1,q=2,m=0;"));
        assert!(k.ends_with("\x1b\\"));
    }

    #[test]
    fn art_geometry_fits_inside_cell_bounds_and_six_px_bands() {
        for (cw, ch) in [(8u32, 16u32), (9, 19), (10, 20), (11, 23), (12, 24)] {
            let (side, cols, rows) = compute_art_geometry(35, 10, cw, ch, false);
            assert_eq!(side % 6, 0, "Sixel height must align to 6px bands");
            assert!(side <= 10 * ch, "must not overflow vertically onto waveform");
            assert!(side <= 33 * cw, "must leave horizontal padding inside right panel");
            assert!(cols <= 35 && rows <= 10);
            let mini = compute_mini_side_px(cw, ch, false);
            assert_eq!(mini % 6, 0);
            assert!(mini <= ch && mini <= cw * 2);
        }
    }
}
