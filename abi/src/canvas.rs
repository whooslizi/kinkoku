//! canvas module (AidokuRunner Imports/Canvas.swift): enough of it for page descramblers.
//! Drawing reproduces x/image/draw's ApproxBiLinear transform with the Over operator.

use crate::image::{self, Img};
use crate::{Host, Obj, Registry, host_fn, read_bytes};
use std::sync::Arc;

pub const INVALID_CONTEXT: i32 = -1;
pub const INVALID_IMAGE_POINTER: i32 = -2;
pub const INVALID_IMAGE: i32 = -3;
pub const INVALID_SRC_RECT: i32 = -4;
pub const INVALID_BOUNDS: i32 = -6;
pub const INVALID_DATA: i32 = -11;

type Aff3 = [f64; 6];

const IDENTITY: Aff3 = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];

/// A drawing context. m maps user space to device pixels (origin top-left).
pub struct Canvas {
    pub img: Img,
    pub m: Aff3,
}

fn mul(a: &Aff3, b: &Aff3) -> Aff3 {
    [
        a[0] * b[0] + a[1] * b[3],
        a[0] * b[1] + a[1] * b[4],
        a[0] * b[2] + a[1] * b[5] + a[2],
        a[3] * b[0] + a[4] * b[3],
        a[3] * b[1] + a[4] * b[4],
        a[3] * b[2] + a[4] * b[5] + a[5],
    ]
}

fn invert(m: &Aff3) -> Aff3 {
    let m00 = m[4];
    let m01 = -m[1];
    let m02 = m[5] * m[1] - m[4] * m[2];
    let m10 = -m[3];
    let m11 = m[0];
    let m12 = m[3] * m[2] - m[5] * m[0];
    let det = m00 * m11 - m10 * m01;
    [m00 / det, m01 / det, m02 / det, m10 / det, m11 / det, m12 / det]
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x0: i64,
    y0: i64,
    x1: i64,
    y1: i64,
}

impl Rect {
    /// image.Rect: swaps so min <= max.
    fn new(x0: i64, y0: i64, x1: i64, y1: i64) -> Rect {
        Rect { x0: x0.min(x1), y0: y0.min(y1), x1: x0.max(x1), y1: y0.max(y1) }
    }
    fn empty(&self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }
    fn intersect(&self, o: &Rect) -> Rect {
        let r = Rect { x0: self.x0.max(o.x0), y0: self.y0.max(o.y0), x1: self.x1.min(o.x1), y1: self.y1.min(o.y1) };
        if r.empty() { Rect { x0: 0, y0: 0, x1: 0, y1: 0 } } else { r }
    }
}

fn transform_rect(m: &Aff3, r: &Rect) -> Rect {
    let mut d = Rect { x0: 0, y0: 0, x1: 0, y1: 0 };
    for (i, (x, y)) in [(r.x0, r.y0), (r.x1, r.y0), (r.x0, r.y1), (r.x1, r.y1)].into_iter().enumerate() {
        let (xf, yf) = (x as f64, y as f64);
        let mut dx = (m[0] * xf + m[1] * yf + m[2]).floor() as i64;
        let mut dy = (m[3] * xf + m[4] * yf + m[5]).floor() as i64;
        if i == 0 {
            d = Rect { x0: dx, y0: dy, x1: dx + 1, y1: dy + 1 };
            continue;
        }
        d.x0 = d.x0.min(dx);
        dx += 1;
        d.x1 = d.x1.max(dx);
        d.y0 = d.y0.min(dy);
        dy += 1;
        d.y1 = d.y1.max(dy);
    }
    d
}

/// Over-composites one premultiplied 16-bit sample onto an 8-bit destination pixel.
#[inline]
fn over(d: &mut [u8], p: [u32; 4]) {
    let pa1 = (0xffff - p[3]) * 0x101;
    for c in 0..4 {
        d[c] = ((d[c] as u32 * pa1 / 0xffff + p[c]) >> 8) as u8;
    }
}

