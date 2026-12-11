//! Go's image/jpeg encoder for gray images. Go encoded covers (16-level paletted images) as
//! YCbCr with constant chroma; the luma blocks here are the same, so they decode to the same
//! pixels from a file a third smaller.

type Block = [i32; 64];

const UNZIG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29,
    22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

const UNSCALED_QUANT: [[u8; 64]; 2] = [
    [
        16, 11, 12, 14, 12, 10, 16, 14, 13, 14, 18, 17, 16, 19, 24, 40, 26, 24, 22, 22, 24, 49, 35, 37, 29, 40, 58, 51, 61, 60, 57, 51, 56, 55, 64, 72, 92, 78,
        64, 68, 87, 69, 55, 56, 80, 109, 81, 87, 95, 98, 103, 104, 103, 62, 77, 113, 121, 112, 100, 120, 92, 101, 103, 99,
    ],
    [
        17, 18, 18, 24, 21, 24, 47, 26, 26, 47, 99, 66, 56, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    ],
];

const DC_COUNT: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const DC_VALUE: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const AC_COUNT: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125];
const AC_VALUE: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42,
    0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x34, 0x35,
    0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67,
    0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98,
    0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7,
    0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4,
    0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa,
];

fn lut(count: &[u8; 16], value: &[u8]) -> Vec<u32> {
    let mut h = vec![0u32; *value.iter().max().unwrap_or(&0) as usize + 1];
    let (mut code, mut k) = (0u32, 0);
    for (i, &n) in count.iter().enumerate() {
        for _ in 0..n {
            h[value[k] as usize] = ((i as u32 + 1) << 24) | code;
            code += 1;
            k += 1;
        }
        code <<= 1;
    }
    h
}

const fn c(x: u64, bits: u32) -> i32 {
    ((x + (1 << (59 - bits))) >> (60 - bits)) as i32
}

const COS1: u64 = 1130768441178740757;
const SIN1: u64 = 224923827593068887;
const COS3: u64 = 958619196450722178;
const SIN3: u64 = 640528868967736374;
const SQRT2: u64 = 1630477228166597777;
const SQRT2_COS6: u64 = 623956622067911264;
const SQRT2_SIN6: u64 = 1506364539328854985;

#[inline(always)]
fn dct_box(x0: i32, x1: i32, kcos: i32, ksin: i32) -> (i32, i32) {
    let ksum = kcos.wrapping_mul(x0.wrapping_add(x1));
    (ksum.wrapping_add((ksin - kcos).wrapping_mul(x1)), ksum.wrapping_sub((kcos + ksin).wrapping_mul(x0)))
}

/// Go 1.27's integer forward DCT: UQ8.0 samples in, Q13.0 coefficients (scaled by 8) out.
fn fdct(b: &mut Block) {
    for i in 0..8 {
        let (mut x0, mut x1, mut x2, mut x3) = (b[i], b[8 + i], b[16 + i], b[24 + i]);
        let (mut x4, mut x5, mut x6, mut x7) = (b[32 + i], b[40 + i], b[48 + i], b[56 + i]);
        (x0, x7) = (x0 + x7, x0 - x7);
        (x1, x6) = (x1 + x6, x1 - x6);
        (x2, x5) = (x2 + x5, x2 - x5);
        (x3, x4) = (x3 + x4, x3 - x4);
        (x4, x7) = dct_box(x4, x7, c(COS3, 18), c(SIN3, 18));
        (x5, x6) = dct_box(x5, x6, c(COS1, 18), c(SIN1, 18));
        (x0, x3) = (x0 + x3, x0 - x3);
        (x1, x2) = (x1 + x2, x1 - x2);
        (x2, x3) = dct_box(x2, x3, c(SQRT2_COS6, 18), c(SQRT2_SIN6, 18));
        (x0, x1) = (x0 + x1, x0 - x1);
        b[i] = (x0 - 128 * 8) << 18;
        b[32 + i] = x1 << 18;
        b[16 + i] = x2;
        b[48 + i] = x3;
        (x4, x6) = (x4 + x6, x4 - x6);
        (x7, x5) = (x7 + x5, x7 - x5);
        x5 = (x5 >> 12).wrapping_mul(c(SQRT2, 12));
        x6 = (x6 >> 12).wrapping_mul(c(SQRT2, 12));
        (x7, x4) = (x7 + x4, x7 - x4);
        b[8 + i] = x7;
        b[24 + i] = x5;
        b[40 + i] = x6;
        b[56 + i] = x4;
    }
    for row in b.as_chunks_mut::<8>().0 {
        let [mut x0, mut x1, mut x2, mut x3, mut x4, mut x5, mut x6, mut x7] = *row;
        (x0, x7) = (x0 + x7, x0 - x7);
        (x1, x6) = (x1 + x6, x1 - x6);
        (x2, x5) = (x2 + x5, x2 - x5);
        (x3, x4) = (x3 + x4, x3 - x4);
        (x4, x7) = dct_box(x4 >> 14, x7 >> 14, c(COS3, 14), c(SIN3, 14));
        (x5, x6) = dct_box(x5 >> 14, x6 >> 14, c(COS1, 14), c(SIN1, 14));
        (x0, x3) = (x0 + x3, x0 - x3);
        (x1, x2) = (x1 + x2, x1 - x2);
        (x2, x3) = dct_box(x2 >> 14, x3 >> 14, c(SQRT2_COS6, 14), c(SQRT2_SIN6, 14));
        (x0, x1) = (x0 + x1, x0 - x1);
        (x4, x6) = (x4 + x6, x4 - x6);
        (x7, x5) = (x7 + x5, x7 - x5);
        x5 = (x5 >> 14).wrapping_mul(c(SQRT2, 14));
        x6 = (x6 >> 14).wrapping_mul(c(SQRT2, 14));
        (x7, x4) = (x7 + x4, x7 - x4);
        let cut = |x: i32| (x + (1 << 17)) >> 18;
        *row = [cut(x0), cut(x7), cut(x2), cut(x5), cut(x1), cut(x6), cut(x3), cut(x4)];
    }
}

