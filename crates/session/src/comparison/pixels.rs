//! Keep mobile allocations short-lived by passing one band at a time
//! through UniFFI. Both platforms use the desktop comparison rule.
use mellow_compare::{Pixels, differences};

#[derive(uniffi::Record)]
pub struct FrameBand {
    pub width: i32,
    pub height: i32,
    pub bgra: Vec<u8>,
}

impl FrameBand {
    fn pixels(&self) -> Option<Pixels<'_>> {
        (1..=128).contains(&self.height).then_some(Pixels {
            width: self.width.try_into().ok()?,
            height: self.height.try_into().ok()?,
            bgra: &self.bgra,
        })
    }
}

#[derive(uniffi::Record)]
pub struct PixelCounts {
    pub changed: i32,
    pub compared: i32,
    pub highlights: Vec<u8>,
}

#[uniffi::export]
pub fn compare_pixels(reference: FrameBand, other: FrameBand, exact: bool) -> Option<PixelCounts> {
    let diff = differences(
        reference.pixels()?,
        other.pixels()?,
        if exact { 0 } else { 15 },
    )?;
    Some(PixelCounts {
        changed: diff.changed as i32,
        compared: diff.compared as i32,
        highlights: diff.bgra,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn line(width: i32, height: i32) -> FrameBand {
        FrameBand {
            width,
            height,
            bgra: vec![255; (width * height * 4).max(0) as usize],
        }
    }

    #[test]
    fn one_extra_row_on_a_fold_is_counted_even_if_the_columns_round_the_other_way() {
        let map = compare_pixels(line(900, 12), line(901, 11), true).unwrap();
        assert_eq!(map.changed, 911);
        assert_eq!(map.compared, 10_811);
        assert_eq!(map.highlights.len(), 901 * 12 * 4);
        assert_eq!(&map.highlights[900 * 4..901 * 4], &[66, 162, 255, 255]);
    }

    #[test]
    fn only_valid_bounded_bands_reach_the_comparison() {
        for bad in [line(1, -1), line(1, 129), line(-1, 1)] {
            assert!(compare_pixels(bad, line(1, 128), false).is_none());
        }
        let mut short = line(4096, 128);
        short.bgra.pop();
        assert!(compare_pixels(line(4096, 128), short, true).is_none());
    }
}
