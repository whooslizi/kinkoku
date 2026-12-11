//! Image decoding into the two forms kinkoku needs: 8-bit gray (pages) and premultiplied RGBA
//! (canvas). Gray values follow Go's image/draw + color.GrayModel on the type Go's decoders
//! return, so pages match the Go binary.

use std::io::Cursor;

#[derive(Debug)]
pub struct DecodeError(pub String);

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DecodeError {}

fn err(e: impl std::fmt::Display) -> DecodeError {
    DecodeError(e.to_string())
}

pub struct Gray {
    pub w: usize,
    pub h: usize,
    pub pix: Vec<u8>,
}

/// Premultiplied 8-bit RGBA, like Go's image.RGBA.
#[derive(Clone, Debug, PartialEq)]
pub struct Rgba {
    pub w: usize,
    pub h: usize,
    pub pix: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    Jpeg,
    Png,
    Gif,
    Webp,
}

/// image.Decode's format sniffing.
pub fn sniff(b: &[u8]) -> Option<Format> {
    if b.starts_with(b"\xff\xd8") {
        Some(Format::Jpeg)
    } else if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(Format::Png)
    } else if b.len() >= 6 && b.starts_with(b"GIF8") && (b[4] == b'7' || b[4] == b'9') && b[5] == b'a' {
        Some(Format::Gif)
    } else if b.len() >= 15 && b.starts_with(b"RIFF") && &b[8..15] == b"WEBPVP8" {
        Some(Format::Webp)
    } else {
        None
    }
}

/// color.GrayModel on premultiplied 16-bit RGB.
#[inline(always)]
fn gray16(r: u32, g: u32, b: u32) -> u8 {
    ((19595 * r + 38470 * g + 7471 * b + (1 << 15)) >> 24) as u8
}

impl Rgba {
    /// draw.Draw onto an *image.Gray: GrayModel of the premultiplied color, alpha ignored.
    pub fn to_gray(&self) -> Gray {
        let pix = self.pix.as_chunks::<4>().0.iter().map(|p| gray16(p[0] as u32 * 0x101, p[1] as u32 * 0x101, p[2] as u32 * 0x101)).collect();
        Gray { w: self.w, h: self.h, pix }
    }
}

/// A decoded image in the shape Go's decoder would have returned it.
enum Raw {
    Gray(Vec<u8>),
    /// Paletted, with premultiplied 16-bit entries.
    Pal(Vec<u8>, Vec<[u32; 4]>),
    /// Any other type, already converted to premultiplied 16-bit RGBA (Go's RGBA64At).
    Rgba64(Vec<[u16; 4]>),
    /// YCbCr 4:2:0 with chroma planes of stride cs (WebP lossy), optional straight alpha.
    Yuv {
        y: Vec<u8>,
        ys: usize,
        u: Vec<u8>,
        v: Vec<u8>,
        cs: usize,
        a: Option<Vec<u8>>,
    },
}

struct Img {
    w: usize,
    h: usize,
    raw: Raw,
}

fn premul(c: [u32; 4]) -> [u32; 4] {
    // NRGBA(64).RGBA(): straight 16-bit channels times alpha
    let a = c[3];
    if a == 0xffff {
        return c;
    }
    [c[0] * a / 0xffff, c[1] * a / 0xffff, c[2] * a / 0xffff, a]
}

/// color.YCbCr.RGBA().
fn ycbcr(y: u8, cb: u8, cr: u8) -> [u32; 3] {
    let yy1 = y as i32 * 0x10101;
    let (cb1, cr1) = (cb as i32 - 128, cr as i32 - 128);
    let clamp = |v: i32| -> u32 { if (v as u32) & 0xff00_0000 == 0 { (v >> 8) as u32 } else { (!(v >> 31) & 0xffff) as u32 } };
    [clamp(yy1 + 91881 * cr1), clamp(yy1 - 22554 * cb1 - 46802 * cr1), clamp(yy1 + 116130 * cb1)]
}

