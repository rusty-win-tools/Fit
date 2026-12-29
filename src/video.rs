use crate::{
    engine::{Candidate, Preview, Work},
    native,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    thread,
    time::Duration,
};
use windows::{
    Foundation::TimeSpan,
    Media::{
        Editing::{MediaClip, MediaComposition, MediaTrimmingPreference, VideoFramePrecision},
        MediaProperties::{AudioEncodingProperties, MediaEncodingProfile, VideoEncodingQuality},
        Transcoding::TranscodeFailureReason,
    },
    Storage::StorageFile,
};
use windows_future::{AsyncOperationProgressHandler, AsyncStatus};

const MIN_RATE: u32 = 32_000;
const MAX_RATE: u32 = 64_000_000;
const PASSES: u32 = 6;

struct Clip {
    width: u32,
    height: u32,
    seconds: f64,
    fps: (u32, u32),
    audio: bool,
}

impl Clip {
    fn read(file: &StorageFile) -> Result<(Self, MediaClip)> {
        let clip = MediaClip::CreateFromFileAsync(file)?
            .get()
            .context("Windows could not decode the video. Check the file and installed codecs")?;
        let video = clip.GetVideoEncodingProperties()?;
        let width = video.Width()?;
        let height = video.Height()?;
        let seconds = clip.OriginalDuration()?.Duration as f64 / 10_000_000.;
        ensure!(
            width > 0 && height > 0 && seconds > 0.,
            "Missing video track or duration."
        );
        let rate = video.FrameRate()?;
        let fps = match (rate.Numerator()?, rate.Denominator()?) {
            (0, _) | (_, 0) => (30, 1),
            ratio => ratio,
        };
        let audio = clip.EmbeddedAudioTracks()?.Size()? > 0;
        Ok((
            Self {
                width,
                height,
                seconds,
                fps,
                audio,
            },
            clip,
        ))
    }

    fn profile(&self, rate: u32, audio: u32) -> Result<MediaEncodingProfile> {
        let profile = MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD1080p)?;
        let video = profile.Video()?;
        let ceiling = match rate {
            ..140_000 => 15,
            140_000..400_000 => 24,
            400_000..2_000_000 => 30,
            _ => 60,
        };
        let (num, den) = if f64::from(self.fps.0) / f64::from(self.fps.1) > f64::from(ceiling) {
            (ceiling, 1)
        } else {
            self.fps
        };
        let pixels = (f64::from(rate) * f64::from(den) / (0.07 * f64::from(num))).max(160. * 90.);
        let scale = (pixels / (f64::from(self.width) * f64::from(self.height)))
            .sqrt()
            .min(3840. / f64::from(self.width.max(self.height)))
            .min(1.);
        let side = |n| ((f64::from(n) * scale / 2.).round() as u32 * 2).max(16);
        video.SetWidth(side(self.width))?;
        video.SetHeight(side(self.height))?;
        video.SetBitrate(rate)?;
        video.FrameRate()?.SetNumerator(num)?;
        video.FrameRate()?.SetDenominator(den)?;
        if self.audio {
            profile.SetAudio(&AudioEncodingProperties::CreateAac(48_000, 2, audio)?)?;
        } else {
            profile.SetAudio(None::<&AudioEncodingProperties>)?;
        }
        Ok(profile)
    }
}

pub fn preview(path: &Path, sample: u32) -> Result<Preview> {
    let (info, clip) = Clip::read(&native::storage_file(path)?)?;
    let video = MediaComposition::new()?;
    video.Clips()?.Append(&clip)?;
    let position = f64::from(sample.min(99)) * info.seconds / 100.;
    let scale = (1280. / f64::from(info.width.max(info.height))).min(1.);
    let frame = video
        .GetThumbnailAsync(
            TimeSpan {
                Duration: (position * 10_000_000.) as i64,
            },
            (f64::from(info.width) * scale).round() as i32,
            (f64::from(info.height) * scale).round() as i32,
            VideoFramePrecision::NearestFrame,
        )?
        .get()?;
    let data = native::stream_bytes(frame.GetInputStreamAt(0)?, frame.Size()?)?;
    Ok(Preview {
        image: image::load_from_memory(&data)?,
        description: format!(
            "{} × {} px • {position:.1} / {:.1} s",
            info.width, info.height, info.seconds
        ),
        pages: 1,
    })
}

