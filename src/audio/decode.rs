//! Symphonia wrapper: any MP4/AAC byte source -> interleaved stereo f32.

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

pub struct TrackDecoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    pub sample_rate: u32,
    channels: usize,
    pub duration: Option<f64>,
    scratch: Option<SampleBuffer<f32>>,
}

impl TrackDecoder {
    pub fn open(src: Box<dyn MediaSource>) -> Result<Self, String> {
        let opts = MediaSourceStreamOptions {
            // Chunks are already 256 KiB; keep Symphonia's own buffer small.
            buffer_len: 64 * 1024,
        };
        let mss = MediaSourceStream::new(src, opts);
        let mut hint = Hint::new();
        hint.with_extension("m4a");
        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions {
                    enable_gapless: true,
                    ..Default::default()
                },
                &MetadataOptions::default(),
            )
            .map_err(|e| format!("can't read stream: {e}"))?;
        let format = probed.format;
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or("no audio track")?;
        let track_id = track.id;
        let params = track.codec_params.clone();
        let sample_rate = params.sample_rate.ok_or("unknown sample rate")?;
        let channels = params.channels.map(|c| c.count()).unwrap_or(2).max(1);
        let duration = match (params.n_frames, params.time_base) {
            (Some(n), Some(tb)) => {
                let t = tb.calc_time(n);
                Some(t.seconds as f64 + t.frac)
            }
            _ => None,
        };
        let decoder = symphonia::default::get_codecs()
            .make(&params, &DecoderOptions::default())
            .map_err(|e| format!("unsupported audio: {e}"))?;
        Ok(Self {
            format,
            decoder,
            track_id,
            sample_rate,
            channels,
            duration,
            scratch: None,
        })
    }

    /// Decode one packet and append stereo samples to `out`.
    /// Returns `Ok(false)` at the end of the stream.
    pub fn decode_next(&mut self, out: &mut Vec<f32>) -> Result<bool, String> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(false)
                }
                Err(SymError::ResetRequired) => return Ok(false),
                Err(e) => return Err(e.to_string()),
            };
            if packet.track_id() != self.track_id {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    let spec = *decoded.spec();
                    let need = decoded.capacity();
                    let sb = match &mut self.scratch {
                        Some(sb) if sb.capacity() >= need * spec.channels.count() => sb,
                        slot => slot.insert(SampleBuffer::<f32>::new(need as u64, spec)),
                    };
                    sb.copy_interleaved_ref(decoded);
                    let s = sb.samples();
                    match self.channels {
                        1 => {
                            for &x in s {
                                out.push(x);
                                out.push(x);
                            }
                        }
                        2 => out.extend_from_slice(s),
                        n => {
                            for frame in s.chunks_exact(n) {
                                out.push(frame[0]);
                                out.push(frame[1]);
                            }
                        }
                    }
                    return Ok(true);
                }
                // A corrupt packet is not fatal; skip it.
                Err(SymError::DecodeError(_)) => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
    }

    pub fn seek(&mut self, secs: f64) -> Result<(), String> {
        let secs = secs.max(0.0);
        self.format
            .seek(
                SeekMode::Coarse,
                SeekTo::Time {
                    time: Time::from(secs),
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|e| format!("seek failed: {e}"))?;
        self.decoder.reset();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::ranged::testing::MemFetch;
    use crate::audio::ranged::RangedSource;

    fn open_fixture() -> (TrackDecoder, MemFetch) {
        let data = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tone.m4a")).unwrap();
        let f = MemFetch::new(data.clone());
        let src = RangedSource::new(f.clone(), data.len() as u64);
        (TrackDecoder::open(Box::new(src)).expect("open"), f)
    }

    #[test]
    fn decodes_three_second_tone() {
        let (mut d, _) = open_fixture();
        assert_eq!(d.sample_rate, 44100);
        let mut out = Vec::new();
        while d.decode_next(&mut out).unwrap() {}
        let secs = out.len() as f64 / 2.0 / 44100.0;
        assert!((2.8..3.3).contains(&secs), "decoded {secs}s");
        let peak = out.iter().fold(0f32, |m, x| m.max(x.abs()));
        assert!(peak > 0.05 && peak <= 1.0, "peak {peak}");
        assert!(d.duration.map_or(true, |d| (2.8..3.3).contains(&d)));
    }

    #[test]
    fn seeking_skips_ahead() {
        let (mut d, _) = open_fixture();
        d.seek(2.0).unwrap();
        let mut out = Vec::new();
        while d.decode_next(&mut out).unwrap() {}
        let secs = out.len() as f64 / 2.0 / 44100.0;
        assert!((0.5..1.6).contains(&secs), "left {secs}s after seeking to 2s");
    }
}