impl Img {
    fn gray(self) -> Gray {
        let (w, h) = (self.w, self.h);
        let pix = match self.raw {
            Raw::Gray(p) => p,
            Raw::Pal(idx, pal) => {
                let mut lut = [0u8; 256];
                for (l, c) in lut.iter_mut().zip(&pal) {
                    *l = gray16(c[0], c[1], c[2]);
                }
                idx.iter().map(|&i| lut[i as usize]).collect()
            }
            Raw::Rgba64(p) => p.iter().map(|c| gray16(c[0] as u32, c[1] as u32, c[2] as u32)).collect(),
            Raw::Yuv { y, ys, u, v, cs, a: None } => {
                let _ = (u, v, cs);
                let mut out = Vec::with_capacity(w * h);
                for row in y.chunks(ys).take(h) {
                    out.extend_from_slice(&row[..w]);
                }
                out
            }
            Raw::Yuv { y, ys, u, v, cs, a: Some(a) } => {
                let mut out = Vec::with_capacity(w * h);
                for j in 0..h {
                    for i in 0..w {
                        let c = ycbcr(y[j * ys + i], u[j / 2 * cs + i / 2], v[j / 2 * cs + i / 2]);
                        let p = premul([c[0], c[1], c[2], a[j * w + i] as u32 * 0x101]);
                        out.push(gray16(p[0], p[1], p[2]));
                    }
                }
                out
            }
        };
        Gray { w, h, pix }
    }

    fn rgba(self) -> Rgba {
        let (w, h) = (self.w, self.h);
        let mut pix = Vec::with_capacity(w * h * 4);
        let mut push = |c: [u32; 4]| pix.extend_from_slice(&[(c[0] >> 8) as u8, (c[1] >> 8) as u8, (c[2] >> 8) as u8, (c[3] >> 8) as u8]);
        match self.raw {
            Raw::Gray(p) => p.iter().for_each(|&g| push([g as u32 * 0x101, g as u32 * 0x101, g as u32 * 0x101, 0xffff])),
            Raw::Pal(idx, pal) => idx.iter().for_each(|&i| push(pal.get(i as usize).copied().unwrap_or([0, 0, 0, 0xffff]))),
            Raw::Rgba64(p) => p.iter().for_each(|c| push([c[0] as u32, c[1] as u32, c[2] as u32, c[3] as u32])),
            Raw::Yuv { y, ys, u, v, cs, a } => {
                for j in 0..h {
                    for i in 0..w {
                        let c = ycbcr(y[j * ys + i], u[j / 2 * cs + i / 2], v[j / 2 * cs + i / 2]);
                        let al = a.as_ref().map_or(0xffff, |a| a[j * w + i] as u32 * 0x101);
                        push(premul([c[0], c[1], c[2], al]));
                    }
                }
            }
        }
        Rgba { w, h, pix }
    }
}

/// Decodes to gray. JPEGs decode straight to their luma plane.
pub fn gray(b: &[u8]) -> Result<Gray, DecodeError> {
    match sniff(b) {
        Some(Format::Jpeg) => {
            let (w, h, pix) = jpeg(b, zune_core::colorspace::ColorSpace::Luma)?;
            Ok(Gray { w, h, pix })
        }
        Some(f) => Ok(decode_raw(b, f)?.gray()),
        None => Err(err("image: unknown format")),
    }
}

pub fn rgba(b: &[u8]) -> Result<Rgba, DecodeError> {
    match sniff(b) {
        // GO-COMPAT: Go converts JPEG YCbCr with nearest chroma; zune-jpeg upsamples, so canvas
        // colors from JPEG sources can differ by a level or two. Pages (gray) are unaffected.
        Some(Format::Jpeg) => {
            let (w, h, rgb) = jpeg(b, zune_core::colorspace::ColorSpace::RGBA)?;
            Ok(Rgba { w, h, pix: rgb })
        }
        Some(f) => Ok(decode_raw(b, f)?.rgba()),
        None => Err(err("image: unknown format")),
    }
}

