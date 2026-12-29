use crate::{
    handoff::{Decision, Handoff},
    jobs::{Comparison, Entry, Event, Job, Request, View},
};
use fit::{Kind, Options, limit::Unit};
use pulse_ui::{self as p, eframe, egui::*};
use rfd::FileDialog;
use std::{collections::HashSet, path::PathBuf, sync::atomic::Ordering};

const QUEUE: usize = 0;
const COMPARE: usize = 1;
const PAGES: [(&str, &str); 3] = [
    ("\u{e8fd}", "Queue"),
    ("\u{e8af}", "Compare"),
    ("\u{e946}", "How it works"),
];
const PRESETS: [(&str, Unit); 6] = [
    ("100", Unit::KiB),
    ("250", Unit::KiB),
    ("1", Unit::MB),
    ("5", Unit::MB),
    ("10", Unit::MB),
    ("25", Unit::MB),
];

pub struct Fit {
    shell: p::Shell,
    page: usize,
    items: Vec<Entry>,
    selected: usize,
    incoming: Vec<PathBuf>,
    job: Option<Job>,
    amount: String,
    unit: Unit,
    folder: Option<PathBuf>,
    flatten_pdf: bool,
    comparison: Option<Comparison>,
    sample: u32,
    zoom: f32,
    pan: Vec2,
    relay: Option<PathBuf>,
    handoff: Option<Handoff>,
}

enum Action {
    Select,
    Compare,
    Fit,
    Reveal,
    Relay,
    Remove,
}

impl Fit {
    pub fn new(_: &eframe::CreationContext<'_>, shell: p::Shell) -> Self {
        Self {
            shell,
            page: QUEUE,
            items: Vec::new(),
            selected: 0,
            incoming: std::env::args_os().skip(1).map(PathBuf::from).collect(),
            job: None,
            amount: "1".into(),
            unit: Unit::MB,
            folder: None,
            flatten_pdf: true,
            comparison: None,
            sample: 1,
            zoom: 1.,
            pan: Vec2::ZERO,
            relay: None,
            handoff: None,
        }
    }

    fn select(&mut self, index: usize) {
        self.selected = index.min(self.items.len().saturating_sub(1));
        self.sample = match self.items.get(self.selected).and_then(|item| item.kind) {
            Some(Kind::Video) => 50,
            _ => 1,
        };
        self.comparison = None;
        self.zoom = 1.;
        self.pan = Vec2::ZERO;
    }

    fn submit(&mut self, ctx: &Context, request: Request) {
        if self.job.is_none() {
            match Job::start(ctx, request) {
                Ok(job) => self.job = Some(job),
                Err(e) => self.shell.notice(format!("Could not start: {e:#}")),
            }
        }
    }

    fn poll(&mut self, ctx: &Context) {
        let Some(job) = &mut self.job else { return };
        for event in job.poll(ctx) {
            match event {
                Event::Added(entries) => {
                    let first = self.items.len();
                    let mut known: HashSet<_> = self.items.iter().map(|e| e.path.clone()).collect();
                    self.items
                        .extend(entries.into_iter().filter(|e| known.insert(e.path.clone())));
                    if self.items.len() > first {
                        self.select(first);
                    } else {
                        self.shell.notice("These files are already in the queue.");
                    }
                }
                Event::Saved(index, result) => {
                    let item = &mut self.items[index];
                    match result {
                        Ok(copy) => {
                            item.before = copy.before;
                            item.saved = Some(copy);
                            item.error = None;
                        }
                        Err(error) => {
                            item.error = Some(error);
                            item.saved = None;
                        }
                    }
                    if index == self.selected {
                        self.comparison = None;
                    }
                }
                Event::Compared(data) => self.comparison = Some(data),
                Event::Suggested(exe) => {
                    if let Some(handoff) = &mut self.handoff {
                        handoff.executable = exe;
                    }
                }
                Event::Done(result) => {
                    self.job = None;
                    match result {
                        Ok(text) if !text.is_empty() => self.shell.notice(text),
                        Err(e) => self.shell.notice(format!("{e:#}")),
                        _ => {}
                    }
                }
            }
        }
    }

