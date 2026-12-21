//! Decode one packet at a time. Stream the selection directly into a temporary WAV.
use anyhow::{ensure, Context, Result};
use std::{fs::File, io::BufWriter, path::Path};
use symphonia::core::{
    audio::SampleBuffer,
    errors::Error,
    formats::FormatOptions,
    io::MediaSourceStream,
    meta::{Limit, MetadataOptions},
    probe::Hint,
};

#[derive(Clone, Copy)]
pub struct Edit {
    pub start: f64,
    pub end: f64,
    pub volume: i16,
    pub fade: bool,
}

// Use the same decoder and sample clock for the timeline and export.
fn walk(
    path: &Path,
    from: f64,
    to: f64,
    mut sample: impl FnMut(f32, u32) -> Result<()>,
) -> Result<u32> {
    let file = File::open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= 128 * 1024 * 1024,
        "Invalid size"
    );
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut reader = symphonia::default::get_probe()
        .format(
            &Hint::new(),
            stream,
            &FormatOptions::default(),
            &MetadataOptions {
                limit_metadata_bytes: Limit::Maximum(65536),
                limit_visual_bytes: Limit::Maximum(0),
            },
        )?
        .format;
    let track = reader
        .default_track()
        .ok_or_else(|| anyhow::anyhow!("Missing track"))?;
    let id = track.id;
    let mut decoder =
        symphonia::default::get_codecs().make(&track.codec_params, &Default::default())?;
    let mut rate = 0;
    let mut pos = 0;

    loop {
        let packet = match reader.next_packet() {
            Ok(packet) => packet,
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        };
        if packet.track_id() != id {
            continue;
        }
        let audio = decoder.decode(&packet)?;
        let spec = *audio.spec();
        let channels = spec.channels.count();
        ensure!(
            (8000..=96000).contains(&spec.rate)
                && (rate == 0 || spec.rate == rate)
                && (1..=2).contains(&channels)
                && audio.frames() <= 131072,
            "Unsupported audio"
        );
        rate = spec.rate;
        let start = (from * rate as f64).round() as usize;
        let end = (to * rate as f64).round() as usize;
        let next = pos + audio.frames();
        if next > start {
            let mut samples = SampleBuffer::<f32>::new(audio.frames() as u64, spec);
            samples.copy_interleaved_ref(audio);
            for frame in samples
                .samples()
                .chunks_exact(channels)
                .take(end - pos)
                .skip(start.saturating_sub(pos))
            {
                let mono = frame.iter().sum::<f32>() / channels as f32;
                sample(mono, rate)?;
            }
        }
        pos = next;
        if pos >= end {
            break;
        }
    }
    Ok(rate)
}

#[derive(Default)]
pub struct Waveform {
    pub duration_ms: u32,
    pub peaks: Vec<u8>,
}

pub fn waveform(path: &Path) -> Result<Waveform> {
    // One byte per 10 ms, reduced to 256 peaks before returning to GPUI.
    let mut bins = Vec::<u8>::new();
    let mut frames = 0u64;
    let rate = walk(path, 0., 3600., |sample, rate| {
        let index = (frames * 100 / rate as u64) as usize;
        if index == bins.len() {
            bins.push(0);
        }
        bins[index] = bins[index].max((sample.abs() * 255.) as u8);
        frames += 1;
        Ok(())
    })?;
    ensure!(frames > 0 && rate > 0, "Empty file");
    let duration_ms = (frames * 1000 / rate as u64) as u32;
    ensure!(duration_ms > 0, "Empty audio");
    let mut peaks = vec![0; 256];
    for (i, &peak) in bins.iter().enumerate() {
        let index = i * 256 / bins.len();
        peaks[index] = peaks[index].max(peak);
    }
    Ok(Waveform { duration_ms, peaks })
}

pub fn render(path: &Path, edit: Edit) -> Result<tempfile::TempPath> {
    render_in(path, edit, &super::sounds_dir())
}

fn render_in(path: &Path, edit: Edit, dir: &Path) -> Result<tempfile::TempPath> {
    ensure!(
        edit.start >= 0.
            && edit.end <= 3600.
            && edit.end > edit.start
            && edit.end - edit.start <= 60.0000001
            && (1..=200).contains(&edit.volume),
        "Invalid range"
    );
    std::fs::create_dir_all(dir)?;
    let file = tempfile::Builder::new()
        .prefix(".edit-")
        .suffix(".wav")
        .tempfile_in(dir)?;
    let mut writer = None;
    let mut written = 0usize;
    let mut expected = 0usize;
    let mut fade_frames = 0usize;
    walk(path, edit.start, edit.end, |mono, sample_rate| {
        // Match the decoder's rounded frame boundaries, even for fractional times.
        if writer.is_none() {
            expected = (edit.end * sample_rate as f64).round() as usize
                - (edit.start * sample_rate as f64).round() as usize;
            if edit.fade {
                fade_frames = (sample_rate as usize / 2).min(expected / 2);
            }
            writer = Some(hound::WavWriter::new(
                BufWriter::new(file.reopen()?),
                hound::WavSpec {
                    channels: 1,
                    sample_rate,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                },
            )?);
        }
        let distance = written.min(expected - 1 - written);
        let mut pcm = (mono * i16::MAX as f32 * edit.volume as f32 / 100.) as i16;
        if distance < fade_frames {
            pcm = (pcm as f32 * distance as f32 / fade_frames as f32) as i16;
        }
        writer
            .as_mut()
            .context("Missing WAV writer")?
            .write_sample(pcm)?;
        written += 1;
        Ok(())
    })?;
    ensure!(written == expected, "Audio ended before the selected range");
    writer.context("Empty selection")?.finalize()?;
    Ok(file.into_temp_path())
}

