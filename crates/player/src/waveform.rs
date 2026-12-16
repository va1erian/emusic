//! Whole-track waveform overview for the transport bar's seek strip.
//!
//! The loaded track is decoded a second time, on a worker thread, through its
//! own BASS *decode* channel (never the playing one), and folded into
//! [`WAVEFORM_BUCKETS`] peak amplitudes the UI draws as a waveform it can
//! click to seek. [`PeakAccumulator`] is the pure folding step, so it is unit
//! tested without BASS.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use bass::{Channel, MusicFlags, StreamFlags};

use crate::backend::{is_sid_file, is_tracker_module};
use crate::error::PlayerError;
use crate::midi::is_midi_file;

/// How many peaks an overview holds: enough for one per device pixel of a
/// seek strip on a wide, high-DPI window.
pub const WAVEFORM_BUCKETS: usize = 2048;

/// Peak blocks per second of audio collected while decoding, before the
/// blocks are resampled to the requested bucket count. Decoupling the two
/// means the decoder needn't know the track's exact length up front (VBR
/// streams only estimate it).
const BLOCKS_PER_SECOND: u32 = 100;

/// Interleaved samples read from the decode channel per call.
const READ_SAMPLES: usize = 64 * 1024;

/// Folds decoded, interleaved float samples into fixed-length peak blocks,
/// then into a normalised overview.
#[derive(Debug, Clone)]
pub struct PeakAccumulator {
    /// Interleaved samples per block (frames per block × channels).
    block_samples: usize,
    blocks: Vec<f32>,
    current: f32,
    filled: usize,
}

impl PeakAccumulator {
    /// An accumulator for audio at `sample_rate` Hz with `channels`
    /// interleaved channels.
    pub fn new(sample_rate: u32, channels: u32) -> Self {
        let frames = (sample_rate / BLOCKS_PER_SECOND).max(1) as usize;
        Self {
            block_samples: frames * channels.max(1) as usize,
            blocks: Vec::new(),
            current: 0.0,
            filled: 0,
        }
    }

    /// Feeds the next run of interleaved samples. Runs may split frames; the
    /// block boundary is counted in samples, so that is harmless.
    pub fn push(&mut self, samples: &[f32]) {
        for sample in samples {
            self.current = self.current.max(sample.abs());
            self.filled += 1;
            if self.filled == self.block_samples {
                self.blocks.push(self.current);
                self.current = 0.0;
                self.filled = 0;
            }
        }
    }

    /// Resamples the collected blocks to `buckets` peaks (each the loudest
    /// block it covers), normalised so the loudest is `1.0`. Returns `None`
    /// when nothing was decoded.
    pub fn finish(mut self, buckets: usize) -> Option<Vec<f32>> {
        if self.filled > 0 {
            self.blocks.push(self.current);
        }
        let count = self.blocks.len();
        if count == 0 || buckets == 0 {
            return None;
        }
        let mut peaks: Vec<f32> = (0..buckets)
            .map(|bucket| {
                let start = bucket * count / buckets;
                let end = ((bucket + 1) * count / buckets).max(start + 1).min(count);
                self.blocks[start..end].iter().copied().fold(0.0, f32::max)
            })
            .collect();
        let loudest = peaks.iter().copied().fold(0.0, f32::max);
        if loudest > 0.0 {
            for peak in &mut peaks {
                *peak = (*peak / loudest).min(1.0);
            }
        }
        Some(peaks)
    }
}

/// Decodes `path` through a fresh BASS decode channel into a [`WAVEFORM_BUCKETS`]
/// overview, giving up early (`Ok(None)`) once `cancel` is set.
///
/// SID tunes (rendered by their own engine, not BASS) and MIDI files
/// (rendering a whole song through a soundfont is far costlier than decoding)
/// have no overview: `Ok(None)`.
pub fn decode_waveform(
    bass: &bass::Bass,
    path: &Path,
    cancel: &AtomicBool,
) -> Result<Option<Vec<f32>>, PlayerError> {
    if is_sid_file(path) || is_midi_file(path) {
        return Ok(None);
    }
    if is_tracker_module(path) {
        // STOPBACK ends the decode at a backward jump, matching playback, so
        // a looping module doesn't decode forever.
        let flags =
            MusicFlags::DECODE | MusicFlags::FLOAT | MusicFlags::PRESCAN | MusicFlags::STOPBACK;
        let music = bass.open_music(path, flags, 0)?;
        fold_channel(&music, cancel)
    } else {
        let stream = bass.open_stream(path, StreamFlags::DECODE | StreamFlags::FLOAT)?;
        fold_channel(&stream, cancel)
    }
}

/// Reads `channel` to its end through a [`PeakAccumulator`].
fn fold_channel(
    channel: &impl Channel,
    cancel: &AtomicBool,
) -> Result<Option<Vec<f32>>, PlayerError> {
    let info = channel.info()?;
    let mut accumulator = PeakAccumulator::new(info.freq, info.channels);
    let mut buffer = vec![0f32; READ_SAMPLES];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        // A decode channel reports its end as an error (`BASS_ERROR_ENDED`).
        match channel.get_data_f32(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => accumulator.push(&buffer[..read.min(buffer.len())]),
        }
    }
    Ok(accumulator.finish(WAVEFORM_BUCKETS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_hold_the_loudest_sample_of_either_channel() {
        // 200 Hz stereo: 2 frames (4 samples) per block.
        let mut accumulator = PeakAccumulator::new(200, 2);
        accumulator.push(&[0.1, -0.4, 0.2, 0.0, 0.05, 0.05]);
        accumulator.push(&[0.0, -0.2]);
        let peaks = accumulator.finish(2).expect("two blocks decoded");
        assert_eq!(peaks, vec![1.0, 0.5]);
    }

    #[test]
    fn a_partial_trailing_block_still_counts() {
        let mut accumulator = PeakAccumulator::new(100, 1);
        accumulator.push(&[0.5, 0.25]);
        assert_eq!(accumulator.finish(1), Some(vec![1.0]));
    }

    #[test]
    fn blocks_are_resampled_to_the_bucket_count() {
        let mut accumulator = PeakAccumulator::new(100, 1);
        // One sample per block: eight blocks, the loudest in the third.
        accumulator.push(&[0.1, 0.2, 0.8, 0.1, 0.4, 0.4, 0.2, 0.2]);
        let peaks = accumulator.clone().finish(4).expect("decoded");
        let expected = [0.25, 1.0, 0.5, 0.25];
        assert_eq!(peaks.len(), expected.len());
        for (peak, expected) in peaks.iter().zip(expected) {
            assert!((peak - expected).abs() < 1e-6, "{peaks:?}");
        }

        // More buckets than blocks repeats blocks rather than leaving gaps.
        let stretched = accumulator.finish(16).expect("decoded");
        assert_eq!(stretched.len(), 16);
        assert!(stretched.iter().all(|peak| *peak > 0.0));
    }

    #[test]
    fn silence_stays_flat_and_nothing_decoded_is_none() {
        let mut silent = PeakAccumulator::new(100, 1);
        silent.push(&[0.0; 4]);
        assert_eq!(silent.finish(2), Some(vec![0.0, 0.0]));
        assert_eq!(PeakAccumulator::new(44_100, 2).finish(8), None);
    }
}