    fn choose_files(&mut self, frame: &eframe::Frame) {
        let extensions: Vec<_> = [Kind::Photo, Kind::Pdf, Kind::Video]
            .into_iter()
            .flat_map(Kind::extensions)
            .copied()
            .collect();
        if let Some(paths) = FileDialog::new()
            .set_parent(frame)
            .set_title("Add files to Rusty Fit")
            .add_filter("Photos, PDFs and videos", &extensions)
            .add_filter("Photos", Kind::Photo.extensions())
            .add_filter("PDF", Kind::Pdf.extensions())
            .add_filter("Videos", Kind::Video.extensions())
            .pick_files()
        {
            self.incoming.extend(paths);
        }
    }

    fn needs_fit(&self, item: &Entry, target: u64) -> bool {
        let folder = self.folder.as_deref().or_else(|| item.path.parent());
        item.kind.is_some()
            && item
                .saved
                .as_ref()
                .is_none_or(|copy| copy.target != target || copy.path.parent() != folder)
    }

    fn save(&mut self, ctx: &Context, selected_only: bool) {
        let target = match self.unit.parse(&self.amount) {
            Ok(bytes) => bytes,
            Err(e) => return self.shell.notice(e),
        };
        let items: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .filter(|(index, item)| {
                if selected_only {
                    *index == self.selected && item.kind.is_some()
                } else {
                    self.needs_fit(item, target)
                }
            })
            .map(|(index, item)| (index, item.path.clone()))
            .collect();
        if items.is_empty() {
            return self
                .shell
                .notice("Add a supported file or change the target or folder.");
        }
        let options = Options {
            target,
            folder: self.folder.clone(),
            flatten_pdf: self.flatten_pdf,
        };
        self.page = QUEUE;
        self.submit(ctx, Request::Fit(items, options));
    }

    fn share(&mut self, ctx: &Context, selected_only: bool) {
        self.handoff = Some(Handoff::new(
            &self.items,
            self.selected,
            selected_only,
            self.relay.clone(),
        ));
        if self.relay.is_none() {
            self.submit(ctx, Request::LocateRelay);
        }
    }

    fn confirm_handoff(&mut self, ctx: &Context, frame: &eframe::Frame) {
        let Some(handoff) = &mut self.handoff else {
            return;
        };
        match handoff.show(ctx, frame, self.shell.t, self.job.is_some()) {
            Decision::Wait => {}
            Decision::Cancel => self.handoff = None,
            Decision::Open(exe, copies) => {
                self.handoff = None;
                self.relay = Some(exe.clone());
                self.submit(ctx, Request::Relay { exe, copies });
            }
        }
    }

    fn action(&mut self, ctx: &Context, index: usize, action: Action) {
        if index >= self.items.len() {
            return;
        }
        if index != self.selected {
            self.select(index);
        }
        match action {
            Action::Select => {}
            Action::Compare => self.page = COMPARE,
            _ if self.job.is_some() => {}
            Action::Fit => self.save(ctx, true),
            Action::Relay => self.share(ctx, true),
            Action::Reveal => {
                let item = &self.items[index];
                let path = item.saved.as_ref().map_or(&item.path, |copy| &copy.path);
                self.submit(ctx, Request::Reveal(path.clone()));
            }
            Action::Remove => {
                self.items.remove(index);
                self.select(index);
            }
        }
    }