/// Width and height without decoding pixels.
pub fn dimensions(b: &[u8]) -> Result<(usize, usize), DecodeError> {
    match sniff(b) {
        Some(Format::Jpeg) => {
            let mut d = zune_jpeg::JpegDecoder::new_with_options(Cursor::new(b), jpeg_opts(zune_core::colorspace::ColorSpace::Luma));
            d.decode_headers().map_err(err)?;
            let i = d.info().ok_or_else(|| err("jpeg: no header"))?;
            Ok((i.width as usize, i.height as usize))
        }
        Some(Format::Png) => {
            let r = png::Decoder::new(Cursor::new(b)).read_info().map_err(err)?;
            Ok((r.info().width as usize, r.info().height as usize))
        }
        Some(f) => {
            let i = decode_raw(b, f)?;
            Ok((i.w, i.h))
        }
        None => Err(err("image: unknown format")),
    }
}

fn jpeg_opts(cs: zune_core::colorspace::ColorSpace) -> zune_core::options::DecoderOptions {
    zune_core::options::DecoderOptions::default().jpeg_set_out_colorspace(cs).set_max_width(1 << 16).set_max_height(1 << 16)
}

fn jpeg(b: &[u8], cs: zune_core::colorspace::ColorSpace) -> Result<(usize, usize, Vec<u8>), DecodeError> {
    // GO-COMPAT: zune-jpeg's IDCT is not Go's; a pixel can differ by one gray level.
    let mut d = zune_jpeg::JpegDecoder::new_with_options(Cursor::new(b), jpeg_opts(cs));
    let pix = d.decode().map_err(err)?;
    let i = d.info().ok_or_else(|| err("jpeg: no header"))?;
    Ok((i.width as usize, i.height as usize, pix))
}

fn decode_raw(b: &[u8], f: Format) -> Result<Img, DecodeError> {
    match f {
        Format::Png => png_raw(b),
        Format::Gif => gif_raw(b),
        Format::Webp => webp_raw(b),
        Format::Jpeg => unreachable!(),
    }
}