fn transcode(
    work: &Work<'_>,
    input: &MediaComposition,
    path: &Path,
    profile: &MediaEncodingProfile,
    label: &str,
) -> Result<()> {
    let action = input.RenderToFileWithProfileAsync(
        &native::storage_file(path)?,
        MediaTrimmingPreference::Precise,
        profile,
    )?;
    let percent = Arc::new(AtomicU32::new(0));
    let progress = percent.clone();
    let _ = action.SetProgress(
        &AsyncOperationProgressHandler::<TranscodeFailureReason, f64>::new(move |_, value| {
            progress.store(*value as u32, Ordering::Relaxed);
            Ok(())
        }),
    );
    while action.Status()? == AsyncStatus::Started {
        let done = percent.load(Ordering::Relaxed);
        if let Err(cancelled) = work.step(format!("{label} • {done}%")) {
            let _ = action.Cancel();
            let _ = action.get();
            return Err(cancelled);
        }
        thread::sleep(Duration::from_millis(100));
    }
    match action.get().context("Windows video conversion failed")? {
        TranscodeFailureReason::None => Ok(()),
        TranscodeFailureReason::CodecNotFound => {
            bail!("Windows is missing a required video or audio codec.")
        }
        TranscodeFailureReason::InvalidProfile => {
            bail!("Windows cannot encode this video with the requested profile.")
        }
        _ => bail!("Windows cannot convert this video to MP4."),
    }
}

