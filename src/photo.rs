use crate::engine::{Candidate, Preview, Work, highest};
use anyhow::{Context, Result, bail, ensure};
use image::{
    DynamicImage, GenericImageView, ImageDecoder, ImageFormat, ImageReader, Rgb, RgbImage,
    codecs::{
        jpeg::JpegEncoder,
        png::{CompressionType, FilterType, PngDecoder, PngEncoder},
        webp::WebPDecoder,
    },
    imageops,
};
use std::{
    fs::File,
    io::{BufReader, Write},
    path::Path,
};

fn decode(path: &Path) -> Result<DynamicImage> {
    let reader = || File::open(path).map(BufReader::new);
    let mut decoder: Box<dyn ImageDecoder> = match ImageFormat::from_path(path)? {
        ImageFormat::Png => {
            let decoder = PngDecoder::new(reader()?)?;
            ensure!(!decoder.is_apng()?, "Animated PNGs are not supported.");
            Box::new(decoder)
        }
        ImageFormat::WebP => {
            let decoder = WebPDecoder::new(reader()?)?;
            ensure!(
                !decoder.has_animation(),
                "Animated WebP files are not supported."
            );
            Box::new(decoder)
        }
        _ => Box::new(ImageReader::open(path)?.into_decoder()?),
    };
    let (w, h) = decoder.dimensions();
    ensure!(
        (1..=65535).contains(&w)
            && (1..=65535).contains(&h)
            && u64::from(w) * u64::from(h) <= 64_000_000,
        "Photo dimensions exceed 64 megapixels or 65,535 pixels per side."
    );
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image)
}

pub fn preview(path: &Path) -> Result<Preview> {
    let mut image = decode(path)?;
    let (w, h) = image.dimensions();
    if w > 1600 || h > 1200 {
        image = image.resize(1600, 1200, imageops::FilterType::Triangle);
    }
    Ok(Preview {
        image,
        description: format!("{w} × {h} px"),
        pages: 1,
    })
}

fn on_white(image: DynamicImage) -> RgbImage {
    if !image.color().has_alpha() {
        return image.into_rgb8();
    }
    let rgba = image.into_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let blend = |c: u8| {
            let transparency = u16::from(255 - c) * u16::from(a);
            255 - ((transparency + 127) / 255) as u8
        };
        Rgb([blend(r), blend(g), blend(b)])
    })
}

fn jpeg(image: &RgbImage, quality: u8) -> Result<Vec<u8>> {
    let mut encoded = Vec::new();
    JpegEncoder::new_with_quality(&mut encoded, quality).encode_image(image)?;
    Ok(encoded)
}

