mod engine;
pub mod limit;
mod native;
mod pdf;
mod photo;
mod video;

pub use engine::{Export, Kind, Options, Preview, export, inspect, preview};

#[cfg(test)]
fn workspace() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("fit-test-")
        .tempdir_in(".")
        .unwrap()
}
