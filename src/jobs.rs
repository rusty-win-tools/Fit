use crate::handoff;
use anyhow::{Context as _, Result};
use fit::{Export, Kind, Options};
use pulse_ui::{
    self as p,
    egui::{ColorImage, Context, TextureHandle, TextureOptions},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub struct Entry {
    pub path: PathBuf,
    pub kind: Option<Kind>,
    pub before: u64,
    pub saved: Option<Export>,
    pub error: Option<String>,
}

impl Entry {
    fn inspect(path: PathBuf) -> Self {
        let path = std::path::absolute(&path).unwrap_or(path);
        let (kind, before, error) = match fit::inspect(&path) {
            Ok((kind, bytes)) => (Some(kind), bytes, None),
            Err(e) => (None, 0, Some(format!("{e:#}"))),
        };
        Self {
            path,
            kind,
            before,
            saved: None,
            error,
        }
    }

    pub fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy()
            .into_owned()
    }
}

pub struct Shot {
    pub texture: TextureHandle,
    pub description: String,
    pub pages: u32,
}

pub type View = Result<Shot, String>;

fn view(ctx: &Context, path: &Path, sample: u32) -> View {
    let frame = fit::preview(path, sample).map_err(|e| format!("{e:#}"))?;
    let rgba = frame.image.into_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let data = ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    Ok(Shot {
        texture: ctx.load_texture("comparison", data, TextureOptions::LINEAR),
        description: frame.description,
        pages: frame.pages,
    })
}

pub struct Comparison {
    pub index: usize,
    pub sample: u32,
    pub original: View,
    pub fitted: Option<View>,
}

pub enum Request {
    Add(Vec<PathBuf>),
    Fit(Vec<(usize, PathBuf)>, Options),
    Compare {
        index: usize,
        sample: u32,
        input: PathBuf,
        output: Option<PathBuf>,
    },
    Reveal(PathBuf),
    LocateRelay,
    Relay {
        exe: PathBuf,
        copies: Vec<(PathBuf, u64)>,
    },
}

pub enum Event {
    Added(Vec<Entry>),
    Saved(usize, Result<Export, String>),
    Compared(Comparison),
    Suggested(Option<PathBuf>),
    Done(Result<String>),
}

pub struct Status {
    pub index: Option<usize>,
    pub text: String,
    pub fraction: f32,
}

pub struct Job {
    pub status: Status,
    pub batch: bool,
    pub cancel: Arc<AtomicBool>,
    updates: Arc<p::Latest<Status>>,
    results: mpsc::Receiver<Event>,
    handle: Option<JoinHandle<Result<String>>>,
}

impl Job {
    pub fn start(ctx: &Context, request: Request) -> Result<Self> {
        let text = match request {
            Request::Add(_) => "Reading file sizes",
            Request::Fit(_, _) => "Starting queue",
            Request::Compare { .. } => "Preparing comparison",
            Request::LocateRelay => "Looking for Rusty Relay",
            Request::Relay { .. } => "Checking copies for Relay",
            Request::Reveal(_) => "Opening folder",
        };
        let batch = matches!(request, Request::Fit(_, _));
        let (send, results) = mpsc::channel();
        let updates = p::Latest::new(ctx);
        let progress = updates.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let ctx = ctx.clone();
        let handle = thread::Builder::new()
            .name("Fit worker".into())
            .spawn(move || {
                let result = request.run(&ctx, &stop, &progress, &send);
                ctx.request_repaint();
                result
            })?;
        Ok(Self {
            status: Status {
                index: None,
                text: text.into(),
                fraction: 0.,
            },
            batch,
            cancel,
            updates,
            results,
            handle: Some(handle),
        })
    }

