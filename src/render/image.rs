//! Pure-Rust post-processing: rotate/resize/crop, dither/posterize, PNG and BMP3 writers (spec jobs.md §3.4-3.7).
use anyhow::{Result, anyhow, bail};
use image::{RgbaImage, imageops};

use super::mold::Mold;

/// Palette-indexed result, the common currency of the writers.
#[derive(Debug, Clone)]
pub struct Indexed {
    pub width: u32,
    pub height: u32,
    pub palette: Vec<[u8; 3]>,
    pub data: Vec<u8>,
}

impl Indexed {
    /// Bits per pixel needed for the palette (1, 2, 4 or 8).
    pub fn bits(&self) -> u8 {
        match self.palette.len() {
            0..=2 => 1,
            3..=4 => 2,
            5..=16 => 4,
            _ => 8,
        }
    }

    fn is_even_gray(&self) -> bool {
        let n = self.palette.len();
        n == 1 << self.bits() && self.palette.iter().enumerate().all(|(i, p)| p[0] == p[1] && p[1] == p[2] && p[0] as usize == i * 255 / (n - 1))
    }
}

/// Shared ops, then mode-specific quantization. Returns the indexed image; encode with [`encode`].
pub fn convert(input: &[u8], mold: &Mold) -> Result<Indexed> {
    let img = image::load_from_memory(input)?.to_rgba8();
    let img = prepare(img, mold)?;
    if mold.color() { color(img, mold) } else { mono(img, mold) }
}

/// Convert and encode per the mold's mime type (png | bmp->BMP3).
pub fn render_bytes(input: &[u8], mold: &Mold) -> Result<Vec<u8>> {
    encode(&convert(input, mold)?, mold.subtype())
}

pub fn encode(img: &Indexed, subtype: &str) -> Result<Vec<u8>> {
    match subtype {
        "bmp" => Ok(write_bmp3(img)),
        _ => write_png(img),
    }
}

fn prepare(mut img: RgbaImage, mold: &Mold) -> Result<RgbaImage> {
    img = match mold.rotation.rem_euclid(360) {
        0 => img,
        90 => imageops::rotate90(&img),
        180 => imageops::rotate180(&img),
        270 => imageops::rotate270(&img),
        r => bail!("Unsupported rotation: {r}"),
    };
    if img.dimensions() != (mold.width, mold.height) {
        img = imageops::resize(&img, mold.width, mold.height, imageops::FilterType::Lanczos3);
    }
    if mold.offset_x != 0 || mold.offset_y != 0 {
        // IM `-crop WxH+ox+oy` without +repage yields (W-ox)x(H-oy)
        let (w, h) = (mold.width.saturating_sub(mold.offset_x).max(1), mold.height.saturating_sub(mold.offset_y).max(1));
        img = imageops::crop_imm(&img, mold.offset_x, mold.offset_y, w, h).to_image();
    }
    Ok(img)
}

fn levels_palette(levels: usize) -> Vec<[u8; 3]> {
    (0..levels)
        .map(|i| {
            let v = (i * 255 + (levels - 1) / 2) / (levels - 1);
            [v as u8; 3]
        })
        .collect()
}

fn mono(img: RgbaImage, mold: &Mold) -> Result<Indexed> {
    let bd = mold.bit_depth;
    let (w, h) = img.dimensions();
    let gray: Vec<[f32; 3]> = img
        .pixels()
        .map(|p| {
            let g = (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32) / 255.0;
            [g; 3]
        })
        .collect();
    let grays = if mold.grays > 1 { mold.grays as usize } else { 1usize << bd.min(8) };
    let (levels, diffuse) = match (bd, mold.dither()) {
        (1, true) => (2, true),
        (2..=4, true) => (grays, true),
        (8, true) => (256, false),
        (1, false) => (2, true),
        (2..=8, false) => (grays, false),
        _ => bail!("Unsupported monochrome bit depth: {bd}"),
    };
    let palette = levels_palette(levels);
    let pal_f: Vec<[f32; 3]> = palette.iter().map(|p| [p[0] as f32 / 255.0; 3]).collect();
    let data = quantize(gray, w as usize, h as usize, &pal_f, diffuse);
    Ok(Indexed { width: w, height: h, palette, data })
}

fn color(img: RgbaImage, mold: &Mold) -> Result<Indexed> {
    let palette = mold.color_codes.iter().map(|c| parse_hex(c)).collect::<Result<Vec<_>>>()?;
    let (w, h) = img.dimensions();
    let px: Vec<[f32; 3]> = img
        .pixels()
        .map(|p| {
            let (hh, s, v) = rgb_to_hsv(p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0);
            hsv_to_rgb(hh, s, sigmoidal(v, 5.0, 0.5))
        })
        .collect();
    let pal_f: Vec<[f32; 3]> = palette.iter().map(|p| [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]).collect();
    let data = quantize(px, w as usize, h as usize, &pal_f, true);
    Ok(Indexed { width: w, height: h, palette, data })
}

