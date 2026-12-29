//! Local comparison of two captured BGRA surfaces. No resampling, registration
//! or colour correction: a line shifted by one pixel should stay visible.

#[derive(Clone, Copy)]
pub struct Pixels<'a> {
    pub width: u32,
    pub height: u32,
    pub bgra: &'a [u8],
}

pub struct Difference {
    pub width: u32,
    pub height: u32,
    pub compared: u32,
    pub changed: u32,
    pub bgra: Vec<u8>,
}

impl<'a> Pixels<'a> {
    fn valid(self) -> bool {
        (1..=4096).contains(&self.width)
            && (1..=2560).contains(&self.height)
            && self.bgra.len() == (self.width * self.height * 4) as usize
    }

    fn row(self, y: u32) -> &'a [u8] {
        if y >= self.height {
            return &[];
        }
        let stride = self.width as usize * 4;
        let start = y as usize * stride;
        &self.bgra[start..start + stride]
    }
}

/// Highlight a pixel when any channel differs by more than `tolerance`
/// or it is present in just one frame. A fractional device scale can
/// legitimately round one engine's final row or column the other way.
pub fn differences(a: Pixels<'_>, b: Pixels<'_>, tolerance: u8) -> Option<Difference> {
    if !a.valid() || !b.valid() || a.width.abs_diff(b.width) > 1 || a.height.abs_diff(b.height) > 1
    {
        return None;
    }
    const MARK: [u8; 4] = [66, 162, 255, 255];
    let width = a.width.max(b.width);
    let height = a.height.max(b.height);
    let mut result = Difference {
        width,
        height,
        compared: 0,
        changed: 0,
        bgra: Vec::with_capacity((4 * width * height) as usize),
    };
    for y in 0..height {
        let first = a.row(y);
        let other = b.row(y);
        let common = first.len().min(other.len()) / 4;
        let either = first.len().max(other.len()) / 4;
        result.compared += either as u32;
        for (reference, pixel) in first
            .as_chunks::<4>()
            .0
            .iter()
            .zip(other.as_chunks::<4>().0)
        {
            if (0..4).any(|k| reference[k].abs_diff(pixel[k]) > tolerance) {
                result.changed += 1;
                result.bgra.extend_from_slice(&MARK);
            } else {
                // Dim the visible structure so a difference stands out,
                // even on pages that already use the highlight colour.
                let gray =
                    18 + ((pixel[0] as u16 + 2 * pixel[1] as u16 + pixel[2] as u16) / 12) as u8;
                result.bgra.extend_from_slice(&[gray, gray, gray, 255]);
            }
        }
        for _ in common..either {
            result.changed += 1;
            result.bgra.extend_from_slice(&MARK);
        }
        // If a is wider and b is taller, the corner is absent in both.
        if either < width as usize {
            result.bgra.extend_from_slice(&[18, 18, 18, 255]);
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pixels(width: u32, height: u32, bgra: &[u8]) -> Pixels<'_> {
        Pixels {
            width,
            height,
            bgra,
        }
    }

    #[test]
    fn small_colour_shifts_can_be_included_without_missing_alpha_changes() {
        let a = pixels(3, 1, &[19, 20, 40, 255, 9, 0, 0, 255, 0, 0, 0, 220]);
        let b = pixels(3, 1, &[34, 20, 40, 255, 9, 0, 16, 255, 0, 0, 0, 255]);
        let some = differences(a, b, 15).unwrap();
        assert_eq!((some.changed, some.compared), (2, 3));
        assert_eq!(some.bgra[0], some.bgra[2]);
        assert_eq!(&some.bgra[4..], &[66, 162, 255, 255].repeat(2));
        assert_eq!(differences(a, b, 0).unwrap().changed, 3);
        assert_eq!(differences(b, b, 0).unwrap().changed, 0);
    }

    #[test]
    fn opposite_rounding_does_not_shift_rows_or_double_count_the_corner() {
        let wide = pixels(3, 2, &[255; 24]);
        let tall = pixels(2, 3, &[255; 24]);
        for (a, b) in [(wide, tall), (tall, wide)] {
            let map = differences(a, b, 255).unwrap();
            assert_eq!(
                (map.width, map.height, map.compared, map.changed),
                (3, 3, 8, 4)
            );
            let marked: Vec<_> = map
                .bgra
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| p[2] == 255)
                .collect();
            assert_eq!(
                marked,
                [false, false, true, false, false, true, true, true, false]
            );
        }
    }

    #[test]
    fn incomplete_or_unrelated_frames_are_not_comparable() {
        let sample = pixels(1, 1, &[0; 4]);
        for bad in [
            pixels(0, 0, &[]),
            pixels(u32::MAX, u32::MAX, &[]),
            pixels(1, 1, &[0; 3]),
            pixels(1, 1, &[0; 5]),
            pixels(3, 1, &[0; 12]),
            pixels(1, 3, &[0; 12]),
        ] {
            assert!(differences(sample, bad, 0).is_none());
        }
    }
}
