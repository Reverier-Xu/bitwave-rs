//! Lightweight one-point-per-second audio envelope.
//!
//! [`symphonia`] decodes the container and codec; the envelope itself is a
//! plain RMS reduction, which is all a coarse "where is the chorus" waveform
//! needs. The analysis is intentionally approximate: it is decoded once on a
//! background executor, not in real time, and it does not try to be a metering
//! or loudness implementation.

use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use symphonia::core::{
  codecs::{audio::AudioDecoderOptions, registry::CodecRegistry},
  common::Tier,
  errors::Error as SymphoniaError,
  formats::TrackType,
};
use symphonia_opus::OpusDecoder;

use crate::probe::Container;

/// One normalized envelope point per whole second of the decoded audio.
#[derive(Clone, Default)]
pub struct MusicTrack {
  /// Decoded duration.
  pub duration: Duration,
  /// Normalized RMS values in `0.0..=1.0`, one per second.
  pub points: Vec<f32>,
}

impl MusicTrack {
  /// The average envelope value of all points inside `start..=end` seconds.
  ///
  /// A window that falls between whole-second points falls back to the nearest
  /// point, so a very short track still produces a continuous waveform.
  pub fn average_between(&self, start: f64, end: f64) -> f32 {
    if self.points.is_empty() {
      return 0.0;
    }
    let duration = self.duration.as_secs_f64();
    let start = start.clamp(0.0, duration);
    let end = end.clamp(start, duration);
    let first = start.floor() as usize;
    let last = (end.ceil() as usize).min(self.points.len());
    if first < last {
      let slice = &self.points[first..last];
      return slice.iter().sum::<f32>() / slice.len() as f32;
    }
    let nearest = ((start + end) * 0.5).round() as usize;
    self.points[nearest.min(self.points.len() - 1)]
  }
}

/// How often a growing envelope is handed to the progress callback.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);

/// Decodes the packets of an open `container` and invokes `on_progress` with an
/// envelope snapshot roughly every [`PROGRESS_INTERVAL`].
///
/// Partial snapshots carry the container's total duration when Symphonia knows
/// it; their `points` only cover the seconds decoded so far. `on_progress`
/// returns `false` when nobody is listening any more, which aborts the decode
/// within one report interval: the result is then `Ok(None)`. `Ok(Some(track))`
/// is the complete envelope.
///
/// The caller owns the container: it is the same reader the metadata came from,
/// and it is left positioned at the end of the packet stream.
pub fn analyze(
  container: &mut Container, mut on_progress: impl FnMut(MusicTrack) -> bool,
) -> Result<Option<MusicTrack>> {
  // `default_track` lends a reference tied to the format reader, and the decode
  // loop needs the reader again for every packet: copy what the loop needs out
  // of the track before it starts.
  let (track_id, total_duration, codec_params) = {
    let track = container
      .format()
      .default_track(TrackType::Audio)
      .ok_or_else(|| anyhow!("the media has no audio track"))?;
    let total_duration = track
      .time_base
      .zip(track.duration)
      .and_then(|(time_base, duration)| time_base.calc_duration(duration))
      .map(|time| Duration::from_secs_f64(time.as_secs_f64().max(0.0)))
      .filter(|duration| !duration.is_zero());
    let codec_params = track
      .codec_params
      .as_ref()
      .and_then(|params| params.audio())
      .cloned()
      .ok_or_else(|| anyhow!("the audio track has no codec parameters"))?;
    (track.id, total_duration, codec_params)
  };

  let mut codecs = CodecRegistry::new();
  symphonia::default::register_enabled_codecs(&mut codecs);
  // Symphonia 0.6's `all` set has no Opus decoder yet; this crate fills that
  // gap at the fallback tier, so a future first-party decoder can supersede it.
  codecs.register_audio_decoder_at_tier::<OpusDecoder>(Tier::Fallback);
  let mut decoder = codecs
    .make_audio_decoder(&codec_params, &AudioDecoderOptions::default())
    .context("unsupported audio codec")?;

  let mut sum_squares: Vec<f64> = Vec::new();
  let mut sample_counts: Vec<u32> = Vec::new();
  let mut interleaved: Vec<f32> = Vec::new();
  let mut sample_rate = 0u32;
  let mut frames_seen = 0u64;
  let mut last_emit = Instant::now();
  let mut last_emitted_len = 0usize;

  loop {
    let packet = match container.format().next_packet() {
      Ok(Some(packet)) => packet,
      Ok(None) => break,
      Err(SymphoniaError::ResetRequired) => break,
      Err(error) => return Err(error).context("failed to read the media stream"),
    };
    if packet.track_id != track_id {
      continue;
    }

    let decoded = match decoder.decode(&packet) {
      Ok(decoded) => decoded,
      Err(SymphoniaError::DecodeError(_)) | Err(SymphoniaError::IoError(_)) => continue,
      Err(error) => return Err(error).context("failed to decode the audio stream"),
    };

    let rate = decoded.spec().rate();
    let channels = decoded.spec().channels().count().max(1);
    if sample_rate == 0 {
      sample_rate = rate;
    }
    if sample_rate == 0 {
      continue;
    }

    interleaved.resize(decoded.samples_interleaved(), 0.0);
    decoded.copy_to_slice_interleaved(&mut interleaved);

    for frame in interleaved.chunks_exact(channels) {
      let mono = frame.iter().copied().sum::<f32>() / channels as f32;
      let second = (frames_seen / u64::from(sample_rate)) as usize;
      if sum_squares.len() <= second {
        sum_squares.resize(second + 1, 0.0);
        sample_counts.resize(second + 1, 0);
      }
      sum_squares[second] += f64::from(mono * mono);
      sample_counts[second] = sample_counts[second].saturating_add(1);
      frames_seen += 1;
    }

    if sum_squares.len() > last_emitted_len && last_emit.elapsed() >= PROGRESS_INTERVAL {
      let decoded = Duration::from_secs_f64(frames_seen as f64 / f64::from(sample_rate));
      if !on_progress(snapshot(
        &sum_squares,
        &sample_counts,
        total_duration.unwrap_or(decoded),
      )) {
        return Ok(None);
      }
      last_emit = Instant::now();
      last_emitted_len = sum_squares.len();
    }
  }

  if sample_rate == 0 || frames_seen == 0 {
    return Err(anyhow!("no audio samples were decoded"));
  }

  let decoded = Duration::from_secs_f64(frames_seen as f64 / f64::from(sample_rate));
  let track = snapshot(
    &sum_squares,
    &sample_counts,
    total_duration.unwrap_or(decoded),
  );
  if track.points.len() > last_emitted_len {
    // Completion is decided below: a receiver dropping on this last report does
    // not turn a finished decode into a cancellation.
    let _ = on_progress(track.clone());
  }
  Ok(Some(track))
}