fn parse_hex(c: &str) -> Result<[u8; 3]> {
    let s = c.trim().trim_start_matches('#');
    let s = if s.len() == 3 { s.chars().flat_map(|c| [c, c]).collect() } else { s.to_owned() };
    if s.len() < 6 || !s.is_char_boundary(6) {
        bail!("Invalid color code: {c}");
    }
    let n = u32::from_str_radix(&s[..6], 16).map_err(|_| anyhow!("Invalid color code: {c}"))?;
    Ok([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

fn sigmoidal(x: f32, k: f32, m: f32) -> f32 {
    let s = |v: f32| 1.0 / (1.0 + (-k * v).exp());
    ((s(x - m) - s(-m)) / (s(1.0 - m) - s(-m))).clamp(0.0, 1.0)
}

fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h, if max == 0.0 { 0.0 } else { d / max }, max)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let c = v * s;
    let x = c * (1.0 - ((h % 2.0) - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [r + m, g + m, b + m]
}

fn nearest(p: &[f32; 3], pal: &[[f32; 3]]) -> usize {
    let mut best = (0, f32::MAX);
    for (i, c) in pal.iter().enumerate() {
        let d = (0..3).map(|k| (p[k] - c[k]).powi(2)).sum::<f32>();
        if d < best.1 {
            best = (i, d);
        }
    }
    best.0
}

/// Floyd-Steinberg (raster order, 7/3/5/1 over 16) or plain nearest-colour mapping.
fn quantize(mut px: Vec<[f32; 3]>, w: usize, h: usize, pal: &[[f32; 3]], diffuse: bool) -> Vec<u8> {
    let mut out = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let old = px[i];
            let n = nearest(&old, pal);
            out[i] = n as u8;
            if !diffuse {
                continue;
            }
            let err: [f32; 3] = std::array::from_fn(|k| old[k] - pal[n][k]);
            let mut add = |dx: isize, dy: usize, f: f32| {
                let nx = x as isize + dx;
                if nx >= 0 && (nx as usize) < w && y + dy < h {
                    let t = &mut px[(y + dy) * w + nx as usize];
                    for k in 0..3 {
                        t[k] += err[k] * f;
                    }
                }
            };
            add(1, 0, 7.0 / 16.0);
            add(-1, 1, 3.0 / 16.0);
            add(0, 1, 5.0 / 16.0);
            add(1, 1, 1.0 / 16.0);
        }
    }
    out
}

fn pack_row(row: &[u8], bits: u8, pad_to: usize) -> Vec<u8> {
    let per = 8 / bits as usize;
    let mut out = vec![0u8; row.len().div_ceil(per).div_ceil(pad_to) * pad_to];
    for (i, &v) in row.iter().enumerate() {
        out[i / per] |= v << (8 - bits as usize * (i % per + 1));
    }
    out
}

pub fn write_png(img: &Indexed) -> Result<Vec<u8>> {
    let bits = img.bits();
    let mut buf = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut buf, img.width, img.height);
        enc.set_depth(match bits {
            1 => png::BitDepth::One,
            2 => png::BitDepth::Two,
            4 => png::BitDepth::Four,
            _ => png::BitDepth::Eight,
        });
        enc.set_compression(png::Compression::Best);
        let gray = img.is_even_gray();
        if gray {
            enc.set_color(png::ColorType::Grayscale);
        } else {
            enc.set_color(png::ColorType::Indexed);
            enc.set_palette(img.palette.iter().flatten().copied().collect::<Vec<u8>>());
        }
        let mut w = enc.write_header()?;
        let mut data = Vec::new();
        for row in img.data.chunks(img.width as usize) {
            data.extend(pack_row(row, bits, 1));
        }
        w.write_image_data(&data)?;
    }
    Ok(buf)
}

/// BMP3: 14B header + 40B BITMAPINFOHEADER + BGRA colour table + bottom-up rows padded to 4 bytes.
pub fn write_bmp3(img: &Indexed) -> Vec<u8> {
    let bits = img.bits();
    let table = 4 * img.palette.len();
    let rows: Vec<Vec<u8>> = img.data.chunks(img.width as usize).rev().map(|r| pack_row(r, bits, 4)).collect();
    let size: usize = rows.iter().map(Vec::len).sum();
    let off = 54 + table;
    let mut o = Vec::with_capacity(off + size);
    o.extend(b"BM");
    o.extend(((off + size) as u32).to_le_bytes());
    o.extend([0u8; 4]);
    o.extend((off as u32).to_le_bytes());
    o.extend(40u32.to_le_bytes());
    o.extend((img.width as i32).to_le_bytes());
    o.extend((img.height as i32).to_le_bytes());
    o.extend(1u16.to_le_bytes());
    o.extend((bits as u16).to_le_bytes());
    o.extend(0u32.to_le_bytes());
    o.extend((size as u32).to_le_bytes());
    o.extend([0u8; 8]);
    o.extend((img.palette.len() as u32).to_le_bytes());
    o.extend(0u32.to_le_bytes());
    for p in &img.palette {
        o.extend([p[2], p[1], p[0], 0]);
    }
    rows.into_iter().for_each(|r| o.extend(r));
    o
}