pub fn save(file: tempfile::TempPath, source: &Path) -> Result<String> {
    let stem: String = source
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ')
        .take(24)
        .collect();
    let stem = if stem.trim().is_empty() {
        "Clip"
    } else {
        stem.trim()
    };
    let dir = file.parent().context("Invalid destination")?.to_owned();
    let mut tmp = file;
    for i in 1..=999 {
        let name = format!("ringtone-{stem}-{i}.wav");
        match tmp.persist_noclobber(dir.join(&name)) {
            Ok(()) => return Ok(name),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => tmp = e.path,
            Err(e) => return Err(e.error.into()),
        }
    }
    anyhow::bail!("Too many clips")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(path: &Path, edit: Edit) -> Result<(u32, Vec<i16>)> {
        let dir = tempfile::tempdir()?;
        let clip = render_in(path, edit, dir.path())?;
        let mut reader = hound::WavReader::open(&clip)?;
        Ok((
            reader.spec().sample_rate,
            reader.samples::<i16>().collect::<hound::Result<Vec<_>>>()?,
        ))
    }

    #[test]
    fn mp3_exports_playable_wav_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/sounds/ringtone-zalo.mp3");
        let edit = Edit {
            start: 0.,
            end: 0.2,
            volume: 100,
            fade: false,
        };
        for index in 1..=2 {
            let tmp = render_in(&path, edit, dir.path()).unwrap();
            let name = save(tmp, Path::new("Tết!.mp3")).unwrap();
            assert_eq!(name, format!("ringtone-Tết-{index}.wav"));
            assert!(super::super::is_safe_sound_name(&name));
            let wav = hound::WavReader::open(dir.path().join(name)).unwrap();
            assert_eq!(wav.spec().channels, 1);
            assert_eq!(wav.duration(), wav.spec().sample_rate / 5);
        }
    }

    #[test]
    fn maximum_clip_from_long_stereo_source() {
        // A sparse PCM file keeps the test fixture off the heap.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long.wav");
        let mut header = super::super::placeholder_wav();
        header.truncate(44);
        let bytes = 240u32 * 96000 * 4;
        header[4..8].copy_from_slice(&(bytes + 36).to_le_bytes());
        header[22..24].copy_from_slice(&2u16.to_le_bytes());
        header[24..28].copy_from_slice(&96000u32.to_le_bytes());
        header[28..32].copy_from_slice(&384000u32.to_le_bytes());
        header[32..34].copy_from_slice(&4u16.to_le_bytes());
        header[40..44].copy_from_slice(&bytes.to_le_bytes());
        std::fs::write(&path, header).unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(bytes as u64 + 44)
            .unwrap();
        let edit = Edit {
            start: 180.,
            end: 240.,
            volume: 100,
            fade: true,
        };
        let tmp = render_in(&path, edit, dir.path()).unwrap();
        assert_eq!(hound::WavReader::open(&tmp).unwrap().duration(), 60 * 96000);
    }

    #[test]
    fn trim_gain_fades_and_bounds() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), super::super::placeholder_wav()).unwrap();
        let edit = Edit {
            start: 0.1,
            end: 0.3,
            volume: 50,
            fade: false,
        };
        let wave = waveform(file.path()).unwrap();
        assert_eq!(wave.duration_ms, 600);
        assert_eq!(wave.peaks.len(), 256);
        assert!(wave.peaks.iter().any(|&n| n > 10));
        let (rate, clip) = decode(file.path(), edit).unwrap();
        assert_eq!((rate, clip.len()), (44100, 8820));
        let full = decode(
            file.path(),
            Edit {
                volume: 100,
                ..edit
            },
        )
        .unwrap()
        .1;
        assert!(full.iter().any(|s| s.unsigned_abs() > 1000));
        assert!(clip.iter().zip(full).all(|(&a, b)| a == b / 2));
        let faded = decode(file.path(), Edit { fade: true, ..edit }).unwrap().1;
        assert_eq!((faded[0], faded[8819]), (0, 0));
        for end in [0., 61., f64::NAN] {
            assert!(decode(file.path(), Edit { end, ..edit }).is_err());
        }
        assert!(decode(
            file.path(),
            Edit {
                start: 1.,
                end: 2.,
                ..edit
            }
        )
        .is_err());
    }
}
