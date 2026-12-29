#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod handoff;
mod jobs;

fn main() {
    pulse_ui::run("Fit", app::Fit::new);
}