fn div(a: i32, b: i32) -> i32 {
    if a >= 0 { (a + (b >> 1)) / b } else { -((-a + (b >> 1)) / b) }
}

struct Enc {
    out: Vec<u8>,
    bits: u32,
    n_bits: u32,
    dc: Vec<u32>,
    ac: Vec<u32>,
}

impl Enc {
    fn emit(&mut self, bits: u32, n: u32) {
        let n = n + self.n_bits;
        let mut bits = (bits << (32 - n)) | self.bits;
        let mut n = n;
        while n >= 8 {
            let b = (bits >> 24) as u8;
            self.out.push(b);
            if b == 0xff {
                self.out.push(0);
            }
            bits <<= 8;
            n -= 8;
        }
        (self.bits, self.n_bits) = (bits, n);
    }

    fn huff(&mut self, ac: bool, v: i32) {
        let x = if ac { self.ac[v as usize] } else { self.dc[v as usize] };
        self.emit(x & ((1 << 24) - 1), x >> 24);
    }

    fn huff_rle(&mut self, ac: bool, run: i32, v: i32) {
        let (a, b) = if v < 0 { (-v, v - 1) } else { (v, v) };
        let n = 32 - (a as u32).leading_zeros();
        self.huff(ac, (run << 4) | n as i32);
        if n > 0 {
            self.emit(b as u32 & ((1 << n) - 1), n);
        }
    }

    fn block(&mut self, b: &mut Block, q: &[u8; 64], prev_dc: i32) -> i32 {
        fdct(b);
        let dc = div(b[0], 8 * q[0] as i32);
        self.huff_rle(false, 0, dc - prev_dc);
        let mut run = 0;
        for zig in 1..64 {
            let ac = div(b[UNZIG[zig]], 8 * q[zig] as i32);
            if ac == 0 {
                run += 1;
            } else {
                while run > 15 {
                    self.huff(true, 0xf0);
                    run -= 16;
                }
                self.huff_rle(true, run, ac);
                run = 0;
            }
        }
        if run > 0 {
            self.huff(true, 0);
        }
        dc
    }
}

/// jpeg.Encode of an *image.Gray (w x h, row-major pix) at the given quality.
pub fn encode_gray(pix: &[u8], w: usize, h: usize, quality: i32) -> Option<Vec<u8>> {
    if w == 0 || h == 0 || w >= 1 << 16 || h >= 1 << 16 || pix.len() < w * h {
        return None;
    }
    let quality = quality.clamp(1, 100);
    let scale = if quality < 50 { 5000 / quality } else { 200 - quality * 2 };
    let mut quant = [[0u8; 64]; 2];
    for (q, u) in quant.iter_mut().zip(UNSCALED_QUANT.iter()) {
        for (d, &s) in q.iter_mut().zip(u.iter()) {
            *d = ((s as i32 * scale + 50) / 100).clamp(1, 255) as u8;
        }
    }
    let mut e = Enc { out: Vec::with_capacity(w * h / 8 + 1024), bits: 0, n_bits: 0, dc: lut(&DC_COUNT, &DC_VALUE), ac: lut(&AC_COUNT, &AC_VALUE) };
    e.out.extend_from_slice(&[0xff, 0xd8, 0xff, 0xdb, 0x00, 132]);
    for (i, q) in quant.iter().enumerate() {
        e.out.push(i as u8);
        e.out.extend_from_slice(q);
    }
    e.out.extend_from_slice(&[0xff, 0xc0, 0, 11, 8, (h >> 8) as u8, h as u8, (w >> 8) as u8, w as u8, 1, 1, 0x11, 0]);
    let dht_len = 2 + 17 + DC_VALUE.len() + 17 + AC_VALUE.len();
    e.out.extend_from_slice(&[0xff, 0xc4, (dht_len >> 8) as u8, dht_len as u8, 0x00]);
    e.out.extend_from_slice(&DC_COUNT);
    e.out.extend_from_slice(&DC_VALUE);
    e.out.push(0x10);
    e.out.extend_from_slice(&AC_COUNT);
    e.out.extend_from_slice(&AC_VALUE);
    e.out.extend_from_slice(&[0xff, 0xda, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3f, 0x00]);
    let mut b: Block = [0; 64];
    let mut prev = 0;
    for y in (0..h).step_by(8) {
        for x in (0..w).step_by(8) {
            for j in 0..8 {
                let row = &pix[(y + j).min(h - 1) * w..][..w];
                for i in 0..8 {
                    b[8 * j + i] = row[(x + i).min(w - 1)] as i32;
                }
            }
            prev = e.block(&mut b, &quant[0], prev);
        }
    }
    e.emit(0x7f, 7);
    e.out.extend_from_slice(&[0xff, 0xd9]);
    Some(e.out)
}
