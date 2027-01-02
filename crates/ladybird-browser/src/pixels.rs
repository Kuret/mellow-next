//! Ladybird returns a PNG of the viewport in CSS pixels. Mellow draws a
//! premultiplied BGRA surface at the window's physical pixel dimensions.
use crate::browser::{Browser, Window};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use mellow_surface::{Frame, Size};
use serde_json::json;
use std::{
    io::Cursor,
    time::{Duration, Instant},
};

/// The pieces of one frame. Nobody waits for them, so that a page that takes
/// long over them holds up no other page.
pub struct Capture {
    css: Size,
    view: Size,
    pieces: Vec<(u64, u32)>,
    since: Instant,
}

impl Capture {
    pub fn age(&self) -> Duration {
        self.since.elapsed()
    }

    pub fn ready(&self, browser: &Browser) -> bool {
        self.pieces.iter().all(|(piece, _)| browser.arrived(*piece))
    }

    pub fn forget(self, browser: &mut Browser) {
        for (piece, _) in self.pieces {
            browser.forget(piece);
        }
    }

    pub fn finish(self, browser: &mut Browser) -> Result<Frame> {
        let width = self.css.width();
        let mut data = Vec::with_capacity((width * self.css.height() * 4) as usize);
        // Take every result, also after a failure.
        let images = self
            .pieces
            .iter()
            .map(|(piece, n)| (browser.result(*piece), *n));
        for (image, n) in images.collect::<Vec<_>>() {
            let image = image.context("pixels")??;
            data.extend(decode(image["data"].as_str().context("pixels")?, width, n)?);
        }
        Ok(scaled(self.css, self.view, data))
    }
}

pub fn capture(window: &mut Window<'_>, css: Size, view: Size) -> Result<Capture> {
    let (width, height) = (css.width(), css.height());
    // Ladybird paints the page again for every piece of it. Windows LibIPC has
    // an inline limit of 1 MiB, so there even an incompressible RGBA strip in
    // base64 has to stay below that. Unix sends large replies as files.
    let most = match cfg!(unix) && !crate::ipc::windows_frames() {
        true => u32::MAX,
        false => 185_000,
    };
    let rows = (most / width).min(height);
    let mut pieces = Vec::new();
    for y in (0..height).step_by(rows as usize) {
        let n = rows.min(height - y);
        let piece = window.keep(
            "browsingContext.captureScreenshot",
            json!({
                "origin":"viewport",
                "clip":{"type":"box","x":0,"y":y,"width":width,"height":n}
            }),
        )?;
        pieces.push((piece, n));
    }
    Ok(Capture {
        css,
        view,
        pieces,
        since: Instant::now(),
    })
}

fn decode(encoded: &str, expected_width: u32, expected_height: u32) -> Result<Vec<u8>> {
    let source = STANDARD.decode(encoded)?;
    let decoder =
        png::Decoder::new_with_limits(Cursor::new(source), png::Limits { bytes: 64 << 20 });
    let mut reader = decoder.read_info()?;
    let info = reader.info();
    let (width, height) = (info.width, info.height);
    ensure!((width, height) == (expected_width, expected_height));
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
    Ok(data)
}

fn scaled(dimensions: Size, view: Size, data: Vec<u8>) -> Frame {
    let (width, height) = (dimensions.width(), dimensions.height());
    let size = view.pixels();
    if dimensions == size {
        return Frame { size, pixels: data };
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
    Frame { size, pixels }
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
        let frame = scaled(Size::new(160, 120), view, decode(&encoded, 160, 120)?);
        assert!(view.accepts(frame.size));
        assert_eq!(frame.pixels, [45, 30, 20, 128].repeat(200 * 150));
        assert!(decode(&encoded, 161, 120).is_err());
        assert!(decode("BAD", 160, 120).is_err());
        Ok(())
    }
}
