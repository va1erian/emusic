//! Toolkit-agnostic geometry for the transport bar's waveform seek strip: the
//! track's overview (see [`PlayerApi::waveform`]) drawn as one bar per pixel
//! column, with the played part highlighted, clicked or dragged to seek.
//!
//! [`PlayerApi::waveform`]: crate::player_api::PlayerApi::waveform

/// The quietest a column is drawn, as a fraction of the strip's height, so
/// silence still reads as a thin line the user can aim at.
pub const MIN_COLUMN: f32 = 0.06;

/// Reduces `peaks` to `columns` heights in `MIN_COLUMN..=1.0`, each the
/// loudest peak its column covers (so a short transient is never dropped
/// between columns). Empty when either is empty.
pub fn column_heights(peaks: &[f32], columns: usize) -> Vec<f32> {
    let count = peaks.len();
    if count == 0 || columns == 0 {
        return Vec::new();
    }
    (0..columns)
        .map(|column| {
            let start = column * count / columns;
            let end = ((column + 1) * count / columns).max(start + 1).min(count);
            let peak = peaks[start..end].iter().copied().fold(0.0, f32::max);
            peak.clamp(0.0, 1.0).max(MIN_COLUMN)
        })
        .collect()
}

/// The track fraction (`0.0..=1.0`) under pointer `x` on a strip `width`
/// pixels wide, both in the strip's own coordinates. A drag past either end
/// pins to it.
pub fn fraction_at(x: i32, width: i32) -> f64 {
    if width <= 0 {
        return 0.0;
    }
    (f64::from(x) / f64::from(width)).clamp(0.0, 1.0)
}

/// How many of `columns` lie before the playhead at `fraction` of the track.
pub fn played_columns(fraction: f64, columns: usize) -> usize {
    ((fraction.clamp(0.0, 1.0) * columns as f64).round() as usize).min(columns)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_keep_the_loudest_peak_they_cover() {
        let peaks = [0.1, 0.9, 0.2, 0.3, 0.0, 0.0, 0.5, 0.4];
        assert_eq!(column_heights(&peaks, 4), vec![0.9, 0.3, MIN_COLUMN, 0.5]);
        assert_eq!(column_heights(&peaks, 1), vec![0.9]);
    }

    #[test]
    fn more_columns_than_peaks_stretches_without_gaps() {
        let heights = column_heights(&[0.5, 1.0], 6);
        assert_eq!(heights, vec![0.5, 0.5, 0.5, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn empty_input_has_no_columns() {
        assert!(column_heights(&[], 10).is_empty());
        assert!(column_heights(&[0.5], 0).is_empty());
    }

    #[test]
    fn pointer_maps_to_a_clamped_fraction() {
        assert_eq!(fraction_at(50, 200), 0.25);
        assert_eq!(fraction_at(-10, 200), 0.0);
        assert_eq!(fraction_at(250, 200), 1.0);
        assert_eq!(fraction_at(5, 0), 0.0);
    }

    #[test]
    fn played_columns_round_to_the_playhead() {
        assert_eq!(played_columns(0.0, 100), 0);
        assert_eq!(played_columns(0.333, 100), 33);
        assert_eq!(played_columns(1.5, 100), 100);
    }
}
