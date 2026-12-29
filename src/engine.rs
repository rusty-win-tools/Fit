use crate::{native, pdf, photo, video};
use anyhow::{Context, Result, bail, ensure};
use image::DynamicImage;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use tempfile::{NamedTempFile, TempPath};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Photo,
    Pdf,
    Video,
}

impl Kind {
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Photo => &["jpg", "jpeg", "png", "bmp", "webp"],
            Self::Pdf => &["pdf"],
            Self::Video => &["mp4", "mov", "m4v", "avi", "wmv", "mkv", "webm"],
        }
    }

    pub fn from_path(path: &Path) -> Result<Self> {
        let ext = path.extension().unwrap_or_default().to_string_lossy();
        [Self::Photo, Self::Pdf, Self::Video]
            .into_iter()
            .find(|kind| {
                kind.extensions()
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(&ext))
            })
            .context("Unsupported file. Choose a photo, PDF or video.")
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub target: u64,
    pub folder: Option<PathBuf>,
    pub flatten_pdf: bool,
}

#[derive(Debug)]
pub struct Export {
    pub path: PathBuf,
    pub before: u64,
    pub after: u64,
    pub target: u64,
    pub details: String,
}

pub struct Preview {
    pub image: DynamicImage,
    pub description: String,
    pub pages: u32,
}

pub fn inspect(path: &Path) -> Result<(Kind, u64)> {
    let meta = fs::metadata(path).context("Cannot read file information")?;
    ensure!(meta.is_file(), "Choose a file, not a folder.");
    ensure!(meta.len() > 0, "This file is empty.");
    Ok((Kind::from_path(path)?, meta.len()))
}

pub fn preview(path: &Path, sample: u32) -> Result<Preview> {
    match Kind::from_path(path)? {
        Kind::Photo => photo::preview(path),
        Kind::Pdf => native::with_runtime(|| pdf::preview(path, sample)),
        Kind::Video => native::with_runtime(|| video::preview(path, sample)),
    }
}

pub(crate) struct Work<'a> {
    pub input: &'a Path,
    pub bytes: u64,
    pub options: &'a Options,
    pub cancel: &'a AtomicBool,
    folder: &'a Path,
    progress: &'a dyn Fn(&str),
}

pub(crate) struct Candidate {
    pub file: TempPath,
    pub details: String,
}

impl Work<'_> {
    pub fn step(&self, message: impl AsRef<str>) -> Result<()> {
        ensure!(!self.cancel.load(Ordering::Relaxed), "Cancelled.");
        (self.progress)(message.as_ref());
        Ok(())
    }

    pub fn staging(&self, ext: &str) -> Result<NamedTempFile> {
        tempfile::Builder::new()
            .prefix(".fit-")
            .suffix(&format!(".{ext}"))
            .tempfile_in(self.folder)
            .with_context(|| format!("Cannot write to {}", self.folder.display()))
    }

    pub fn copy_original(&self) -> Result<Candidate> {
        self.step("Already fits • copying without changes")?;
        let mut source = File::open(self.input)?;
        let mut file =
            self.staging(&self.input.extension().unwrap_or_default().to_string_lossy())?;
        let mut buffer = vec![0; 1024 * 1024];
        loop {
            ensure!(!self.cancel.load(Ordering::Relaxed), "Cancelled.");
            let n = source.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            file.write_all(&buffer[..n])?;
        }
        ensure!(
            file.as_file().metadata()?.len() == self.bytes,
            "Incomplete copy."
        );
        Ok(Candidate {
            file: file.into_temp_path(),
            details: "Already within the limit • unchanged copy".into(),
        })
    }

    fn save(&self, candidate: Candidate) -> Result<Export> {
        self.step("Verifying file size")?;
        let Candidate { mut file, details } = candidate;
        let measured = fs::metadata(&file)?.len();
        ensure!(measured > 0, "Encoder produced an empty file.");
        ensure!(
            measured <= self.options.target,
            "No file saved: {measured} bytes exceeds the limit of {} bytes.",
            self.options.target
        );
        let stem = self.input.file_stem().context("Missing file name")?;
        let extension = file
            .extension()
            .context("Missing output extension")?
            .to_owned();
        for number in 1..=10_000 {
            ensure!(!self.cancel.load(Ordering::Relaxed), "Cancelled.");
            let mut name = stem.to_owned();
            name.push(" - Fit");
            if number > 1 {
                name.push(format!(" ({number})"));
            }
            name.push(".");
            name.push(&extension);
            let path = self.folder.join(name);
            match file.persist_noclobber(&path) {
                Ok(()) => {
                    return Ok(Export {
                        path,
                        before: self.bytes,
                        after: measured,
                        target: self.options.target,
                        details,
                    });
                }
                Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => file = err.path,
                Err(err) => return Err(err.error).context("Cannot save the fitted copy"),
            }
        }
        bail!("Too many files with this name. Choose another destination.")
    }
}

pub fn export(
    source: &Path,
    options: &Options,
    cancel: &AtomicBool,
    progress: impl Fn(&str),
) -> Result<Export> {
    ensure!(options.target > 0, "Choose a positive limit.");
    let input = std::path::absolute(source)?;
    // FILE_SHARE_READ keeps the source stable throughout validation, encoding and publication.
    let _source = File::options()
        .read(true)
        .share_mode(1)
        .open(&input)
        .context("Cannot open the original for reading")?;
    let (kind, bytes) = inspect(&input)?;
    let folder = options
        .folder
        .as_deref()
        .or_else(|| input.parent())
        .context("No destination folder")?;
    let work = Work {
        input: &input,
        bytes,
        options,
        cancel,
        folder,
        progress: &progress,
    };
    work.step("Checking the original")?;
    let candidate = match kind {
        Kind::Photo => photo::compress(&work),
        Kind::Pdf => native::with_runtime(|| pdf::compress(&work)),
        Kind::Video => native::with_runtime(|| video::compress(&work)),
    }?;
    work.save(candidate)
}

pub(crate) fn highest<T>(
    mut low: u32,
    mut high: u32,
    mut attempt: impl FnMut(u32) -> Result<Option<T>>,
) -> Result<Option<(u32, T)>> {
    let mut best = None;
    while low <= high {
        let level = low + (high - low) / 2;
        if let Some(candidate) = attempt(level)? {
            best = Some((level, candidate));
            low = level + 1;
        } else {
            high = level - 1;
        }
    }
    Ok(best)
}
