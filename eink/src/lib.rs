//! Turns manga pages into small 16-gray PNGs sized for an e-ink screen.

pub mod decode;
pub mod jpeg;

pub use decode::Gray;

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub max_w: usize,
    pub max_h: usize,
    pub dither: bool,
}

/// A 16-level image: one palette index (0..16, gray = i*17) per pixel.
pub struct Paletted {
    pub w: usize,
    pub h: usize,
    pub pix: Vec<u8>,
}

/// Fits w x h into the box without upscaling; strips taller than 2:1 (webtoons) are fitted to
/// the width only so their text stays legible.
pub fn target_size(w: usize, h: usize, o: &Options) -> (usize, usize) {
    let mut scale = 1.0f64;
    let sw = o.max_w as f64 / w as f64;
    if sw < scale {
        scale = sw;
    }
    if h <= 2 * w {
        let sh = o.max_h as f64 / h as f64;
        if sh < scale {
            scale = sh;
        }
    }
    if scale >= 1.0 {
        return (w, h);
    }
    (((w as f64 * scale + 0.5) as usize).max(1), ((h as f64 * scale + 0.5) as usize).max(1))
}

/// (v + 8) / 17 for every gray level.
const LEVEL: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = ((i + 8) / 17) as u8;
        i += 1;
    }
    t
};

pub fn process(gray: Gray, o: &Options) -> Paletted {
    let (w, h) = target_size(gray.w, gray.h, o);
    let g = if (w, h) != (gray.w, gray.h) { resize(&gray, w, h) } else { gray };
    if o.dither {
        return floyd_steinberg(&g);
    }
    let mut pix = g.pix;
    for v in pix.iter_mut() {
        *v = LEVEL[*v as usize];
    }
    Paletted { w: g.w, h: g.h, pix }
}

fn floyd_steinberg(g: &Gray) -> Paletted {
    let w = g.w;
    let mut out = vec![0u8; w * g.h];
    // error terms, offset by 1
    let (mut cur, mut next) = (vec![0i32; w + 2], vec![0i32; w + 2]);
    for (src, dst) in g.pix.chunks_exact(w).zip(out.chunks_exact_mut(w)) {
        for x in 0..w {
            let v = (src[x] as i32 + cur[x + 1] / 16).clamp(0, 255);
            let q = (v + 8) / 17;
            dst[x] = q as u8;
            let e = v - q * 17;
            cur[x + 2] += e * 7;
            next[x] += e * 3;
            next[x + 1] += e * 5;
            next[x + 2] += e;
        }
        std::mem::swap(&mut cur, &mut next);
        next.fill(0);
    }
    Paletted { w, h: g.h, pix: out }
}

/// A 4-bit paletted PNG with the 16 gray levels.
pub fn encode(p: &Paletted) -> Vec<u8> {
    let mut out = Vec::with_capacity(p.w * p.h / 4 + 256);
    let mut e = png::Encoder::new(&mut out, p.w as u32, p.h as u32);
    e.set_color(png::ColorType::Indexed);
    e.set_depth(png::BitDepth::Four);
    let pal: Vec<u8> = (0..16u8).flat_map(|i| [i * 17; 3]).collect();
    e.set_palette(pal);
    // Go's PNG encoder never filters paletted rows. Level 3 makes files a little smaller than Go's
    // level 6 for a third of the CPU; fdeflate's fast mode made them 2.7x larger.
    e.set_filter(png::Filter::NoFilter);
    e.set_deflate_compression(png::DeflateCompression::Level(3));
    let mut wr = e.write_header().expect("writing to a Vec cannot fail");
    let stride = p.w.div_ceil(2);
    let mut packed = vec![0u8; stride * p.h];
    for (src, dst) in p.pix.chunks_exact(p.w).zip(packed.chunks_exact_mut(stride)) {
        for (pair, d) in src.chunks(2).zip(dst.iter_mut()) {
            *d = pair[0] << 4 | pair.get(1).copied().unwrap_or(0);
        }
    }
    wr.write_image_data(&packed).expect("writing to a Vec cannot fail");
    wr.finish().expect("writing to a Vec cannot fail");
    out
}

/// Decodes an image file and returns the e-ink PNG. If the data can't be decoded, None.
pub fn optimize(data: &[u8], o: &Options) -> Option<Vec<u8>> {
    let g = decode::gray(data).ok()?;
    Some(encode(&process(g, o)))
}

struct Contrib {
    start: usize,
    w: Vec<f32>,
}

/// For each destination pixel, the normalized Catmull-Rom taps over the source.
fn weights(src_n: usize, dst_n: usize) -> Vec<Contrib> {
    let scale = src_n as f64 / dst_n as f64; // >= 1: downscale only
    let support = 2.0 * scale;
    (0..dst_n)
        .map(|i| {
            let center = (i as f64 + 0.5) * scale - 0.5;
            let lo = ((center - support).ceil() as i64).max(0) as usize;
            let hi = ((center + support).floor() as i64).min(src_n as i64 - 1) as usize;
            let mut w = Vec::with_capacity(hi + 1 - lo);
            let mut sum = 0f64;
            for j in lo..=hi {
                let wt = catmull_rom((j as f64 - center) / scale);
                w.push(wt as f32);
                sum += wt;
            }
            let s = sum as f32;
            w.iter_mut().for_each(|v| *v /= s);
            Contrib { start: lo, w }
        })
        .collect()
}

fn catmull_rom(t: f64) -> f64 {
    let t = t.abs();
    if t < 1.0 {
        (1.5 * t - 2.5) * t * t + 1.0
    } else if t < 2.0 {
        ((-0.5 * t + 2.5) * t - 4.0) * t + 2.0
    } else {
        0.0
    }
}

/// Separable Catmull-Rom downsampling in one f32 channel. Each output pixel sums its taps in
/// source order, as the Go version did, so results match it bit for bit (FMA aside).
fn resize(src: &Gray, w: usize, h: usize) -> Gray {
    let (sw, sh) = (src.w, src.h);
    let xw = weights(sw, w);
    let mut tmp = vec![0f32; w * sh];
    for (row, t) in src.pix.chunks_exact(sw).zip(tmp.chunks_exact_mut(w)) {
        for (c, out) in xw.iter().zip(t.iter_mut()) {
            let taps = &row[c.start..c.start + c.w.len()];
            let mut v = 0f32;
            for (&wt, &p) in c.w.iter().zip(taps) {
                v += wt * p as f32;
            }
            *out = v;
        }
    }
    let mut pix = vec![0u8; w * h];
    let mut acc = vec![0f32; w];
    for (c, dst) in weights(sh, h).iter().zip(pix.chunks_exact_mut(w)) {
        acc.fill(0.0);
        // tap-major so the inner loop runs over contiguous rows and vectorizes
        for (i, &wt) in c.w.iter().enumerate() {
            let row = &tmp[(c.start + i) * w..][..w];
            for (a, &t) in acc.iter_mut().zip(row) {
                *a += wt * t;
            }
        }
        for (d, &a) in dst.iter_mut().zip(&acc) {
            *d = (a + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
    Gray { w, h, pix }
}

#[cfg(test)]
mod tests;