fn png_raw(b: &[u8]) -> Result<Img, DecodeError> {
    use png::{BitDepth, ColorType};
    let mut dec = png::Decoder::new(Cursor::new(b));
    dec.set_transformations(png::Transformations::IDENTITY);
    let mut r = dec.read_info().map_err(err)?;
    let mut buf = vec![0; r.output_buffer_size().ok_or_else(|| err("png: image too large"))?];
    let out = r.next_frame(&mut buf).map_err(err)?;
    let info = r.info();
    let (w, h, ls) = (out.width as usize, out.height as usize, out.line_size);
    let depth = out.bit_depth as u8 as usize;
    let trns = info.trns.as_deref().map(<[u8]>::to_vec);
    let rows = buf.chunks(ls).take(h);
    // Samples of one row at depth < 8, unpacked.
    let unpack = |row: &[u8], out: &mut Vec<u8>| {
        let per = 8 / depth;
        for x in 0..w {
            let byte = row[x / per];
            let shift = 8 - depth * (x % per + 1);
            out.push((byte >> shift) & ((1u16 << depth) - 1) as u8);
        }
    };
    let be16 = |s: &[u8], i: usize| u16::from_be_bytes([s[2 * i], s[2 * i + 1]]);
    let raw = match out.color_type {
        ColorType::Indexed => {
            let plte = info.palette.as_deref().unwrap_or(&[]);
            let pal: Vec<[u32; 4]> = plte
                .chunks(3)
                .enumerate()
                .map(|(i, c)| {
                    let a = trns.as_ref().and_then(|t| t.get(i)).copied().unwrap_or(0xff) as u32;
                    premul([c[0] as u32 * 0x101, c[1] as u32 * 0x101, c[2] as u32 * 0x101, a * 0x101])
                })
                .collect();
            let mut idx = Vec::with_capacity(w * h);
            for row in rows {
                if depth == 8 {
                    idx.extend_from_slice(&row[..w]);
                } else {
                    unpack(row, &mut idx);
                }
            }
            // Go rejects pixels that point past the palette ("invalid format: palette index").
            if idx.iter().any(|&i| i as usize >= pal.len()) {
                return Err(err("png: invalid format: palette index"));
            }
            Raw::Pal(idx, pal)
        }
        ColorType::Grayscale if depth <= 8 => {
            let mut g = Vec::with_capacity(w * h);
            for row in rows {
                if depth == 8 {
                    g.extend_from_slice(&row[..w]);
                } else {
                    unpack(row, &mut g);
                }
            }
            let key = trns.as_ref().filter(|t| t.len() >= 2).map(|t| u16::from_be_bytes([t[0], t[1]]));
            let scale = [1, 0xff, 0x55, 1, 0x11, 1, 1, 1, 1][depth];
            match key {
                // Go: a gray image with tRNS decodes to NRGBA
                Some(k) => Raw::Rgba64(
                    g.iter()
                        .map(|&v| {
                            let c = (v * scale) as u16 * 0x101;
                            if v as u16 == k { [0, 0, 0, 0] } else { [c, c, c, 0xffff] }
                        })
                        .collect(),
                ),
                None => {
                    if scale != 1 {
                        g.iter_mut().for_each(|v| *v *= scale);
                    }
                    Raw::Gray(g)
                }
            }
        }
        _ => {
            let key: Option<Vec<u16>> = trns.as_ref().map(|t| t.chunks(2).map(|c| u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)])).collect());
            let mut px = Vec::with_capacity(w * h);
            for row in rows {
                for x in 0..w {
                    let c: [u32; 4] = match (out.color_type, out.bit_depth) {
                        (ColorType::Grayscale, _) => {
                            let v = be16(row, x);
                            let t = key.as_ref().is_some_and(|k| k.first() == Some(&v));
                            let v = v as u32;
                            [v, v, v, if t { 0 } else { 0xffff }]
                        }
                        (ColorType::GrayscaleAlpha, BitDepth::Eight) => {
                            let v = row[2 * x] as u32 * 0x101;
                            [v, v, v, row[2 * x + 1] as u32 * 0x101]
                        }
                        (ColorType::GrayscaleAlpha, _) => {
                            let v = be16(row, 2 * x) as u32;
                            [v, v, v, be16(row, 2 * x + 1) as u32]
                        }
                        (ColorType::Rgb, BitDepth::Eight) => {
                            let s = &row[3 * x..3 * x + 3];
                            let t = key.as_ref().is_some_and(|k| k.len() >= 3 && k[0] == s[0] as u16 && k[1] == s[1] as u16 && k[2] == s[2] as u16);
                            [s[0] as u32 * 0x101, s[1] as u32 * 0x101, s[2] as u32 * 0x101, if t { 0 } else { 0xffff }]
                        }
                        (ColorType::Rgb, _) => {
                            let (r, g, b) = (be16(row, 3 * x), be16(row, 3 * x + 1), be16(row, 3 * x + 2));
                            let t = key.as_ref().is_some_and(|k| k.len() >= 3 && k[0] == r && k[1] == g && k[2] == b);
                            [r as u32, g as u32, b as u32, if t { 0 } else { 0xffff }]
                        }
                        (ColorType::Rgba, BitDepth::Eight) => {
                            let s = &row[4 * x..4 * x + 4];
                            [s[0] as u32 * 0x101, s[1] as u32 * 0x101, s[2] as u32 * 0x101, s[3] as u32 * 0x101]
                        }
                        (ColorType::Rgba, _) => {
                            [be16(row, 4 * x) as u32, be16(row, 4 * x + 1) as u32, be16(row, 4 * x + 2) as u32, be16(row, 4 * x + 3) as u32]
                        }
                        (ColorType::Indexed, _) => unreachable!(),
                    };
                    let p = premul(c);
                    px.push([p[0] as u16, p[1] as u16, p[2] as u16, p[3] as u16]);
                }
            }
            Raw::Rgba64(px)
        }
    };
    Ok(Img { w, h, raw })
}

