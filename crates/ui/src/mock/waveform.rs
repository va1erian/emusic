//! A synthetic waveform overview for the mock player, shaped like a pop song
//! (quiet intro, verses, louder choruses, a breakdown and a fade-out) so the
//! transport bar's seek strip looks realistic in screenshots.

use std::sync::Arc;

/// Peaks in the synthetic overview, matching the real decoder's resolution.
const BUCKETS: usize = emusic_player::waveform::WAVEFORM_BUCKETS;

/// Section loudness over the track: `(start fraction, level)`, each section
/// lasting until the next one starts.
const SECTIONS: &[(f32, f32)] = &[
    (0.00, 0.30),
    (0.08, 0.60),
    (0.24, 0.92),
    (0.36, 0.62),
    (0.50, 0.95),
    (0.63, 0.38),
    (0.72, 1.00),
    (0.88, 0.70),
];

/// The overview for `path`: the same song shape for every track, with
/// texture seeded by the path so different tracks don't look identical.
pub(crate) fn mock_waveform(path: &str) -> Arc<[f32]> {
    // FNV-1a, so the seed is stable across runs and platforms.
    let mut state = path.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    (0..BUCKETS)
        .map(|bucket| {
            let at = bucket as f32 / BUCKETS as f32;
            let level = SECTIONS
                .iter()
                .take_while(|(start, _)| *start <= at)
                .last()
                .map_or(0.0, |(_, level)| *level);
            // Fade in over the first 1% and out over the last 6%.
            let fade = (at / 0.01).min(1.0) * ((1.0 - at) / 0.06).min(1.0);
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let texture = (state >> 40) as f32 / (1u64 << 24) as f32;
            (level * fade * (0.72 + 0.28 * texture)).clamp(0.0, 1.0)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overview_is_deterministic_bounded_and_fades_out() {
        let a = mock_waveform("a.flac");
        assert_eq!(a, mock_waveform("a.flac"));
        assert_ne!(a, mock_waveform("b.flac"));
        assert_eq!(a.len(), BUCKETS);
        assert!(a.iter().all(|peak| (0.0..=1.0).contains(peak)));
        assert!(a[BUCKETS - 1] < 0.05, "the last bucket is faded out");
    }
}
