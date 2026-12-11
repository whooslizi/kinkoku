use super::*;

fn gradient_rgb(w: usize, h: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            v.extend_from_slice(&[(x * 255 / w) as u8, (y * 255 / h) as u8, 128]);
        }
    }
    v
}

fn encode_jpeg(w: usize, h: usize) -> Vec<u8> {
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 75).encode(&gradient_rgb(w, h), w as u16, h as u16, jpeg_encoder::ColorType::Rgb).unwrap();
    out
}

fn encode_png(w: usize, h: usize, color: png::ColorType, data: &[u8], palette: Option<(&[u8], Option<&[u8]>)>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, w as u32, h as u32);
    e.set_color(color);
    if let Some((p, t)) = palette {
        e.set_palette(p.to_vec());
        if let Some(t) = t {
            e.set_trns(t.to_vec());
        }
    }
    let mut wr = e.write_header().unwrap();
    wr.write_image_data(data).unwrap();
    wr.finish().unwrap();
    out
}

const SCREEN: Options = Options { max_w: 1072, max_h: 1448, dither: false };

#[test]
fn optimize_size_and_format() {
    let jpg = encode_jpeg(2144, 2896);
    for dither in [false, true] {
        let out = optimize(&jpg, &Options { dither, ..SCREEN }).expect("optimize failed");
        let r = png::Decoder::new(std::io::Cursor::new(&out)).read_info().unwrap();
        let i = r.info();
        assert_eq!((i.width, i.height), (1072, 1448));
        assert_eq!(i.color_type, png::ColorType::Indexed);
        let pal = i.palette.as_deref().unwrap();
        assert!(pal.len() <= 48);
        for c in pal.chunks(3) {
            assert!(c[0] == c[1] && c[1] == c[2], "palette color {c:?} is not gray");
        }
        assert_eq!(out[24], 4, "IHDR bit depth");
    }
}

#[test]
fn no_upscale() {
    let p = process(Gray { w: 300, h: 400, pix: vec![0; 300 * 400] }, &SCREEN);
    assert_eq!((p.w, p.h), (300, 400));
}

#[test]
fn webtoon_strip_fits_width_only() {
    assert_eq!(target_size(1600, 6000, &SCREEN), (1072, 4020));
    assert_eq!(target_size(1000, 2000, &SCREEN), (724, 1448)); // exactly 2:1 is not a strip
    assert_eq!(target_size(2000, 1000, &SCREEN), (1072, 536));
}

#[test]
fn passthrough_on_bad_input() {
    assert!(optimize(b"not an image", &SCREEN).is_none());
}

#[test]
fn quantize_levels() {
    let p = process(Gray { w: 3, h: 1, pix: vec![0, 128, 255] }, &SCREEN);
    assert_eq!(p.pix, [0, 8, 15]);
}

#[test]
fn paletted_matches_rgb() {
    let pal: [u8; 12] = [0, 0, 0, 255, 255, 255, 200, 30, 90, 10, 180, 240];
    let (w, h) = (37, 55);
    let idx: Vec<u8> = (0..w * h).map(|i| (i * 7 % 4) as u8).collect();
    let rgb: Vec<u8> = idx.iter().flat_map(|&i| pal[i as usize * 3..i as usize * 3 + 3].to_vec()).collect();
    let a = decode::gray(&encode_png(w, h, png::ColorType::Indexed, &idx, Some((&pal, None)))).unwrap();
    let b = decode::gray(&encode_png(w, h, png::ColorType::Rgb, &rgb, None)).unwrap();
    assert_eq!(a.pix, b.pix, "paletted fast path differs from the generic conversion");
}

/// Values computed by Go's image/draw onto an *image.Gray from the same sources.
#[test]
fn gray_matches_go() {
    // NRGBA palette entry via tRNS: premultiplied before the gray formula
    let pal = [200u8, 30, 90, 10, 180, 240];
    let g = decode::gray(&encode_png(2, 1, png::ColorType::Indexed, &[0, 1], Some((&pal, Some(&[128]))))).unwrap();
    assert_eq!(g.pix, [44, 136]);
    let rgba = [200u8, 30, 90, 128, 10, 180, 240, 255];
    let g = decode::gray(&encode_png(2, 1, png::ColorType::Rgba, &rgba, None)).unwrap();
    assert_eq!(g.pix, [44, 136]);
}

#[test]
fn dither_keeps_flat_levels() {
    let p = process(Gray { w: 4, h: 2, pix: vec![34; 8] }, &Options { dither: true, ..SCREEN });
    assert_eq!(p.pix, [2; 8]);
}

#[test]
fn jpeg_matches_go() {
    let (w, h) = (37, 29);
    let pix: Vec<u8> = (0..h).flat_map(|y| (0..w).map(move |x| ((x * 7 + y * 13 + (x * y) % 17) * 17 % 256) as u8)).collect();
    // jpeg.Encode(*image.Gray, &jpeg.Options{Quality: 85}) of the same image, from Go 1.27
    let want = include_bytes!("../testdata/gray85.jpg");
    assert!(crate::jpeg::encode_gray(&pix, w, h, 85).unwrap() == want);
}