fn gif_raw(b: &[u8]) -> Result<Img, DecodeError> {
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::Indexed);
    opts.check_frame_consistency(false);
    let mut d = opts.read_info(Cursor::new(b)).map_err(err)?;
    let global = d.global_palette().map(<[u8]>::to_vec);
    let f = d.read_next_frame().map_err(err)?.ok_or_else(|| err("gif: no frame"))?;
    let plte = f.palette.clone().or(global).ok_or_else(|| err("gif: no color table"))?;
    let mut pal: Vec<[u32; 4]> = plte.chunks(3).map(|c| [c[0] as u32 * 0x101, c[1] as u32 * 0x101, c[2] as u32 * 0x101, 0xffff]).collect();
    if let Some(t) = f.transparent
        && let Some(e) = pal.get_mut(t as usize)
    {
        *e = [0, 0, 0, 0];
    }
    // Go's gif.Decode returns the first frame at its own bounds.
    let (w, h) = (f.width as usize, f.height as usize);
    if f.buffer.iter().any(|&i| i as usize >= pal.len()) {
        return Err(err("gif: invalid pixel value"));
    }
    Ok(Img { w, h, raw: Raw::Pal(f.buffer.to_vec(), pal) })
}

/// RIFF chunks of a WebP file.
fn webp_chunks(b: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut out = Vec::new();
    let mut p = 12;
    while p + 8 <= b.len() {
        let id = &b[p..p + 4];
        let n = u32::from_le_bytes([b[p + 4], b[p + 5], b[p + 6], b[p + 7]]) as usize;
        let end = (p + 8).saturating_add(n).min(b.len());
        out.push((id, &b[p + 8..end]));
        p = end + (n & 1);
    }
    out
}

fn webp_raw(b: &[u8]) -> Result<Img, DecodeError> {
    let chunks = webp_chunks(b);
    let vp8 = chunks.iter().find(|c| c.0 == b"VP8 ").map(|c| c.1);
    let has_alpha = chunks.iter().any(|c| c.0 == b"ALPH");
    if let Some(data) = vp8 {
        // Go's x/image/webp returns the lossy frame as YCbCr (NYCbCrA with ALPH).
        let f = image_webp::vp8::Vp8Decoder::decode_frame(Cursor::new(data)).map_err(err)?;
        let (w, h) = (f.width as usize, f.height as usize);
        let ys = w.div_ceil(16) * 16;
        let a = if has_alpha {
            let mut d = image_webp::WebPDecoder::new(Cursor::new(b)).map_err(err)?;
            let mut rgba = vec![0; d.output_buffer_size().ok_or_else(|| err("webp: too large"))?];
            d.read_image(&mut rgba).map_err(err)?;
            Some(rgba.chunks(4).map(|p| p[3]).collect())
        } else {
            None
        };
        return Ok(Img { w, h, raw: Raw::Yuv { y: f.ybuf, ys, u: f.ubuf, v: f.vbuf, cs: ys / 2, a } });
    }
    // Lossless: Go returns NRGBA.
    let mut d = image_webp::WebPDecoder::new(Cursor::new(b)).map_err(err)?;
    let (w, h) = d.dimensions();
    let mut buf = vec![0; d.output_buffer_size().ok_or_else(|| err("webp: too large"))?];
    d.read_image(&mut buf).map_err(err)?;
    let bpp = if d.has_alpha() { 4 } else { 3 };
    let px = buf
        .chunks(bpp)
        .map(|s| {
            let a = if bpp == 4 { s[3] as u32 * 0x101 } else { 0xffff };
            let p = premul([s[0] as u32 * 0x101, s[1] as u32 * 0x101, s[2] as u32 * 0x101, a]);
            [p[0] as u16, p[1] as u16, p[2] as u16, p[3] as u16]
        })
        .collect();
    Ok(Img { w: w as usize, h: h as usize, raw: Raw::Rgba64(px) })
}
