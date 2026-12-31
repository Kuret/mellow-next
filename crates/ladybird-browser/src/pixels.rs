//! Ladybird returns a PNG of the viewport in CSS pixels. Mellow draws a
//! premultiplied BGRA surface at the window's physical pixel dimensions.
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use mellow_surface::{Frame, Size};
use std::io::Cursor;

pub fn decode(encoded: &str, view: Size) -> Result<Frame> {
    let source = STANDARD.decode(encoded)?;
    let decoder =
        png::Decoder::new_with_limits(Cursor::new(source), png::Limits { bytes: 64 << 20 });
    let mut reader = decoder.read_info()?;
    let info = reader.info();
    let (width, height) = (info.width, info.height);
    let dimensions = Size::new(width, height);
    ensure!(dimensions.pair() == (width as i32, height as i32));
    ensure!(dimensions == view.pixels() || dimensions.pair() == view.pair());
    ensure!(info.bit_depth == png::BitDepth::Eight);
    let rgb = info.color_type == png::ColorType::Rgb;
    ensure!(rgb || info.color_type == png::ColorType::Rgba);
    let mut data = vec![0; reader.output_buffer_size().context("png")?];
    let frame = reader.next_frame(&mut data)?;
    ensure!(frame.width == width && frame.height == height);
    let step = if rgb { 3 } else { 4 };
    ensure!(frame.buffer_size() == width as usize * height as usize * step);
    if rgb {
        let mut pixels = Vec::with_capacity(data.len() / 3 * 4);
        for p in data.as_chunks::<3>().0 {
            pixels.extend_from_slice(&[p[2], p[1], p[0], 255]);
        }
        data = pixels;
    } else {
        for p in data.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
            let alpha = p[3] as u16;
            if alpha != 255 {
                for c in &mut p[..3] {
                    *c = ((*c as u16 * alpha + 127) / 255) as u8;
                }
            }
        }
    }
    let size = view.pixels();
    if dimensions == size {
        return Ok(Frame { size, pixels: data });
    }
    let mut pixels = Vec::with_capacity((size.width() * size.height() * 4) as usize);
    let columns: Vec<_> = (0..size.width())
        .map(|x| (x * width / size.width()) as usize * 4)
        .collect();
    for y in 0..size.height() {
        let start = (y * height / size.height() * width) as usize * 4;
        let row = &data[start..start + width as usize * 4];
        for &x in &columns {
            pixels.extend_from_slice(&row[x..x + 4]);
        }
    }
    Ok(Frame { size, pixels })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_matching_viewport_can_supply_pixels() -> Result<()> {
        let mut stream = Vec::new();
        let mut encoder = png::Encoder::new(&mut stream, 160, 120);
        encoder.set_color(png::ColorType::Rgba);
        encoder
            .write_header()?
            .write_image_data(&[40, 60, 90, 128].repeat(160 * 120))?;
        let encoded = STANDARD.encode(stream);
        let view = Size::new(160, 120).scaled(1.25);
        let frame = decode(&encoded, view)?;
        assert!(view.accepts(frame.size));
        assert_eq!(frame.pixels, [45, 30, 20, 128].repeat(200 * 150));
        assert!(decode(&encoded, Size::new(161, 120)).is_err());
        assert!(decode("BAD", view).is_err());
        Ok(())
    }
}