impl Canvas {
    pub fn new(w: usize, h: usize) -> Canvas {
        Canvas { img: Img { w, h, pix: vec![0; w * h * 4] }, m: IDENTITY }
    }

    /// Draws src (whose bounds map to the dst rect in user space) through the context transform.
    fn draw(&mut self, src: &Img, dx: f32, dy: f32, dw: f32, dh: f32) {
        let place = [dw as f64 / src.w as f64, 0.0, dx as f64, 0.0, dh as f64 / src.h as f64, dy as f64];
        self.transform(&mul(&self.m, &place), src);
    }

    fn transform(&mut self, s2d: &Aff3, src: &Img) {
        let sr = Rect { x0: 0, y0: 0, x1: src.w as i64, y1: src.h as i64 };
        let bounds = Rect { x0: 0, y0: 0, x1: self.img.w as i64, y1: self.img.h as i64 };
        let stride = self.img.w * 4;
        // A pure integer translation is a Copy. GO-COMPAT: x/image passes sr.Min.X for the Y
        // origin too; sources here are always 0-based so it never shows.
        if s2d[0] == 1.0 && s2d[1] == 0.0 && s2d[3] == 0.0 && s2d[4] == 1.0 {
            let (tx, ty) = (s2d[2] as i64, s2d[5] as i64);
            if tx as f64 == s2d[2] && ty as f64 == s2d[5] {
                let dr = Rect { x0: tx, y0: ty, x1: tx + sr.x1, y1: ty + sr.y1 }.intersect(&bounds);
                for y in dr.y0..dr.y1 {
                    for x in dr.x0..dr.x1 {
                        let s = ((y - ty) as usize * src.w + (x - tx) as usize) * 4;
                        let p = &src.pix[s..s + 4];
                        let d = y as usize * stride + x as usize * 4;
                        over(&mut self.img.pix[d..d + 4], [p[0] as u32 * 0x101, p[1] as u32 * 0x101, p[2] as u32 * 0x101, p[3] as u32 * 0x101]);
                    }
                }
                return;
            }
        }
        let dr = transform_rect(s2d, &sr);
        let adr = bounds.intersect(&dr);
        if adr.empty() || sr.empty() {
            return;
        }
        let mut d2s = invert(s2d);
        let b = transform_rect(&d2s, &adr);
        let (bx, by) = (b.x0 - 1, b.y0 - 1);
        d2s[2] -= bx as f64;
        d2s[5] -= by as f64;
        let px = |x: i64, y: i64| -> [f64; 4] {
            let i = (y as usize * src.w + x as usize) * 4;
            let p = &src.pix[i..i + 4];
            [p[0] as f64 * 257.0, p[1] as f64 * 257.0, p[2] as f64 * 257.0, p[3] as f64 * 257.0]
        };
        for y in adr.y0..adr.y1 {
            let dyf = y as f64 + 0.5;
            for x in adr.x0..adr.x1 {
                let dxf = x as f64 + 0.5;
                let mut sx = d2s[0] * dxf + d2s[1] * dyf + d2s[2];
                let mut sy = d2s[3] * dxf + d2s[4] * dyf + d2s[5];
                let (ix, iy) = (sx as i64 + bx, sy as i64 + by);
                if ix < sr.x0 || ix >= sr.x1 || iy < sr.y0 || iy >= sr.y1 {
                    continue;
                }
                sx -= 0.5;
                let mut sx0 = sx as i64;
                let (mut xf0, mut xf1) = (sx - sx0 as f64, 1.0 - (sx - sx0 as f64));
                sx0 += bx;
                let mut sx1 = sx0 + 1;
                if sx0 < sr.x0 {
                    (sx0, sx1, xf0, xf1) = (sr.x0, sr.x0, 0.0, 1.0);
                } else if sx1 >= sr.x1 {
                    (sx0, sx1, xf0, xf1) = (sr.x1 - 1, sr.x1 - 1, 1.0, 0.0);
                }
                sy -= 0.5;
                let mut sy0 = sy as i64;
                let (mut yf0, mut yf1) = (sy - sy0 as f64, 1.0 - (sy - sy0 as f64));
                sy0 += by;
                let mut sy1 = sy0 + 1;
                if sy0 < sr.y0 {
                    (sy0, sy1, yf0, yf1) = (sr.y0, sr.y0, 0.0, 1.0);
                } else if sy1 >= sr.y1 {
                    (sy0, sy1, yf0, yf1) = (sr.y1 - 1, sr.y1 - 1, 1.0, 0.0);
                }
                let (s00, s10, s01, s11) = (px(sx0, sy0), px(sx1, sy0), px(sx0, sy1), px(sx1, sy1));
                let mut p = [0u32; 4];
                for c in 0..4 {
                    let top = xf1 * s00[c] + xf0 * s10[c];
                    let bot = xf1 * s01[c] + xf0 * s11[c];
                    p[c] = (yf1 * top + yf0 * bot) as u32;
                }
                let d = y as usize * stride + x as usize * 4;
                over(&mut self.img.pix[d..d + 4], p);
            }
        }
    }
}