pub fn compress(work: &Work<'_>) -> Result<Candidate> {
    work.step("Decoding photo and applying orientation")?;
    let image = decode(work.input).context("Cannot decode photo")?;
    let target = work.options.target;
    if work.bytes <= target {
        return work.copy_original();
    }
    if ImageFormat::from_path(work.input)? != ImageFormat::Jpeg {
        work.step("Trying a lossless PNG first")?;
        let mut file = work.staging("png")?;
        image.write_with_encoder(PngEncoder::new_with_quality(
            &mut file,
            CompressionType::Best,
            FilterType::Adaptive,
        ))?;
        if file.as_file().metadata()?.len() <= target {
            return Ok(Candidate {
                file: file.into_temp_path(),
                details: format!("Lossless PNG • {} × {} px", image.width(), image.height()),
            });
        }
    }
    let source = on_white(image);
    let longest = source.width().max(source.height());
    let mut side = longest;
    let minimum = longest.min(32);
    loop {
        let reduced;
        let frame = if side == longest {
            &source
        } else {
            work.step(format!("Resizing from the original • {side} px long edge"))?;
            let scale = |n: u32| ((n * side + longest / 2) / longest).max(1);
            reduced = imageops::resize(
                &source,
                scale(source.width()),
                scale(source.height()),
                imageops::FilterType::Lanczos3,
            );
            &reduced
        };
        let (w, h) = frame.dimensions();
        let probe = |quality| {
            work.step(format!("JPEG • {w} × {h} px • quality {quality}"))?;
            jpeg(frame, quality)
        };
        let initial = probe(60)?;
        let size = initial.len() as u64;
        if size > target && side > minimum {
            // Aim for a moderate quality floor rather than preserving pixels at any cost.
            let ratio = (0.94 * (target as f64 / size as f64).sqrt()).clamp(0.25, 0.9);
            side = ((f64::from(side) * ratio) as u32).max(minimum);
            continue;
        }
        let (low, high) = if size <= target { (61, 100) } else { (1, 59) };
        let best = highest(low, high, |q| {
            let encoded = probe(q as u8)?;
            Ok((encoded.len() as u64 <= target).then_some(encoded))
        })?;
        let Some((quality, encoded)) = best.or_else(|| (size <= target).then_some((60, initial)))
        else {
            bail!(
                "Cannot fit this photo in {target} bytes, even at {w} × {h} px. Increase the limit."
            );
        };
        let mut file = work.staging("jpg")?;
        file.write_all(&encoded)?;
        return Ok(Candidate {
            file: file.into_temp_path(),
            details: format!("JPEG • {w} × {h} px • quality {quality}/100"),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Options, export, workspace};
    use std::{fs, sync::atomic::AtomicBool};

    fn noise() -> RgbImage {
        let mut state = 519u32;
        RgbImage::from_fn(160, 120, |_, _| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            Rgb([(state >> 8) as u8, (state >> 16) as u8, (state >> 24) as u8])
        })
    }

    fn run(path: &Path, target: u64) -> Result<crate::Export> {
        export(
            path,
            &Options {
                target,
                folder: None,
                flatten_pdf: false,
            },
            &AtomicBool::new(false),
            |_| {},
        )
    }

    #[test]
    fn fits_real_jpegs_and_reduces_resolution_when_needed() -> Result<()> {
        let dir = workspace();
        let input = dir.path().join("photo.bmp");
        let image = noise();
        image.save(&input)?;
        let exact = jpeg(&image, 75)?;
        let output = run(&input, exact.len() as u64)?;
        assert_eq!(output.after, fs::metadata(&output.path)?.len());
        assert_eq!(fs::read(output.path)?, exact);
        let small = run(&input, 2_000)?;
        assert!(small.after <= 2_000);
        let (w, h) = image::open(small.path)?.dimensions();
        assert!(w < 160 && w.abs_diff(h * 4 / 3) <= 1);
        Ok(())
    }

    #[test]
    fn exact_copies_respect_collisions_and_original_bytes() -> Result<()> {
        let dir = workspace();
        let input = dir.path().join("Café 旅.png");
        noise().save(&input)?;
        let original = fs::read(&input)?;
        let occupied = dir.path().join("Café 旅 - Fit.png");
        fs::write(&occupied, b"existing")?;
        let copy = run(&input, original.len() as u64)?;
        assert_eq!(fs::read(copy.path)?, original);
        assert_eq!(fs::read(&input)?, original);
        assert_eq!(fs::read(occupied)?, b"existing");
        Ok(())
    }

    #[test]
    fn impossible_and_invalid_inputs_leave_no_files() -> Result<()> {
        let dir = workspace();
        let input = dir.path().join("photo.png");
        noise().save(&input)?;
        assert!(run(&input, 1).is_err());
        fs::write(&input, b"not an image")?;
        assert!(run(&input, 5000).is_err());
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn cancellation_before_publication_discards_the_staged_copy() -> Result<()> {
        let dir = workspace();
        let input = dir.path().join("photo.png");
        noise().save(&input)?;
        let options = Options {
            target: 100_000,
            folder: None,
            flatten_pdf: false,
        };
        let stop = AtomicBool::new(false);
        let result = export(&input, &options, &stop, |_| {
            if fs::read_dir(dir.path()).unwrap().count() > 1 {
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
        assert!(result.is_err());
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        assert!(input.exists());
        Ok(())
    }
}
