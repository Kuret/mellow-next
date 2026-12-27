//! CEF draws HTML select menus on a second surface. Retain only that small
//! surface, then invalidate the view so a popup never becomes part of the
//! page behind it or survives closing the menu.
#[derive(Default)]
pub(super) struct Popup {
    origin: Option<(i32, i32)>,
    width: usize,
    pixels: Vec<u8>,
}

impl Popup {
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub fn visible(&self) -> bool {
        !self.pixels.is_empty()
    }

    pub fn place(&mut self, x: i32, y: i32, scale: f32) {
        self.origin = Some((
            (x as f32 * scale).round() as i32,
            (y as f32 * scale).round() as i32,
        ));
        self.pixels.clear();
    }
    pub fn update(&mut self, width: usize, data: &[u8]) -> bool {
        if self.origin.is_none() || width == 0 || !data.len().is_multiple_of(width * 4) {
            return false;
        }
        self.width = width;
        self.pixels.clear();
        self.pixels.extend_from_slice(data);
        true
    }
    pub fn draw(&self, width: usize, target: &mut [u8]) {
        let Some((x, y)) = self.origin else { return };
        if self.pixels.is_empty() {
            return;
        }
        let left = x.max(0) as usize;
        let omitted = x.saturating_neg().max(0) as usize;
        let copy = self
            .width
            .saturating_sub(omitted)
            .min(width.saturating_sub(left));
        if copy == 0 {
            return;
        }
        let rows = self
            .pixels
            .chunks_exact(self.width * 4)
            .skip(y.saturating_neg().max(0) as usize);
        let destinations = target.chunks_exact_mut(width * 4).skip(y.max(0) as usize);
        for (src, dst) in rows.zip(destinations) {
            let from = &src[4 * omitted..4 * (omitted + copy)];
            let to = &mut dst[4 * left..4 * (left + copy)];
            for (s, d) in from
                .as_chunks::<4>()
                .0
                .iter()
                .zip(to.as_chunks_mut::<4>().0)
            {
                match s[3] {
                    255 => d.copy_from_slice(s),
                    0 => {}
                    alpha => {
                        let inv = 255 - u16::from(alpha);
                        for (value, out) in s.iter().zip(d) {
                            *out =
                                value.saturating_add(((u16::from(*out) * inv + 127) / 255) as u8);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clips_both_axes_and_blends_premultiplied_pixels() {
        let mut popup = Popup::default();
        let data = [0, 0, 0, 0, 0, 0, 0, 0, 10, 20, 30, 255, 0, 0, 80, 128];
        assert!(!popup.update(2, &data));
        let mut target = [100, 80, 60, 255].repeat(4);
        popup.place(-1, -1, 1.);
        assert!(popup.update(2, &data));
        popup.draw(2, &mut target);
        assert_eq!(&target[..4], &[50, 40, 110, 255]);
        assert_eq!(&target[4..], &[100, 80, 60, 255].repeat(3));
        popup.place(1, -1, 1.);
        assert!(popup.update(2, &data));
        popup.draw(2, &mut target);
        assert_eq!(&target[4..8], &[10, 20, 30, 255]);
        for x in [i32::MIN, i32::MAX] {
            popup.place(x, x, 2.);
            assert!(popup.update(2, &data));
            popup.draw(2, &mut target);
        }
    }
}