/// An image descriptor, or raw bytes that decode to one.
fn image_of(h: &Host, rid: i32) -> Option<Arc<Img>> {
    match h.get(rid)? {
        Obj::Image(i) => Some(i.clone()),
        Obj::Bytes(b) => image::decode(b).ok().map(Arc::new),
        _ => None,
    }
}

fn ctx(h: &mut Host, rid: i32) -> Option<&mut Canvas> {
    match h.get_mut(rid) {
        Some(Obj::Canvas(c)) => Some(c),
        _ => None,
    }
}

pub fn new_context(h: &mut Host, _: &mut [u8], w: f32, ht: f32) -> i32 {
    if w <= 0.0 || ht <= 0.0 || w * ht > (64 << 20) as f32 {
        return INVALID_BOUNDS;
    }
    h.put(Obj::Canvas(Box::new(Canvas::new(w as usize, ht as usize))))
}

#[allow(clippy::too_many_arguments)] // the import's signature
pub fn set_transform(h: &mut Host, _: &mut [u8], rid: i32, tx: f32, ty: f32, sx: f32, sy: f32, rot: f32) -> i32 {
    let Some(c) = ctx(h, rid) else { return INVALID_CONTEXT };
    let (sin, cos) = (rot as f64).sin_cos();
    let t = [1.0, 0.0, tx as f64, 0.0, 1.0, ty as f64];
    let s = [sx as f64, 0.0, 0.0, 0.0, sy as f64, 0.0];
    let r = [cos, -sin, 0.0, sin, cos, 0.0];
    c.m = mul(&mul(&t, &s), &r); // translate, then scale, then rotate (CoreGraphics order)
    0
}

#[allow(clippy::too_many_arguments)] // the import's signature
pub fn draw_image(h: &mut Host, _: &mut [u8], rid: i32, img: i32, dx: f32, dy: f32, dw: f32, dh: f32) -> i32 {
    if ctx(h, rid).is_none() {
        return INVALID_CONTEXT;
    }
    let Some(src) = image_of(h, img) else { return INVALID_IMAGE_POINTER };
    if src.w == 0 || src.h == 0 {
        return INVALID_IMAGE;
    }
    ctx(h, rid).unwrap().draw(&src, dx, dy, dw, dh);
    0
}

