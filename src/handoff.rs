use crate::jobs::Entry;
use anyhow::{Context as _, Result, ensure};
use pulse_ui::{self as p, eframe, egui::*};
use rfd::FileDialog;
use std::{
    path::{Path, PathBuf},
    process::Command,
};

struct Choice {
    path: PathBuf,
    bytes: u64,
    checked: bool,
}

pub struct Handoff {
    pub executable: Option<PathBuf>,
    files: Vec<Choice>,
    error: Option<String>,
}

pub enum Decision {
    Wait,
    Cancel,
    Open(PathBuf, Vec<(PathBuf, u64)>),
}

pub fn suggest(local: Option<&Path>, current: Option<&Path>) -> Option<PathBuf> {
    let hub = local.map(|root| root.join("Rusty").join("apps"));
    let sibling = current
        .and_then(Path::parent)
        .filter(|dir| {
            dir.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("Fit"))
        })
        .and_then(Path::parent)
        .filter(|dir| {
            dir.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("apps"))
        });
    [hub.as_deref(), sibling]
        .into_iter()
        .flatten()
        .map(|dir| dir.join("Relay").join("Relay.exe"))
        .find(|path| path.is_absolute() && path.is_file())
}

fn valid_name(exe: &Path) -> bool {
    exe.is_absolute()
        && exe
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("Relay.exe"))
}

pub fn command(exe: &Path, copies: &[(PathBuf, u64)]) -> Result<Command> {
    ensure!(
        valid_name(exe) && exe.is_file(),
        "Choose your trusted Relay.exe."
    );
    ensure!(!copies.is_empty(), "Select at least one saved copy.");
    let mut command = Command::new(exe);
    for (path, bytes) in copies {
        let meta = path
            .metadata()
            .with_context(|| format!("Cannot open {}", path.display()))?;
        ensure!(
            path.is_absolute() && meta.is_file() && meta.len() == *bytes,
            "A saved file has changed. Check {} before sharing.",
            path.display()
        );
        command.arg(path);
    }
    Ok(command)
}

impl Handoff {
    pub fn new(items: &[Entry], selected: usize, only: bool, executable: Option<PathBuf>) -> Self {
        let files = items
            .iter()
            .enumerate()
            .filter(|(i, _)| !only || *i == selected)
            .filter_map(|(i, item)| {
                item.saved.as_ref().map(|copy| Choice {
                    path: copy.path.clone(),
                    bytes: copy.after,
                    checked: i == selected,
                })
            })
            .collect();
        Self {
            files,
            executable,
            error: None,
        }
    }

    fn checked(&self) -> Vec<(PathBuf, u64)> {
        self.files
            .iter()
            .filter(|item| item.checked)
            .map(|item| (item.path.clone(), item.bytes))
            .collect()
    }

    pub fn show(
        &mut self,
        ctx: &Context,
        frame: &eframe::Frame,
        t: p::Palette,
        busy: bool,
    ) -> Decision {
        let mut decision = Decision::Cancel;
        let close = p::dialog(ctx, t, "Open selected copies in Relay?", |ui| {
            ui.label(
                "Only checked files will be queued. Nothing is sent until you send from Relay.",
            );
            ScrollArea::vertical().max_height(128.).show_rows(
                ui,
                p::CONTROL,
                self.files.len(),
                |ui, range| {
                    for i in range {
                        let item = &mut self.files[i];
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut item.checked, "");
                            ui.label(p::small(t, p::bytes(item.bytes)));
                            let name = item.path.file_name().unwrap_or_default().to_string_lossy();
                            if ui
                                .add(Label::new(name.as_ref()).truncate().sense(Sense::click()))
                                .on_hover_text(item.path.display().to_string())
                                .clicked()
                            {
                                item.checked = !item.checked;
                            }
                        });
                    }
                },
            );
            if busy {
                ui.spinner();
            } else {
                if let Some(exe) = &self.executable {
                    ui.label(p::small(
                        t,
                        "Confirm this is your trusted Rusty Relay installation:",
                    ));
                    ui.add(Label::new(exe.display().to_string()).wrap());
                }
                if ui.button("Choose Relay.exe…").clicked()
                    && let Some(exe) = FileDialog::new()
                        .set_parent(frame)
                        .set_title("Choose your trusted Rusty Relay executable")
                        .add_filter("Rusty Relay", &["exe"])
                        .set_file_name("Relay.exe")
                        .pick_file()
                {
                    if valid_name(&exe) {
                        self.executable = Some(exe);
                        self.error = None;
                    } else {
                        self.error = Some("Select a file named Relay.exe.".into());
                    }
                }
            }
            if let Some(error) = &self.error {
                ui.colored_label(t.danger, error);
            }
            ui.horizontal(|ui| {
                let count = self.files.iter().filter(|c| c.checked).count();
                let ready = !busy && count > 0 && self.executable.is_some() && self.error.is_none();
                if ui
                    .add_enabled_ui(ready, |ui| {
                        p::primary(ui, t, &format!("Open in Relay ({count})"))
                    })
                    .inner
                    .clicked()
                    && let Some(exe) = &self.executable
                {
                    decision = Decision::Open(exe.clone(), self.checked());
                    return true;
                }
                ui.button("Cancel").clicked()
            })
            .inner
        });
        if close { decision } else { Decision::Wait }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fit::{Export, Kind};
    use std::fs;

    #[test]
    fn suggests_hub_paths_but_only_passes_checked_copies_as_arguments() -> Result<()> {
        let dir = tempfile::Builder::new()
            .prefix("fit-test-")
            .tempdir_in(".")?;
        let local = std::path::absolute(dir.path())?;
        let apps = local.join("Rusty").join("apps");
        let exe = apps.join("Relay").join("Relay.exe");
        let current = apps.join("Fit").join("Fit.exe");
        assert_eq!(suggest(Some(&local), Some(&current)), None);
        fs::create_dir_all(exe.parent().unwrap())?;
        fs::write(&exe, b"never executed")?;
        assert_eq!(suggest(Some(&local), None).as_ref(), Some(&exe));
        assert_eq!(suggest(None, Some(&current)).as_ref(), Some(&exe));
        let mut entries = Vec::new();
        for name in ["one", "two & more"] {
            let copy = local.join(format!("{name} - Fit.png"));
            fs::write(&copy, b"copy")?;
            entries.push(Entry {
                path: local.join(format!("{name}.png")),
                kind: Some(Kind::Photo),
                before: 10,
                error: None,
                saved: Some(Export {
                    path: copy,
                    before: 10,
                    after: 4,
                    target: 6,
                    details: String::new(),
                }),
            });
        }
        let mut handoff = Handoff::new(&entries, 1, false, Some(exe.clone()));
        let second = local.join("two & more - Fit.png");
        let command_line = command(&exe, &handoff.checked())?;
        assert_eq!(
            command_line.get_args().collect::<Vec<_>>(),
            vec![second.as_os_str()]
        );
        handoff.files[0].checked = true;
        assert_eq!(command(&exe, &handoff.checked())?.get_args().count(), 2);
        fs::write(&second, b"file has changed")?;
        assert!(command(&exe, &handoff.checked()).is_err());
        Ok(())
    }
}
