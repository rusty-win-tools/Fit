use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use fit::{Export, Kind, Options, limit::Unit};
use image::{
    ImageEncoder,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

#[path = "files.rs"]
mod files;

const LIMIT: usize = 128;

#[derive(Deserialize)]
struct Settings {
    amount: String,
    unit: usize,
    folder: Option<PathBuf>,
    flatten: bool,
    only: Option<usize>,
}

fn parse(amount: &str, unit: usize) -> Result<u64> {
    let unit = [Unit::Bytes, Unit::KiB, Unit::MB]
        .get(unit)
        .copied()
        .context("Select bytes, KiB or MB.")?;
    unit.parse(amount).map_err(anyhow::Error::msg)
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Add {
        paths: Vec<PathBuf>,
    },
    Remove {
        index: usize,
    },
    Clear,
    Destination {
        path: PathBuf,
    },
    LocateRelay,
    PrepareRelay {
        executable: PathBuf,
        indices: Vec<usize>,
    },
    Limit {
        amount: String,
        unit: usize,
    },
    Plan {
        settings: Settings,
    },
    Start {
        settings: Settings,
    },
    Preview {
        index: usize,
        sample: u32,
        saved: bool,
    },
    Poll,
    Cancel,
}

struct Row {
    path: PathBuf,
    kind: Kind,
    stamp: files::Stamp,
    copy: Option<Export>,
    digest: Option<blake3::Hash>,
    error: Option<String>,
}

impl Row {
    fn read(path: PathBuf) -> Result<Self> {
        let (kind, stamp) =
            files::source(&path).with_context(|| format!("Cannot add {}", path.display()))?;
        Ok(Self {
            path,
            kind,
            stamp,
            error: None,
            copy: None,
            digest: None,
        })
    }

    fn pending(&self, options: &Options) -> bool {
        self.error.is_some()
            || self.copy.as_ref().is_none_or(|saved| {
                saved.target != options.target
                    || saved.path.parent()
                        != options.folder.as_deref().or_else(|| self.path.parent())
            })
    }
}

#[derive(Default)]
struct Import {
    pending: VecDeque<Row>,
    checked: Vec<Row>,
}

type Outcome = (usize, Result<(Export, Option<blake3::Hash>), String>);

struct Stage {
    text: String,
    fraction: f32,
    index: Option<usize>,
    completed: Vec<(usize, Option<u64>)>,
}

struct Batch {
    stop: Arc<AtomicBool>,
    stage: Arc<Mutex<Stage>>,
    task: JoinHandle<Vec<Outcome>>,
}

impl Batch {
    fn new(jobs: Vec<(usize, PathBuf, files::Stamp)>, options: Options) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stage = Arc::new(Mutex::new(Stage {
            text: "Preparing…".into(),
            fraction: 0.,
            index: None,
            completed: Vec::new(),
        }));
        let cancel = stop.clone();
        let progress = stage.clone();
        let task = thread::Builder::new()
            .name("Fit exports".into())
            .spawn(move || {
                let total = jobs.len();
                let mut results = Vec::with_capacity(total);
                for (index, path, stamp) in jobs {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let number = results.len() + 1;
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let post = |text: &str| {
                        if let Ok(mut status) = progress.lock() {
                            status.text = format!("{number} of {total} · {name} · {text}");
                            status.index = Some(index);
                            status.fraction = (number - 1) as f32 / total as f32;
                        }
                    };
                    let result = files::lock_source(&path, stamp)
                        .and_then(|_source| {
                            if let Some(folder) = &options.folder {
                                files::folder(folder)?;
                            }
                            let copy = fit::export(&path, &options, &cancel, post)?;
                            post("Checking the saved copy");
                            let digest = files::fingerprint(&copy).ok();
                            Ok((copy, digest))
                        })
                        .map_err(|e| format!("{e:#}"));
                    if result.is_err() && cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Ok(mut status) = progress.lock() {
                        status
                            .completed
                            .push((index, result.as_ref().ok().map(|(copy, _)| copy.after)));
                        status.index = None;
                        status.fraction = number as f32 / total as f32;
                    }
                    results.push((index, result));
                }
                results
            })?;
        Ok(Self { stop, stage, task })
    }
}

#[derive(Default)]
pub struct Engine {
    rows: Vec<Row>,
    batch: Option<Batch>,
    import: Option<Import>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some(batch) = self.batch.take() {
            batch.stop.store(true, Ordering::Relaxed);
            let _ = batch.task.join();
        }
    }
}