    fn settings(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let t = self.shell.t;
        p::panel(ui, t, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(p::section("Limit per file"));
                ui.add(
                    TextEdit::singleline(&mut self.amount)
                        .desired_width(126.)
                        .char_limit(32)
                        .margin(Margin::symmetric(10, 8)),
                );
                ComboBox::from_id_salt("size-unit")
                    .width(91.)
                    .selected_text(self.unit.label())
                    .show_ui(ui, |ui| {
                        for unit in [Unit::Bytes, Unit::KiB, Unit::MB] {
                            ui.selectable_value(&mut self.unit, unit, unit.label());
                        }
                    });
                match self.unit.parse(&self.amount) {
                    Ok(n) => p::badge(ui, t, &format!("{n} bytes max")),
                    Err(e) => {
                        ui.colored_label(t.danger, e);
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(p::small(t, "Presets"));
                for (amount, unit) in PRESETS {
                    let active = self.unit == unit && self.amount == amount;
                    if ui
                        .selectable_label(active, format!("{amount} {}", unit.label()))
                        .clicked()
                    {
                        self.amount = amount.into();
                        self.unit = unit;
                    }
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Save to…").clicked()
                    && let Some(folder) = FileDialog::new()
                        .set_parent(frame)
                        .set_title("Save new copies in this folder")
                        .pick_folder()
                {
                    self.folder = Some(folder);
                }
                if self.folder.is_some() && ui.button("Reset").clicked() {
                    self.folder = None;
                }
                let label = self.folder.as_ref().map_or_else(
                    || "Beside each original  •  copies get a new name".into(),
                    |dir| dir.display().to_string(),
                );
                ui.add(Label::new(p::small(t, &label)).truncate())
                    .on_hover_text(label);
            });
            if self.items.iter().any(|item| item.kind == Some(Kind::Pdf)) {
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut self.flatten_pdf, "Allow PDF image pages if needed");
                    ui.label(p::small(
                        t,
                        "Loses searchable text, links and forms. Rewriting invalidates signatures.",
                    ));
                });
            }
        });
    }

    fn status(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        if let Some(job) = &self.job {
            ui.horizontal(|ui| {
                ui.spinner();
                let text = if job.cancel.load(Ordering::Relaxed) {
                    "Stopping and discarding the current attempt…"
                } else {
                    &job.status.text
                };
                ui.add(Label::new(text).truncate()).on_hover_text(text);
            });
            if job.batch {
                p::meter(ui, t, job.status.fraction, t.accent);
            }
        } else if !self.items.is_empty() {
            let saved = self.items.iter().filter(|e| e.saved.is_some()).count();
            let failed = self.items.iter().filter(|e| e.error.is_some()).count();
            ui.horizontal_wrapped(|ui| {
                let count = self.items.len();
                let unit = if count == 1 { "file" } else { "files" };
                p::badge(ui, t, &format!("{count} {unit}"));
                if failed > 0 {
                    ui.colored_label(t.danger, format!("{failed} failed"));
                }
                if saved > 0 {
                    ui.label(format!("{saved} saved"));
                    if ui
                        .button("Open in Relay…")
                        .on_hover_text(
                            "Choose saved copies for Rusty Relay. Nothing is sent automatically.",
                        )
                        .clicked()
                    {
                        self.share(ui.ctx(), false);
                    }
                }
                if ui
                    .button("Clear list")
                    .on_hover_text("Keep every file on disk")
                    .clicked()
                {
                    self.items.clear();
                    self.select(0);
                }
            });
        }
    }

    fn rows(&mut self, ui: &mut Ui, height: f32) {
        let t = self.shell.t;
        let mut choice = None;
        let active = self.job.as_ref().and_then(|job| job.status.index);
        let cap = self.unit.parse(&self.amount).ok();
        let row = |ui: &mut Ui, cells: [&str; 5], header, selected| {
            p::row(
                ui,
                t,
                &[
                    (cells[0], 0.35, Align::Min),
                    (cells[1], 0.16, Align::Max),
                    (cells[2], 0.16, Align::Max),
                    (cells[3], 0.14, Align::Max),
                    (cells[4], 0.19, Align::Min),
                ],
                header,
                selected,
            )
        };
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 3.;
            row(
                ui,
                ["File", "Original", "Copy", "Saved", "Status"],
                true,
                false,
            );
            ScrollArea::vertical()
                .id_salt("files")
                .max_height(height)
                .show_rows(ui, p::ROW, self.items.len(), |ui, range| {
                    for index in range {
                        let item = &self.items[index];
                        let mut state = "Ready";
                        let mut after = "—".to_owned();
                        let mut reduction = "—".to_owned();
                        if let Some(copy) = &item.saved {
                            state = if cap.is_some_and(|limit| self.needs_fit(item, limit)) {
                                "New target"
                            } else {
                                "Saved"
                            };
                            after = p::bytes(copy.after);
                            reduction = savings(copy.before, copy.after);
                        } else if item.error.is_some() {
                            state = "Failed";
                        } else if cap.is_some_and(|n| n >= item.before) {
                            state = "Fits as is";
                        }
                        if active == Some(index) {
                            state = "Working";
                        }
                        let before = if item.before > 0 {
                            p::bytes(item.before)
                        } else {
                            "—".into()
                        };
                        let response = row(
                            ui,
                            [&item.name(), &before, &after, &reduction, state],
                            false,
                            self.selected == index,
                        )
                        .on_hover_text(item.path.display().to_string());
                        if response.double_clicked() {
                            choice = Some((index, Action::Compare));
                        } else if response.clicked() || response.secondary_clicked() {
                            choice = Some((index, Action::Select));
                        }
                        response.context_menu(|ui| {
                            let free = self.job.is_none();
                            for (label, enabled, action) in [
                                ("Compare", item.kind.is_some(), Action::Compare),
                                ("Fit this file", free && item.kind.is_some(), Action::Fit),
                                ("Show in Explorer", free, Action::Reveal),
                                (
                                    "Open copy in Relay…",
                                    free && item.saved.is_some(),
                                    Action::Relay,
                                ),
                                ("Remove from list", free, Action::Remove),
                            ] {
                                if ui.add_enabled(enabled, Button::new(label)).clicked() {
                                    choice = Some((index, action));
                                    ui.close();
                                }
                            }
                        });
                    }
                });
        });
        if let Some((index, action)) = choice {
            self.action(ui.ctx(), index, action);
        }
    }

    fn details(&mut self, ui: &mut Ui) {
        let Some(item) = self.items.get(self.selected) else {
            return;
        };
        let t = self.shell.t;
        let mut action = None;
        p::panel(ui, t, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(item.kind.is_some(), Button::new("Compare"))
                    .clicked()
                {
                    action = Some(Action::Compare);
                }
                ui.add_enabled_ui(self.job.is_none(), |ui| {
                    if ui.button("Show in Explorer").clicked() {
                        action = Some(Action::Reveal);
                    }
                    let label = if item.error.is_some() {
                        "Retry"
                    } else {
                        "Fit selected"
                    };
                    if ui
                        .add_enabled(item.kind.is_some(), Button::new(label))
                        .clicked()
                    {
                        action = Some(Action::Fit);
                    }
                    if ui
                        .button("Remove")
                        .on_hover_text("Remove from list only  (Delete)")
                        .clicked()
                    {
                        action = Some(Action::Remove);
                    }
                });
            });
            if let Some(error) = &item.error {
                ui.colored_label(t.danger, error);
            } else if let Some(copy) = &item.saved {
                ui.label(format!(
                    "{} → {} bytes   •   {} bytes max   •   {}",
                    copy.before, copy.after, copy.target, copy.details
                ));
                ui.add(Label::new(p::small(t, copy.path.display().to_string())).truncate())
                    .on_hover_text(copy.path.display().to_string());
            } else {
                let note = match item.kind {
                    Some(Kind::Photo) => {
                        "PNG or JPEG • JPEG flattens transparency onto white. Re-encoding removes metadata."
                    }
                    Some(Kind::Pdf) => {
                        "PDF • Fit tries to keep the original text and graphics first."
                    }
                    _ => {
                        "MP4 • H.264 with AAC if audio is present. Extra tracks and subtitles may be lost."
                    }
                };
                ui.label(p::small(t, format!("{} bytes   •   {note}", item.before)));
            }
        });
        if let Some(action) = action {
            self.action(ui.ctx(), self.selected, action);
        }
    }

    fn queue(&mut self, ui: &mut Ui, frame: &eframe::Frame, bottom: f32) {
        let t = self.shell.t;
        p::header(ui, "Fit files", |ui| {
            if let Some(job) = &self.job
                && job.batch
            {
                if ui.button("Cancel queue").on_hover_text("Esc").clicked() {
                    job.cancel.store(true, Ordering::Relaxed);
                }
            } else {
                let count = self.unit.parse(&self.amount).map_or(0, |target| {
                    self.items
                        .iter()
                        .filter(|item| self.needs_fit(item, target))
                        .count()
                });
                ui.add_enabled_ui(self.job.is_none() && count > 0, |ui| {
                    let text = if count > 1 {
                        format!("Fit {count} files")
                    } else {
                        "Fit & save".into()
                    };
                    if p::primary(ui, t, &text)
                        .on_hover_text("Save new copies  (Ctrl+Enter)")
                        .clicked()
                    {
                        self.save(ui.ctx(), false);
                    }
                });
            }
            if ui.button("Add files…").on_hover_text("Ctrl+O").clicked() {
                self.choose_files(frame);
            }
        });
        ui.add_enabled_ui(!self.job.as_ref().is_some_and(|j| j.batch), |ui| {
            self.settings(ui, frame)
        });
        self.status(ui);
        if self.items.is_empty() {
            p::panel(ui, t, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(20.);
                    ui.label(
                        RichText::new("\u{e896}")
                            .font(p::symbol(36.))
                            .color(t.accent),
                    );
                    ui.label(p::section("Drop photos, PDFs or videos here"));
                    ui.label(p::small(
                        t,
                        "One size limit for each file. Originals stay untouched.",
                    ));
                    if p::primary(ui, t, "Choose files…").clicked() {
                        self.choose_files(frame);
                    }
                    ui.add_space(20.);
                });
            });
        } else {
            let height = (bottom - ui.next_widget_position().y - 200.).max(95.);
            self.rows(ui, height);
            self.details(ui);
        }
    }

    fn compare(&mut self, ui: &mut Ui, bottom: f32) {
        let t = self.shell.t;
        p::header(ui, "Compare", |ui| {
            if ui.button("Back to queue").clicked() {
                self.page = QUEUE;
            }
            if ui
                .add_enabled(self.selected + 1 < self.items.len(), Button::new("Next"))
                .clicked()
            {
                self.select(self.selected + 1);
            }
            if ui
                .add_enabled(self.selected > 0, Button::new("Previous"))
                .clicked()
            {
                self.select(self.selected - 1);
            }
        });
        let Some(item) = self.items.get(self.selected) else {
            p::empty(
                ui,
                t,
                "\u{e8af}",
                "No files yet",
                "Drop a file or use Ctrl+O to add one.",
            );
            return;
        };
        ui.add(Label::new(p::section(item.name())).truncate())
            .on_hover_text(item.path.display().to_string());
        if item.kind.is_none() {
            ui.colored_label(
                t.danger,
                item.error.as_deref().unwrap_or("Unsupported file."),
            );
            return;
        }
        let current = self
            .comparison
            .as_ref()
            .filter(|data| data.index == self.selected);
        let pages = current
            .and_then(|data| data.original.as_ref().ok())
            .map_or(1, |s| s.pages);
        let mut changing = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Zoom");
            ui.add(
                Slider::new(&mut self.zoom, 1.0..=6.)
                    .suffix("×")
                    .fixed_decimals(1),
            );
            if ui.button("Reset").clicked() {
                self.zoom = 1.;
                self.pan = Vec2::ZERO;
            }
            match item.kind {
                Some(Kind::Pdf) if pages > 1 => {
                    ui.label("Page");
                    changing = ui
                        .add(DragValue::new(&mut self.sample).range(1..=pages))
                        .dragged();
                    ui.label(format!("of {pages}"));
                }
                Some(Kind::Video) => {
                    ui.label("Frame");
                    changing = ui
                        .add(Slider::new(&mut self.sample, 0..=99).suffix("%"))
                        .dragged();
                }
                _ => {
                    ui.label(p::small(t, "Drag either image to pan."));
                }
            }
        });
        let should_load = current.is_none_or(|data| data.sample != self.sample);
        if should_load && self.job.is_none() && !changing {
            let request = Request::Compare {
                index: self.selected,
                sample: self.sample,
                input: item.path.clone(),
                output: item.saved.as_ref().map(|copy| copy.path.clone()),
            };
            self.submit(ui.ctx(), request);
            ui.spinner();
            return;
        }
        if should_load && !changing {
            self.status(ui);
            return;
        }
        let Some(data) = current else { return };
        let height = (bottom - ui.next_widget_position().y - 243.).max(170.);
        ui.columns(2, |columns| {
            let mut column = |ui: &mut Ui, label: &str, view: Option<&View>, bytes: Option<u64>| {
                p::panel(ui, t, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(p::section(label));
                        if let Some(n) = bytes {
                            p::badge(ui, t, &format!("{n} bytes"));
                        }
                    });
                    match view {
                        Some(Ok(shot)) => {
                            canvas(ui, t, &shot.texture, height, self.zoom, &mut self.pan);
                            ui.label(p::small(t, &shot.description));
                        }
                        Some(Err(message)) => {
                            ui.colored_label(t.danger, message);
                        }
                        None => {
                            ui.label("Fit and save this file to compare its copy.");
                        }
                    }
                });
            };
            column(
                &mut columns[0],
                "Original",
                Some(&data.original),
                Some(item.before),
            );
            column(
                &mut columns[1],
                "Fitted",
                data.fitted.as_ref(),
                item.saved.as_ref().map(|copy| copy.after),
            );
        });
        if let Some(copy) = &item.saved {
            ui.label(format!(
                "{} saved   •   {} bytes below the limit   •   {}",
                savings(copy.before, copy.after),
                copy.target - copy.after,
                copy.details
            ));
            p::meter(ui, t, copy.after as f32 / copy.target as f32, t.accent);
        } else if let Some(error) = &item.error {
            ui.colored_label(t.danger, error);
        }
        let saved = item.saved.is_some();
        ui.add_enabled_ui(self.job.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                if saved {
                    if p::primary(ui, t, "Open copy in Relay…").clicked() {
                        self.share(ui.ctx(), true);
                    }
                    if ui.button("Show copy").clicked() {
                        self.action(ui.ctx(), self.selected, Action::Reveal);
                    }
                } else if p::primary(ui, t, "Back to size target").clicked() {
                    self.page = QUEUE;
                }
            });
        });
    }

    fn guide(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        p::header(ui, "How it works", |_| {});
        for (title, text) in [
            (
                "Set one limit per file",
                "Drop files or press Ctrl+O. Enter whole bytes, KiB (1,024 bytes) or MB (1,000,000 bytes). Fractional bytes round down. Ctrl+Enter fits pending files. Esc cancels. Double-click a row to compare, or right-click for file actions. Delete removes a row, not a file.",
            ),
            (
                "Measured copies, never replacements",
                "Files that already fit are copied unchanged. Fit measures each candidate, retries when needed, and only saves completed files within the limit. Choose a different folder or limit to run the queue again. Earlier copies stay on disk.",
            ),
            (
                "Photos",
                "Use a still JPEG, PNG, BMP or WebP. Fit tries lossless PNG for non-JPEGs, then adjusts JPEG quality and resolution. JPEG loses transparency (white background). Re-encoding can remove metadata and color profiles.",
            ),
            (
                "PDFs",
                "Fit first repacks PDF streams. When allowed, fallback renders the visible pages as JPEG images. This removes searchable text, links, forms, attachments and accessibility structure. Any rewrite invalidates digital signatures. Keep the original.",
            ),
            (
                "Videos",
                "Windows codecs encode MP4 with H.264 and AAC when audio is present. Size pressure can lower detail and frame rate. Extra audio tracks, subtitles, HDR and metadata may not carry over. Codec support varies with Windows.",
            ),
            (
                "Local processing",
                "Fit does not upload your files. Open in Relay suggests the Hub installation when available. Choose saved copies and confirm your trusted Relay.exe. Sending is a separate step inside Relay.",
            ),
        ] {
            p::panel(ui, t, |ui| {
                ui.label(p::section(title));
                ui.label(text);
            });
        }
        if self.relay.is_some() && ui.button("Forget Relay location").clicked() {
            self.relay = None;
        }
    }
}