pub fn compress(work: &Work<'_>) -> Result<Candidate> {
    let file = native::storage_file(work.input)?;
    let (source, clip) = Clip::read(&file)?;
    let target = work.options.target;
    if work.bytes <= target {
        return work.copy_original();
    }
    let composition = MediaComposition::new()?;
    composition.Clips()?.Append(&clip)?;
    ensure!(
        target >= 1024,
        "The limit is too small for an MP4. Increase it to fit the entire video."
    );
    let budget = target as f64 * 8. / source.seconds;
    let audio = if !source.audio {
        0
    } else if budget < 1_000_000. {
        96_000
    } else if budget < 4_000_000. {
        128_000
    } else {
        192_000
    };
    let mut rate = ((budget * 0.96 - f64::from(audio)) as u32).clamp(MIN_RATE, MAX_RATE);
    let mut lower = 0;
    let mut upper = MAX_RATE;
    let mut best = None;
    let mut smallest = u64::MAX;
    for pass in 1..=PASSES {
        let label = format!("H.264 • pass {pass}/{PASSES} • {} kb/s", rate / 1000);
        work.step(&label)?;
        let output = work.staging("mp4")?.into_temp_path();
        let profile = source.profile(rate, audio)?;
        if let Err(error) = transcode(work, &composition, &output, &profile, &label) {
            if best.is_some() && !work.cancel.load(Ordering::Relaxed) {
                break;
            }
            return Err(error);
        }
        let measured = fs::metadata(&output)?.len();
        ensure!(measured > 0, "Windows produced an empty video.");
        smallest = smallest.min(measured);
        let ratio = target as f64 / measured as f64;
        if measured <= target {
            let (result, _) = Clip::read(&native::storage_file(&output)?)?;
            ensure!(
                (result.seconds - source.seconds).abs() <= 0.25,
                "Video duration changed from {:.3} to {:.3} seconds; no copy saved.",
                source.seconds,
                result.seconds
            );
            ensure!(
                !source.audio || result.audio,
                "Audio was lost; no copy saved."
            );
            best = Some(Candidate {
                file: output,
                details: format!(
                    "MP4 • H.264{} • {} × {} px • {:.1} s • {} kb/s requested",
                    if source.audio { " + AAC" } else { "" },
                    result.width,
                    result.height,
                    result.seconds,
                    rate / 1000
                ),
            });
            lower = rate;
            if ratio < 1.04 || rate == MAX_RATE {
                break;
            }
        } else {
            upper = rate;
            if rate == MIN_RATE {
                break;
            }
        }
        // Frame complexity, audio and MP4 tables make the requested bitrate only an estimate.
        // Use measured sizes to bracket the best encodable rate, keeping the best complete file.
        let next = if lower > 0 && upper < MAX_RATE {
            lower + (upper - lower) / 2
        } else if lower == 0 && pass == PASSES - 1 {
            MIN_RATE
        } else {
            let estimate = f64::from(rate + audio) * ratio * 0.96 - f64::from(audio);
            let ceiling = if lower == 0 {
                (rate * 9 / 10).max(MIN_RATE)
            } else {
                (rate * 2).min(MAX_RATE)
            };
            (estimate as u32).clamp(MIN_RATE, ceiling)
        };
        if next == rate || (best.is_some() && next.abs_diff(rate) < rate / 50) {
            break;
        }
        rate = next;
    }
    best.with_context(|| format!(
        "Cannot fit the whole video in {target} bytes. Smallest attempt: {smallest} bytes. Increase the limit."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Options, export, workspace};
    use image::{Rgb, RgbImage};
    use std::sync::atomic::AtomicBool;
    use windows::Media::Editing::BackgroundAudioTrack;

    fn tone(path: &Path) -> Result<BackgroundAudioTrack> {
        let data_size = 2 * 48_000 * 2u32;
        let mut wav = b"RIFF".to_vec();
        wav.extend_from_slice(&(36 + data_size).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        wav.extend_from_slice(&48_000u32.to_le_bytes());
        wav.extend_from_slice(&96_000u32.to_le_bytes());
        wav.extend_from_slice(b"\x02\0\x10\0data");
        wav.extend_from_slice(&data_size.to_le_bytes());
        for i in 0..96_000 {
            let sample = (f64::from(i) * 440. * std::f64::consts::TAU / 48_000.).sin();
            wav.extend_from_slice(&((sample * 16_000.) as i16).to_le_bytes());
        }
        fs::write(path, wav)?;
        Ok(BackgroundAudioTrack::CreateFromFileAsync(&native::storage_file(path)?)?.get()?)
    }

    fn fixture(path: &Path) -> Result<()> {
        let composition = MediaComposition::new()?;
        let mut seed = 43u32;
        for index in 0..4 {
            let photo = path.with_extension(format!("{index}.png"));
            RgbImage::from_fn(640, 360, |_, _| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                Rgb([(seed >> 8) as u8, (seed >> 16) as u8, (seed >> 24) as u8])
            })
            .save(&photo)?;
            let clip = MediaClip::CreateFromImageFileAsync(
                &native::storage_file(&photo)?,
                TimeSpan {
                    Duration: 5_000_000,
                },
            )?
            .get()?;
            composition.Clips()?.Append(&clip)?;
        }
        composition
            .BackgroundAudioTracks()?
            .Append(&tone(&path.with_extension("wav"))?)?;
        fs::File::create(path)?;
        let profile = MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD720p)?;
        profile.Video()?.SetWidth(640)?;
        profile.Video()?.SetHeight(360)?;
        profile.Video()?.SetBitrate(5_000_000)?;
        let result = composition
            .RenderToFileWithProfileAsync(
                &native::storage_file(path)?,
                MediaTrimmingPreference::Precise,
                &profile,
            )?
            .get()?;
        ensure!(
            result == TranscodeFailureReason::None,
            "Fixture encoding failed: {result:?}"
        );
        Ok(())
    }

    #[test]
    fn native_mp4_keeps_duration_and_respects_the_actual_file_limit() -> Result<()> {
        let dir = workspace();
        let input = dir.path().join("video.mp4");
        native::with_runtime(|| fixture(&input))?;
        let target = fs::metadata(&input)?.len() / 3;
        let options = Options {
            target,
            folder: None,
            flatten_pdf: false,
        };
        let out = export(&input, &options, &AtomicBool::new(false), |_| {})?;
        assert_eq!(out.after, fs::metadata(&out.path)?.len());
        assert!(out.after <= target && out.after > 1024);
        let shot = crate::preview(&out.path, 50)?;
        assert!(shot.image.width() >= 100);
        native::with_runtime(|| {
            let (info, _) = Clip::read(&native::storage_file(&out.path)?)?;
            assert!((info.seconds - 2.).abs() < 0.25);
            assert!(info.audio);
            Ok(())
        })?;
        let impossible = Options {
            target: 1024,
            ..options
        };
        assert!(export(&input, &impossible, &AtomicBool::new(false), |_| {}).is_err());
        // The Windows media service can hold a source handle briefly after completion.
        for _ in 0..40 {
            if fs::remove_file(&input).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        dir.close()?;
        Ok(())
    }
}
