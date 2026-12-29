use crate::{
    engine::{Candidate, Preview, Work, highest},
    native,
};
use anyhow::{Context, Result, bail, ensure};
use lopdf::{Document, Object, Stream, dictionary};
use std::{
    fs,
    io::{BufWriter, Write},
    path::Path,
};
use windows::{
    Data::Pdf::{PdfDocument, PdfPageRenderOptions},
    Graphics::Imaging::BitmapEncoder,
    Storage::Streams::InMemoryRandomAccessStream,
    UI::Color,
};

fn open(path: &Path) -> Result<PdfDocument> {
    let pdf = PdfDocument::LoadFromFileAsync(&native::storage_file(path)?)?
        .get()
        .context("Cannot read PDF. Check the document and remove password protection first")?;
    ensure!(
        !pdf.IsPasswordProtected()?,
        "Password-protected PDFs are not supported."
    );
    ensure!(pdf.PageCount()? > 0, "This PDF contains no pages.");
    Ok(pdf)
}

struct Page {
    points: (f32, f32),
    pixels: (u32, u32),
    bytes: Vec<u8>,
}

fn render(pdf: &PdfDocument, index: u32, dpi: u32, preview: bool) -> Result<Page> {
    let page = pdf.GetPage(index)?;
    let size = page.Size()?;
    let (w, h) = (size.Width, size.Height);
    ensure!(
        w.is_finite() && h.is_finite() && w > 0. && h > 0.,
        "Invalid size on PDF page {}.",
        index + 1
    );
    // Windows uses 96 device-independent pixels per inch. PDF units are 72 per inch.
    let edge = if preview { 1600. } else { 4096. };
    let scale = (dpi as f32 / 96.).min(edge / w.max(h));
    let width = (w * scale).round().max(1.) as u32;
    let height = (h * scale).round().max(1.) as u32;
    let settings = PdfPageRenderOptions::new()?;
    settings.SetDestinationWidth(width)?;
    settings.SetDestinationHeight(height)?;
    settings.SetIsIgnoringHighContrast(true)?;
    settings.SetBackgroundColor(Color {
        A: 255,
        R: 255,
        G: 255,
        B: 255,
    })?;
    settings.SetBitmapEncoderId(if preview {
        BitmapEncoder::PngEncoderId()?
    } else {
        BitmapEncoder::JpegEncoderId()?
    })?;
    let stream = InMemoryRandomAccessStream::new()?;
    page.RenderWithOptionsToStreamAsync(&stream, &settings)?
        .get()?;
    page.Close()?;
    Ok(Page {
        points: (w * 0.75, h * 0.75),
        pixels: (width, height),
        bytes: native::stream_bytes(stream.GetInputStreamAt(0)?, stream.Size()?)?,
    })
}

pub fn preview(path: &Path, sample: u32) -> Result<Preview> {
    let pdf = open(path)?;
    let pages = pdf.PageCount()?;
    let page = sample.clamp(1, pages);
    let shot = render(&pdf, page - 1, 144, true)?;
    Ok(Preview {
        image: image::load_from_memory(&shot.bytes)?,
        description: format!("Page {page} of {pages}"),
        pages,
    })
}

fn write(work: &Work<'_>, doc: &mut Document, details: String) -> Result<Option<Candidate>> {
    let mut file = work.staging("pdf")?;
    {
        let mut writer = BufWriter::new(&mut file);
        doc.save_to(&mut writer)?;
        writer.flush()?;
    }
    let file = file.into_temp_path();
    Ok((fs::metadata(&file)?.len() <= work.options.target).then_some(Candidate { file, details }))
}

fn repack(work: &Work<'_>, pages: u32) -> Result<Option<Candidate>> {
    if work.bytes > 128 * 1024 * 1024 {
        return Ok(None);
    }
    let Ok(mut doc) = Document::load(work.input) else {
        return Ok(None);
    };
    ensure!(!doc.is_encrypted(), "Encrypted PDFs are not supported.");
    if doc.get_pages().len() != pages as usize {
        return Ok(None);
    }
    doc.prune_objects();
    doc.compress();
    write(
        work,
        &mut doc,
        format!("PDF • {pages} pages • original text and graphics retained"),
    )
}