fn view(path: &Path, sample: u32) -> Result<Value> {
    let shot = fit::preview(path, sample)?;
    let image = shot.image.into_rgba8();
    let mut bytes = Vec::new();
    PngEncoder::new_with_quality(&mut bytes, CompressionType::Fast, FilterType::Adaptive)
        .write_image(
            &image,
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgba8,
        )?;
    Ok(json!({"image":STANDARD.encode(bytes),"description":shot.description,"pages":shot.pages}))
}

impl Engine {
    fn table(&self, summary: &str, failed: usize) -> Value {
        let rows: Vec<_> = self
            .rows
            .iter()
            .map(|row| {
                let copy = row.copy.as_ref();
                json!({
                    "name": row.path.file_name().unwrap_or_default().to_string_lossy(),
                    "path": row.path, "kind": format!("{:?}", row.kind),
                    "before":row.stamp.bytes, "error":row.error,
                    "after": copy.map(|c| c.after), "target":copy.map(|c| c.target),
                    "output":copy.map(|c| &c.path), "details":copy.map(|c| &c.details)
                })
            })
            .collect();
        json!({"rows":rows,"running":false,"summary":summary,"failed":failed})
    }

    fn plan(&self, settings: Settings) -> Result<(Options, Vec<usize>)> {
        let target = parse(&settings.amount, settings.unit)?;
        if let Some(folder) = &settings.folder {
            files::folder(folder)?;
        }
        let options = Options {
            target,
            folder: settings.folder,
            flatten_pdf: settings.flatten,
        };
        let ids: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(id, row)| match settings.only {
                Some(selected) => *id == selected,
                None => row.pending(&options),
            })
            .map(|(id, _)| id)
            .collect();
        ensure!(
            !ids.is_empty(),
            "No pending files. Choose Fit selected, change the limit, or add supported files."
        );
        Ok((options, ids))
    }

    fn finish(&mut self) -> Result<Value> {
        let batch = self.batch.take().context("No active batch")?;
        let results = batch
            .task
            .join()
            .map_err(|_| anyhow!("File processing stopped unexpectedly."))?;
        let (mut written, mut failed) = (0, 0);
        for (index, result) in results {
            let row = &mut self.rows[index];
            match result {
                Ok((copy, digest)) => {
                    row.copy = Some(copy);
                    row.digest = digest;
                    row.error = None;
                    written += 1;
                }
                Err(error) => {
                    row.error = Some(error);
                    failed += 1;
                }
            }
        }
        let prefix = if batch.stop.load(Ordering::Relaxed) {
            "Stopped · "
        } else {
            ""
        };
        Ok(self.table(
            &format!("{prefix}{written} saved · {failed} failed. Originals unchanged."),
            failed,
        ))
    }

    fn add(&mut self, paths: Vec<PathBuf>) -> Result<Value> {
        ensure!((1..=LIMIT).contains(&paths.len()), "Choose 1–128 files.");
        let mut import = Import::default();
        for path in paths {
            let row = Row::read(path)?;
            if !self.rows.iter().chain(&import.pending).any(|old| {
                old.path
                    .as_os_str()
                    .eq_ignore_ascii_case(row.path.as_os_str())
            }) {
                import.pending.push_back(row);
            }
        }
        ensure!(
            self.rows.len() + import.pending.len() <= LIMIT,
            "This would exceed 128 files. Remove some rows first."
        );
        self.check_next(import)
    }

    fn check_next(&mut self, mut import: Import) -> Result<Value> {
        // Decode a page or frame with the same codec used in Compare, before changing the queue.
        if let Some(row) = import.pending.pop_front() {
            let _source = files::lock_source(&row.path, row.stamp)?;
            fit::preview(&row.path, 1).with_context(|| {
                format!("Cannot decode {}. Queue unchanged", row.path.display())
            })?;
            import.checked.push(row);
        }
        let count = import.checked.len();
        if !import.pending.is_empty() {
            let total = count + import.pending.len();
            self.import = Some(import);
            return Ok(
                json!({"running":true,"summary":format!("Checked {count} of {total} files…"),
                "fraction":count as f32 / total as f32}),
            );
        }
        for row in &import.checked {
            ensure!(
                files::source(&row.path)?.1 == row.stamp,
                "Source changed during import. Queue unchanged."
            );
        }
        self.rows.extend(import.checked);
        if count == 0 {
            Ok(self.table("Those files are already in the queue.", 0))
        } else {
            Ok(self.table(
                &format!("{count} files added. Review the queue before saving."),
                0,
            ))
        }
    }

    pub fn handle(&mut self, request: &Value) -> Result<Value> {
        use Request::*;
        let command = serde_json::from_value(request.clone())?;
        if self.import.is_some() {
            ensure!(
                matches!(command, Poll | Cancel),
                "Finish checking the selection first."
            );
            let import = self.import.take().context("No files to check.")?;
            return if matches!(command, Cancel) {
                Ok(self.table("Canceled. Queue unchanged.", 0))
            } else {
                self.check_next(import)
            };
        }
        if let Some(batch) = &self.batch {
            ensure!(
                matches!(command, Poll | Cancel),
                "Wait for the current batch or cancel it."
            );
            if matches!(command, Cancel) {
                batch.stop.store(true, Ordering::Relaxed);
            }
            if batch.task.is_finished() {
                return self.finish();
            }
            let mut status = batch
                .stage
                .lock()
                .map_err(|_| anyhow!("Cannot read progress."))?;
            let completed = std::mem::take(&mut status.completed);
            return Ok(
                json!({"running":true,"summary":status.text,"fraction":status.fraction, "index":status.index, "completed":completed}),
            );
        }
        match command {
            Add { paths } => return self.add(paths),
            Destination { path } => {
                files::folder(&path)?;
                return Ok(json!(true));
            }
            LocateRelay => {
                return Ok(json!({"path":files::suggest_relay(
                    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).as_deref(),
                    std::env::current_exe().ok().as_deref()
                )}));
            }
            PrepareRelay {
                executable,
                indices,
            } => return files::relay_plan(&executable, &indices, &self.rows),
            Remove { index } => {
                ensure!(index < self.rows.len(), "Select a file first.");
                self.rows.remove(index);
            }
            Clear => self.rows.clear(),
            Limit { amount, unit } => return Ok(json!({"target":parse(&amount, unit)?})),
            Plan { settings } => {
                let (options, ids) = self.plan(settings)?;
                let pdf = ids.iter().any(|&i| self.rows[i].kind == Kind::Pdf);
                let video = ids.iter().any(|&i| self.rows[i].kind == Kind::Video);
                return Ok(
                    json!({"count":ids.len(),"target":options.target,"pdf":pdf,"video":video}),
                );
            }
            Start { settings } => {
                let (options, ids) = self.plan(settings)?;
                let paths = ids
                    .into_iter()
                    .map(|id| (id, self.rows[id].path.clone(), self.rows[id].stamp))
                    .collect();
                self.batch = Some(Batch::new(paths, options)?);
                return Ok(json!({"running":true,"summary":"Starting queue…"}));
            }
            Preview {
                index,
                sample,
                saved,
            } => {
                let row = self.rows.get(index).context("Select a file first.")?;
                if saved {
                    let copy = row.copy.as_ref().context("Fit and save this file first.")?;
                    let stamp = files::source(&copy.path)?.1;
                    ensure!(
                        stamp.bytes == copy.after,
                        "Saved copy changed. Fit it again."
                    );
                    let _copy = files::lock_source(&copy.path, stamp)?;
                    return view(&copy.path, sample);
                }
                let _original = files::lock_source(&row.path, row.stamp)?;
                return view(&row.path, sample);
            }
            Poll | Cancel => {}
        }
        Ok(self.table("", 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};
    use std::fs;

    fn fixture() -> Result<(tempfile::TempDir, Engine)> {
        let root = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let path = root.path().join("photo.bmp");
        RgbImage::from_fn(140, 100, |x, y| {
            Rgb([(x * y) as u8, (x * 11) as u8, (y * 5) as u8])
        })
        .save(&path)?;
        let mut engine = Engine::default();
        engine.handle(&json!({"op":"add","paths":[path,path]}))?;
        Ok((root, engine))
    }

    fn settings() -> Value {
        json!({"amount":"2.75","unit":1,"flatten":false,"folder":null,"only":null})
    }

    #[test]
    fn measured_limit_and_selected_retry_do_not_overwrite() -> Result<()> {
        let (dir, mut engine) = fixture()?;
        let mut plan = json!({"op":"plan","settings":settings()});
        assert_eq!(engine.handle(&plan)?["count"], 1);
        plan["op"] = json!("start");
        engine.handle(&plan)?;
        let result = engine.finish()?;
        let row = &result["rows"][0];
        let file = Path::new(row["output"].as_str().unwrap());
        assert!(file.starts_with(dir.path()));
        assert!(fs::metadata(file)?.len() <= 2816);
        assert!(engine.handle(&plan).is_err());
        plan["settings"]["only"] = json!(0);
        engine.handle(&plan)?;
        let second = engine.finish()?;
        assert_ne!(second["rows"][0]["output"], row["output"]);
        assert!(file.exists());
        let preview = engine.handle(&json!({"op":"preview","index":0,"sample":1,"saved":true}))?;
        assert!(
            image::load_from_memory(&STANDARD.decode(preview["image"].as_str().unwrap())?).is_ok()
        );
        Ok(())
    }

    #[test]
    fn bad_or_canceled_selection_preserves_queue_and_changed_source_does_not_abort_batch()
    -> Result<()> {
        let (root, mut engine) = fixture()?;
        let path = root.path().join("broken.png");
        let good = root.path().join("two & more.png");
        RgbImage::new(12, 10).save(&good)?;
        fs::write(&path, b"fixture")?;
        let request = json!({"op":"add","paths":[good,path]});
        assert_eq!(engine.handle(&request)?["running"], true);
        engine.handle(&json!({"op":"cancel"}))?;
        assert_eq!(engine.rows.len(), 1);
        engine.handle(&request)?;
        assert!(engine.handle(&json!({"op":"poll"})).is_err());
        assert_eq!(engine.rows.len(), 1);
        assert!(
            engine
                .handle(&json!({"op":"add","paths":[root.path()]}))
                .is_err()
        );
        assert!(
            engine
                .handle(&json!({"op":"add","paths":["relative.png"]}))
                .is_err()
        );
        engine.handle(&json!({"op":"add","paths":[good]}))?;
        fs::write(&good, b"changed")?;
        engine.handle(&json!({"op":"start","settings":settings()}))?;
        let result = engine.finish()?;
        assert_eq!(result["failed"], 1);
        assert!(result["rows"][0]["output"].is_string());
        assert!(result["rows"][1]["output"].is_null());
        assert_eq!(fs::read_dir(root.path())?.count(), 4);
        assert!(
            engine
                .handle(&json!({"op":"limit","amount":"2.5","unit":0}))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn earlier_checked_source_must_still_exist_before_committing_an_import() -> Result<()> {
        let (root, mut engine) = fixture()?;
        let first = root.path().join("one.png");
        let second = root.path().join("two.png");
        RgbImage::new(3, 4).save(&first)?;
        fs::copy(&first, &second)?;
        let pending = engine.handle(&json!({"op":"add","paths":[first,second]}))?;
        assert_eq!(pending["running"], true);
        fs::remove_file(first)?;
        assert!(engine.handle(&json!({"op":"poll"})).is_err());
        assert_eq!(engine.rows.len(), 1);
        assert!(engine.rows[0].copy.is_none());
        Ok(())
    }

    #[test]
    fn reviewed_relay_arguments_exclude_originals_and_detect_same_size_replacements() -> Result<()>
    {
        let (root, mut engine) = fixture()?;
        let second = root.path().join("second & copy.png");
        RgbImage::new(12, 10).save(&second)?;
        engine.handle(&json!({"op":"add","paths":[second]}))?;
        let exe = root.path().join(r"Rusty\apps\Relay\Relay.exe");
        fs::create_dir_all(exe.parent().unwrap())?;
        fs::write(&exe, b"fixture, never launched")?;
        assert_eq!(
            files::suggest_relay(Some(root.path()), None),
            Some(exe.clone())
        );
        let winui = root
            .path()
            .join(r"Rusty\Hub.WinUI\Rusty\apps\Relay\Relay.exe");
        fs::create_dir_all(winui.parent().unwrap())?;
        fs::write(&winui, b"managed fixture")?;
        assert_eq!(files::suggest_relay(Some(root.path()), None), Some(winui));
        let plan = json!({"op":"prepare_relay","executable":exe,"indices":[1]});
        assert!(engine.handle(&plan).is_err());
        engine.handle(&json!({"op":"start","settings":settings()}))?;
        let saved = engine.finish()?;
        let copy = saved["rows"][1]["output"].as_str().unwrap();
        let args = engine.handle(&plan)?;
        assert_eq!(args["paths"], json!([copy]));
        assert!(
            engine
                .handle(&json!({"op":"prepare_relay","executable":second,"indices":[0]}))
                .is_err()
        );
        assert!(
            engine
                .handle(&json!({"op":"prepare_relay","executable":exe,"indices":[1,1]}))
                .is_err()
        );
        let mut changed = fs::read(copy)?;
        changed[0] ^= 1;
        fs::write(copy, changed)?;
        assert!(engine.handle(&plan).is_err());
        Ok(())
    }
}