    pub fn poll(&mut self, ctx: &Context) -> Vec<Event> {
        if let Some(status) = self.updates.take() {
            self.status = status;
        }
        let done = self.handle.as_ref().is_some_and(JoinHandle::is_finished);
        let mut events: Vec<_> = self.results.try_iter().collect();
        if done {
            let result = self.handle.take().unwrap().join().unwrap_or_else(|_| {
                Err(anyhow::anyhow!("The file processor stopped unexpectedly."))
            });
            events.push(Event::Done(result));
        } else {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        events
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Request {
    fn run(
        self,
        ctx: &Context,
        cancel: &AtomicBool,
        status: &p::Latest<Status>,
        send: &mpsc::Sender<Event>,
    ) -> Result<String> {
        match self {
            Self::Add(paths) => {
                let entries = paths
                    .into_iter()
                    .take_while(|_| !cancel.load(Ordering::Relaxed))
                    .map(Entry::inspect)
                    .collect();
                let _ = send.send(Event::Added(entries));
            }

            Self::Fit(items, options) => {
                let total = items.len();
                let (mut saved, mut failed) = (0, 0);
                for (position, (index, path)) in items.into_iter().enumerate() {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let result = fit::export(&path, &options, cancel, |message| {
                        status.post(Status {
                            index: Some(index),
                            text: format!(
                                "{} / {total}   •   {message}   •   {name}",
                                position + 1
                            ),
                            fraction: position as f32 / total as f32,
                        });
                    })
                    .map_err(|e| format!("{e:#}"));
                    if result.is_ok() {
                        saved += 1;
                    } else if cancel.load(Ordering::Relaxed) {
                        break;
                    } else {
                        failed += 1;
                    }
                    let _ = send.send(Event::Saved(index, result));
                    ctx.request_repaint();
                }
                let prefix = if cancel.load(Ordering::Relaxed) {
                    "Stopped. "
                } else {
                    ""
                };
                return Ok(format!(
                    "{prefix}{saved} saved • {failed} failed. Originals are unchanged."
                ));
            }
            Self::Compare {
                index,
                sample,
                input,
                output,
            } => {
                let original = view(ctx, &input, sample);
                let fitted = output.map(|path| view(ctx, &path, sample));
                let _ = send.send(Event::Compared(Comparison {
                    index,
                    sample,
                    original,
                    fitted,
                }));
            }
            Self::Reveal(path) => {
                p::native::reveal(&path).context("Cannot show the file in Explorer")?
            }
            Self::LocateRelay => {
                let suggested = handoff::suggest(
                    std::env::var_os("LOCALAPPDATA")
                        .map(PathBuf::from)
                        .as_deref(),
                    std::env::current_exe().ok().as_deref(),
                );
                let _ = send.send(Event::Suggested(suggested));
            }
            Self::Relay { exe, copies } => {
                handoff::command(&exe, &copies)?
                    .spawn()
                    .context("Cannot start Relay")?;
                return Ok("Opened Relay. Review the file list before sending.".into());
            }
        }
        Ok(String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn batch_continues_after_decode_failure_and_uses_the_selected_destination() -> Result<()> {
        let root = tempfile::Builder::new()
            .prefix("fit-test-")
            .tempdir_in(".")?;
        let destination = root.path().join("copies");
        fs::create_dir(&destination)?;
        let good = root.path().join("photo.bmp");
        let bad = root.path().join("invalid.jpg");
        image::RgbImage::new(200, 120).save(&good)?;
        fs::write(&bad, b"not a JPEG")?;
        let options = Options {
            target: 800,
            folder: Some(destination.clone()),
            flatten_pdf: false,
        };
        let ctx = Context::default();
        let (send, events) = mpsc::channel();
        let request = Request::Fit(vec![(2, bad), (7, good.clone())], options);
        request.run(&ctx, &AtomicBool::new(false), &p::Latest::new(&ctx), &send)?;
        assert!(matches!(events.try_recv()?, Event::Saved(2, Err(_))));
        let Event::Saved(7, Ok(copy)) = events.try_recv()? else {
            panic!("Missing batch output")
        };
        assert_eq!(copy.path.parent(), Some(destination.as_path()));
        assert!(copy.after <= 800);
        assert_eq!(image::open(&good)?, image::open(&copy.path)?);
        assert_eq!(fs::read_dir(&destination)?.count(), 1);
        Ok(())
    }
}