fn snapshot(sum_squares: &[f64], sample_counts: &[u32], duration: Duration) -> MusicTrack {
  let mut points: Vec<f32> = sum_squares
    .iter()
    .zip(sample_counts.iter())
    .map(|(sum, count)| {
      if *count == 0 {
        0.0
      } else {
        (sum / f64::from(*count)).sqrt() as f32
      }
    })
    .collect();

  let peak = points.iter().copied().fold(0.0_f32, f32::max);
  if peak > 0.0 {
    for point in &mut points {
      *point = (*point / peak).clamp(0.0, 1.0);
    }
  }

  MusicTrack { duration, points }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn average_uses_the_points_inside_the_window() {
    let track = MusicTrack {
      duration: Duration::from_secs(4),
      points: vec![0.0, 0.5, 1.0, 0.5],
    };
    assert_eq!(track.average_between(2.0, 3.0), 1.0);
    assert_eq!(track.average_between(0.0, 3.0), 0.5);
  }

  #[test]
  fn average_falls_back_to_the_nearest_point() {
    let track = MusicTrack {
      duration: Duration::from_secs(2),
      points: vec![0.2, 0.8],
    };
    assert_eq!(track.average_between(0.4, 0.6), 0.2);
    assert_eq!(track.average_between(1.4, 1.6), 0.8);
  }
  #[test]
  fn analyze_reduces_a_wav_to_one_point_per_second() {
    use std::{
      f32::consts::TAU,
      fs,
      io::Write as _,
      time::{SystemTime, UNIX_EPOCH},
    };

    let rate = 8_000u32;
    let seconds = 2u32;
    let frames = rate * seconds;
    let path = std::env::temp_dir().join(format!(
      "bitwave-music-track-{}-{}.wav",
      std::process::id(),
      SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos()
    ));

    let mut wav = Vec::with_capacity(44 + frames as usize * 2);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + frames * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(frames * 2).to_le_bytes());
    for frame in 0..frames {
      let amplitude = if frame < rate { 0.5 } else { 0.05 };
      let t = frame as f32 / rate as f32;
      let sample = (TAU * 440.0 * t).sin() * amplitude;
      wav.extend_from_slice(&((sample * f32::from(i16::MAX)) as i16).to_le_bytes());
    }
    let mut file = fs::File::create(&path).expect("create wav");
    file.write_all(&wav).expect("write wav");
    drop(file);

    let mut container = Container::open(&path).expect("open generated wav");
    let mut updates = 0;
    let track = analyze(&mut container, |_| {
      updates += 1;
      true
    })
    .expect("analyze generated wav")
    .expect("analysis completed");
    let _ = fs::remove_file(&path);

    assert!(updates >= 1);
    assert_eq!(track.points.len(), 2);
    assert!(track.points[0] > 0.9);
    assert!(track.points[1] < 0.2);
    assert!((track.duration.as_secs_f64() - 2.0).abs() < 0.01);
  }
}