#[allow(clippy::too_many_arguments)]
pub fn copy_image(h: &mut Host, _: &mut [u8], rid: i32, img: i32, sx: f32, sy: f32, sw: f32, sh: f32, dx: f32, dy: f32, dw: f32, dh: f32) -> i32 {
    if ctx(h, rid).is_none() {
        return INVALID_CONTEXT;
    }
    let Some(src) = image_of(h, img) else { return INVALID_IMAGE_POINTER };
    let r = Rect::new(sx as i64, sy as i64, (sx + sw) as i64, (sy + sh) as i64).intersect(&Rect { x0: 0, y0: 0, x1: src.w as i64, y1: src.h as i64 });
    if r.empty() {
        return INVALID_SRC_RECT;
    }
    // crop into a 0-based copy, as the Go version did
    let (cw, ch) = ((r.x1 - r.x0) as usize, (r.y1 - r.y0) as usize);
    let mut pix = Vec::with_capacity(cw * ch * 4);
    for y in r.y0..r.y1 {
        let s = (y as usize * src.w + r.x0 as usize) * 4;
        pix.extend_from_slice(&src.pix[s..s + cw * 4]);
    }
    ctx(h, rid).unwrap().draw(&Img { w: cw, h: ch, pix }, dx, dy, dw, dh);
    0
}

pub fn get_image(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let Some(c) = ctx(h, rid) else { return INVALID_CONTEXT };
    let img = c.img.clone();
    h.put(Obj::Image(Arc::new(img)))
}

pub fn new_image(h: &mut Host, m: &mut [u8], p: i32, n: i32) -> i32 {
    let Some(b) = read_bytes(m, p, n) else { return INVALID_DATA };
    match image::decode(b) {
        Ok(img) => h.put(Obj::Image(Arc::new(img))),
        Err(_) => INVALID_IMAGE,
    }
}

pub fn get_image_data(h: &mut Host, _: &mut [u8], rid: i32) -> i32 {
    let out = match h.get(rid) {
        Some(Obj::Bytes(b)) => b.clone(),
        Some(Obj::Image(i)) => image::encode_png(i),
        _ => return INVALID_IMAGE_POINTER,
    };
    h.put(Obj::Bytes(out))
}

fn dims(h: &Host, rid: i32) -> Option<(usize, usize)> {
    match h.get(rid)? {
        Obj::Image(i) => Some((i.w, i.h)),
        Obj::Bytes(b) => kinkoku_eink::decode::dimensions(b).ok(),
        _ => None,
    }
}

pub fn get_image_width(h: &mut Host, _: &mut [u8], rid: i32) -> f32 {
    dims(h, rid).map_or(INVALID_IMAGE_POINTER as f32, |d| d.0 as f32)
}

pub fn get_image_height(h: &mut Host, _: &mut [u8], rid: i32) -> f32 {
    dims(h, rid).map_or(INVALID_IMAGE_POINTER as f32, |d| d.1 as f32)
}

// fill, stroke, draw_text and fonts fall through to the unimplemented stub
pub fn link(r: &mut Registry) {
    host_fn!(r, "canvas", "new_context", new_context, (w: f32, h: f32) -> i32);
    host_fn!(r, "canvas", "set_transform", set_transform, (rid: i32, tx: f32, ty: f32, sx: f32, sy: f32, rot: f32) -> i32);
    host_fn!(r, "canvas", "draw_image", draw_image, (rid: i32, img: i32, dx: f32, dy: f32, dw: f32, dh: f32) -> i32);
    host_fn!(r, "canvas", "copy_image", copy_image, (rid: i32, img: i32, sx: f32, sy: f32, sw: f32, sh: f32, dx: f32, dy: f32, dw: f32, dh: f32) -> i32);
    host_fn!(r, "canvas", "get_image", get_image, (rid: i32) -> i32);
    host_fn!(r, "canvas", "new_image", new_image, (p: i32, n: i32) -> i32);
    host_fn!(r, "canvas", "get_image_data", get_image_data, (rid: i32) -> i32);
    host_fn!(r, "canvas", "get_image_width", get_image_width, (rid: i32) -> f32);
    host_fn!(r, "canvas", "get_image_height", get_image_height, (rid: i32) -> f32);
}