fn flatten(work: &Work<'_>, pdf: &PdfDocument, dpi: u32) -> Result<Option<Candidate>> {
    let count = pdf.PageCount()?;
    let mut doc = Document::with_version("1.5");
    let parent = doc.new_object_id();
    let mut pages = Vec::<Object>::new();
    let mut images = 0;
    for i in 0..count {
        work.step(format!(
            "Rendering PDF • up to {dpi} dpi • page {} of {count}",
            i + 1
        ))?;
        let page = render(pdf, i, dpi, false)
            .with_context(|| format!("Cannot render PDF page {}", i + 1))?;
        images += page.bytes.len() as u64;
        if images > work.options.target.min(256 * 1024 * 1024) {
            return Ok(None);
        }
        let (w, h) = page.points;
        let (width, height) = page.pixels;
        ensure!(
            page.bytes.starts_with(&[0xff, 0xd8]),
            "Windows did not return a JPEG page."
        );
        let image = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image",
                "Width" => width, "Height" => height,
                "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
                "Filter" => "DCTDecode",
            },
            page.bytes,
        ));
        let commands = format!("q {w:.4} 0 0 {h:.4} 0 0 cm /Photo Do Q");
        let content = doc.add_object(Stream::new(dictionary! {}, commands.into_bytes()));
        let id = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => parent,
            "MediaBox" => vec![0.into(), 0.into(), w.into(), h.into()],
            "Resources" => dictionary! { "XObject" => dictionary! { "Photo" => image } },
            "Contents" => content,
        });
        pages.push(id.into());
    }
    doc.set_object(
        parent,
        dictionary! {
            "Type" => "Pages", "Kids" => pages, "Count" => count,
        },
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => parent });
    doc.trailer.set("Root", root);
    write(
        work,
        &mut doc,
        format!("PDF • {count} image pages • up to {dpi} dpi • text and links flattened"),
    )
}

pub fn compress(work: &Work<'_>) -> Result<Candidate> {
    let pdf = open(work.input)?;
    if work.bytes <= work.options.target {
        return work.copy_original();
    }
    let count = pdf.PageCount()?;
    work.step("Repacking PDF streams without rasterizing text")?;
    if let Some(candidate) = repack(work, count)?
        && open(&candidate.file)
            .and_then(|doc| Ok(doc.PageCount()?))
            .ok()
            == Some(count)
    {
        return Ok(candidate);
    }
    ensure!(
        work.options.flatten_pdf,
        "Could not meet this PDF limit with original text. Raise it or allow image pages."
    );
    let best = if let Some(candidate) = flatten(work, &pdf, 240)? {
        candidate
    } else if let Some((_, candidate)) = highest(12, 239, |dpi| flatten(work, &pdf, dpi))? {
        candidate
    } else {
        bail!(
            "Cannot fit all {count} PDF pages in {} bytes. Increase the limit.",
            work.options.target
        );
    };
    ensure!(
        open(&best.file)?.PageCount()? == count,
        "PDF page count changed; no copy saved."
    );
    Ok(best)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Options, export, workspace};
    use image::GenericImageView;
    use std::sync::atomic::AtomicBool;

    fn source(path: &Path, textured: bool) -> Result<()> {
        let mut doc = Document::with_version("1.5");
        let parent = doc.new_object_id();
        let font = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        });
        let mut pages = Vec::<Object>::new();
        for color in ["1 0 0", "0 0 1"] {
            let mut data = format!(
                "{color} rg 0 0 300 180 re f 0 0 0 rg BT /F 14 Tf 20 20 Td (Read me) Tj ET\n%"
            )
            .into_bytes();
            let mut state = 101u32;
            for _ in 0..40_000 {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                data.push(if textured {
                    b'!' + (state >> 26) as u8
                } else {
                    b' '
                });
            }
            data.push(b'\n');
            let content = doc.add_object(Stream::new(dictionary! {}, data));
            let page = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => parent, "Contents" => content,
                "MediaBox" => vec![0.into(), 0.into(), 300.into(), 180.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "F" => font } },
            });
            pages.push(page.into());
        }
        doc.set_object(
            parent,
            dictionary! {"Type" => "Pages", "Kids" => pages, "Count" => 2},
        );
        let root = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => parent});
        doc.trailer.set("Root", root);
        doc.save(path)?;
        Ok(())
    }

    #[test]
    fn compresses_real_pdf_streams_before_flattening() -> Result<()> {
        let dir = workspace();
        let path = dir.path().join("form.pdf");
        source(&path, false)?;
        let options = Options {
            target: 4000,
            flatten_pdf: false,
            folder: None,
        };
        let out = export(&path, &options, &AtomicBool::new(false), |_| {})?;
        assert!(fs::metadata(&out.path)?.len() <= options.target);
        let doc = Document::load(&out.path)?;
        assert_eq!(doc.get_pages().len(), 2);
        assert!(doc.extract_text(&[1])?.contains("Read me"));
        Ok(())
    }

    #[test]
    fn rebuilds_each_page_in_order_and_rejects_too_small_targets() -> Result<()> {
        let dir = workspace();
        let path = dir.path().join("illustrations.pdf");
        source(&path, true)?;
        let mut options = Options {
            target: 8000,
            flatten_pdf: false,
            folder: None,
        };
        let run = |opts: &Options| export(&path, opts, &AtomicBool::new(false), |_| {});
        assert!(run(&options).is_err());
        options.flatten_pdf = true;
        let out = run(&options)?;
        assert!(fs::metadata(&out.path)?.len() <= options.target);
        for (page, channel) in [(1, 0), (2, 2)] {
            let shot = crate::preview(&out.path, page)?;
            assert_eq!(shot.pages, 2);
            let pixel = shot.image.get_pixel(100, 100);
            assert!(
                pixel[channel] > 220 && pixel[1] < 20,
                "page {page}: {pixel:?}"
            );
        }
        options.target = 50;
        assert!(run(&options).is_err());
        assert_eq!(fs::read_dir(dir.path())?.count(), 2);
        Ok(())
    }
}
