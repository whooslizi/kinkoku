//! Images a source holds descriptors to: decoded once, kept as premultiplied RGBA.

pub use kinkoku_eink::decode::Rgba as Img;

pub fn decode(b: &[u8]) -> Result<Img, kinkoku_eink::decode::DecodeError> {
    kinkoku_eink::decode::rgba(b)
}

/// png.Encode of an *image.RGBA: RGB when every pixel is opaque, else straight RGBA.
pub fn encode_png(img: &Img) -> Vec<u8> {
    let px = img.pix.as_chunks::<4>().0;
    let opaque = px.iter().all(|p| p[3] == 0xff);
    let data: Vec<u8> = if opaque {
        px.iter().flat_map(|p| [p[0], p[1], p[2]]).collect()
    } else {
        px.iter()
            .flat_map(|p| {
                let a = p[3] as u32;
                // color.NRGBAModel from an 8-bit premultiplied color
                let un = |c: u8| if a == 0 { 0 } else { ((c as u32 * 0x101 * 0xffff / (a * 0x101)) >> 8) as u8 };
                [un(p[0]), un(p[1]), un(p[2]), p[3]]
            })
            .collect()
    };
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, img.w as u32, img.h as u32);
    e.set_color(if opaque { png::ColorType::Rgb } else { png::ColorType::Rgba });
    let mut w = e.write_header().expect("writing to a Vec cannot fail");
    w.write_image_data(&data).expect("writing to a Vec cannot fail");
    w.finish().expect("writing to a Vec cannot fail");
    out
}