/// (width, height, bit depth) of a stored PNG/BMP, from the header.
pub fn inspect(bytes: &[u8]) -> Result<(u32, u32, u8)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.len() >= 26 {
        let be = |i: usize| u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap());
        return Ok((be(16), be(20), bytes[24]));
    }
    if bytes.starts_with(b"BM") && bytes.len() >= 30 {
        let le = |i: usize| i32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        return Ok((le(18).unsigned_abs(), le(22).unsigned_abs(), u16::from_le_bytes([bytes[28], bytes[29]]) as u8));
    }
    bail!("Unsupported image type (png or bmp only)")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mold(bd: u8, mode: &str, grays: i64, mime: &str) -> Mold {
        Mold { width: 8, height: 4, bit_depth: bd, grays, mode: Some(mode.into()), mime_type: mime.into(), name: "t".into(), ..Default::default() }
    }

    fn gradient() -> Vec<u8> {
        let img = RgbaImage::from_fn(8, 4, |x, _| {
            let v = (x * 255 / 7) as u8;
            image::Rgba([v, v, v, 255])
        });
        let mut b = std::io::Cursor::new(Vec::new());
        img.write_to(&mut b, image::ImageFormat::Png).unwrap();
        b.into_inner()
    }

    #[tokio::test]
    async fn vga256_palette_renders_8_bit() {
        let pool = crate::db::memory().await.unwrap();
        let colors: String = sqlx::query_scalar("SELECT colors FROM palette WHERE name = 'vga-256'").fetch_one(&pool).await.unwrap();
        let codes: Vec<String> = serde_json::from_str(&colors).unwrap();
        assert_eq!(codes.len(), 256);
        for (i, c) in [(0, "#000000"), (8, "#808080"), (16, "#000000"), (17, "#00005F"), (24, "#005F87"), (231, "#FFFFFF"), (232, "#080808"), (255, "#EEEEEE")] {
            assert_eq!(codes[i], c, "index {i}");
        }
        let m = Mold { color_codes: codes, ..mold(8, "dither", 0, "image/png") };
        let out = render_bytes(&gradient(), &m).unwrap();
        assert_eq!(inspect(&out).unwrap(), (8, 4, 8));
    }

    #[test]
    fn one_bit_png_roundtrip() {
        let out = render_bytes(&gradient(), &mold(1, "dither", 2, "image/png")).unwrap();
        assert_eq!(inspect(&out).unwrap(), (8, 4, 1));
        let d = image::load_from_memory(&out).unwrap().to_luma8();
        assert!(d.pixels().all(|p| p[0] == 0 || p[0] == 255));
        assert_eq!(d.get_pixel(0, 0)[0], 0);
        assert_eq!(d.get_pixel(7, 0)[0], 255);
    }

    #[test]
    fn two_bit_gray_levels() {
        let out = render_bytes(&gradient(), &mold(2, "dither", 4, "image/png")).unwrap();
        assert_eq!(inspect(&out).unwrap().2, 2);
        let d = image::load_from_memory(&out).unwrap().to_luma8();
        assert!(d.pixels().all(|p| [0, 85, 170, 255].contains(&p[0])));
    }

    #[test]
    fn bmp3_layout_and_decode() {
        let out = render_bytes(&gradient(), &mold(1, "dither", 2, "image/bmp")).unwrap();
        assert_eq!(&out[..2], b"BM");
        assert_eq!(u32::from_le_bytes(out[14..18].try_into().unwrap()), 40);
        assert_eq!(inspect(&out).unwrap(), (8, 4, 1));
        assert_eq!(u32::from_le_bytes(out[2..6].try_into().unwrap()) as usize, out.len());
        let d = image::load_from_memory(&out).unwrap().to_luma8();
        assert_eq!(d.get_pixel(0, 0)[0], 0);
        assert_eq!(d.get_pixel(7, 3)[0], 255);
    }

    #[test]
    fn color_palette_indexed_png() {
        let mut m = mold(2, "dither", 0, "image/png");
        m.color_codes = vec!["#000000".into(), "#FFFFFF".into(), "#FF0000".into()];
        let red = {
            let img = RgbaImage::from_pixel(8, 4, image::Rgba([255, 0, 0, 255]));
            let mut b = std::io::Cursor::new(Vec::new());
            img.write_to(&mut b, image::ImageFormat::Png).unwrap();
            b.into_inner()
        };
        let out = render_bytes(&red, &m).unwrap();
        let d = image::load_from_memory(&out).unwrap().to_rgb8();
        assert!(d.pixels().all(|p| p.0 == [255, 0, 0]));
    }

    #[test]
    fn rotation_swaps_and_bad_depth_fails() {
        let mut m = mold(1, "dither", 2, "image/png");
        m.rotation = 90;
        m.width = 4;
        m.height = 8;
        let (w, h, _) = inspect(&render_bytes(&gradient(), &m).unwrap()).unwrap();
        assert_eq!((w, h), (4, 8));
        assert!(convert(&gradient(), &mold(5, "dither", 0, "image/png")).is_err());
        assert!(convert(&gradient(), &mold(0, "x", 0, "image/png")).is_err());
    }
}