impl eframe::App for Fit {
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.poll(ctx);
        self.shell.nav(
            ctx,
            &mut self.page,
            &PAGES,
            "Ctrl+O   Add files\nCtrl+Enter   Fit queue",
        );
        let modal = self.handoff.is_some();
        if !modal && ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::O)) {
            self.choose_files(frame);
        }
        self.incoming.extend(p::dropped(ctx));
        if !modal && !self.incoming.is_empty() && self.job.is_none() {
            self.page = QUEUE;
            let paths = std::mem::take(&mut self.incoming);
            self.submit(ctx, Request::Add(paths));
        }
        if !modal && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            if let Some(job) = &self.job
                && job.batch
            {
                job.cancel.store(true, Ordering::Relaxed);
            } else {
                self.page = QUEUE;
            }
        }
        if !modal && self.job.is_none() && self.page == QUEUE {
            if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Enter)) {
                self.save(ctx, false);
            }
            if !ctx.wants_keyboard_input()
                && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Delete))
            {
                self.action(ctx, self.selected, Action::Remove);
            }
        }
        p::body(self.shell.t).show(ctx, |ui| {
            let bottom = ui.max_rect().bottom();
            ScrollArea::vertical()
                .id_salt(("page", self.page))
                .auto_shrink([false, false])
                .show(ui, |ui| match self.page {
                    QUEUE => self.queue(ui, frame, bottom),
                    COMPARE => self.compare(ui, bottom),
                    _ => self.guide(ui),
                });
        });
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            Area::new("drop".into())
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .order(Order::Foreground)
                .show(ctx, |ui| {
                    p::card(self.shell.t)
                        .stroke(Stroke::new(2_f32, self.shell.t.accent))
                        .show(ui, |ui| {
                            ui.label(p::section("Drop to add to the queue"));
                        });
                });
        }
        self.confirm_handoff(ctx, frame);
        self.shell.finish(ctx);
    }
}

fn savings(before: u64, after: u64) -> String {
    format!("{:.1}%", 100. * (before - after) as f64 / before as f64)
}

fn canvas(
    ui: &mut Ui,
    t: p::Palette,
    texture: &TextureHandle,
    height: f32,
    zoom: f32,
    pan: &mut Vec2,
) {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::drag());
    let size = texture.size_vec2();
    let scale = (rect.width() / size.x).min(rect.height() / size.y);
    let scaled = size * scale * zoom;
    let offset = ((scaled - rect.size()) / 2.).max(Vec2::ZERO);
    if response.dragged() {
        *pan = (*pan + response.drag_delta() / offset.max(Vec2::splat(1.)))
            .clamp(Vec2::splat(-1.), Vec2::splat(1.));
    }
    let viewport = Rect::from_center_size(rect.center() + offset * *pan, scaled);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, p::RADIUS, t.base);
    painter.image(
        texture.id(),
        viewport,
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        Color32::WHITE,
    );
    response.on_hover_cursor(CursorIcon::Grab);
}
