use anyhow::{Context, Result, bail, ensure};
use fit::{Export, Kind};
use serde_json::{Value, json};
use std::{
    fs::{File, Metadata},
    io::Read,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ, GetDriveTypeW,
    },
    System::WindowsProgramming::DRIVE_REMOTE,
};

fn local_metadata(path: &Path) -> Result<Metadata> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        bail!("Choose a full path on a local drive.");
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        bail!("Network and device paths are not supported.");
    };
    let root = [u16::from(letter), 58, 92, 0];
    ensure!(
        path.is_absolute()
            && !path.as_os_str().as_encoded_bytes()[2..].contains(&b':')
            && !path.components().any(|part| part == Component::ParentDir)
            && unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_REMOTE,
        "Choose a full path on a local drive."
    );
    let mut result = None;
    for part in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let meta = part
            .symlink_metadata()
            .context("Cannot read the selected location.")?;
        ensure!(
            meta.file_attributes() & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_REPARSE_POINT) == 0,
            "Use local files, not links or online-only placeholders."
        );
        result = Some(meta);
    }
    result.context("Choose an existing file or folder.")
}

pub fn folder(path: &Path) -> Result<()> {
    ensure!(local_metadata(path)?.is_dir(), "Choose an output folder.");
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub bytes: u64,
    modified: u64,
}

pub fn source(path: &Path) -> Result<(Kind, Stamp)> {
    let kind = Kind::from_path(path)?;
    let meta = local_metadata(path)?;
    let max: u64 = match kind {
        Kind::Photo => 256 << 20,
        Kind::Pdf => 512 << 20,
        Kind::Video => 32 << 30,
    };
    ensure!(
        meta.is_file() && (1..=max).contains(&meta.len()),
        "Choose a nonempty local file of this type up to {} MiB.",
        max >> 20
    );
    Ok((
        kind,
        Stamp {
            bytes: meta.len(),
            modified: meta.last_write_time(),
        },
    ))
}

pub fn lock_source(path: &Path, expected: Stamp) -> Result<File> {
    ensure!(
        source(path)?.1 == expected,
        "Original changed. Remove and re-add the file."
    );
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.len() == expected.bytes && metadata.last_write_time() == expected.modified,
        "The file changed while opening. Add it again."
    );
    Ok(file)
}

pub fn fingerprint(copy: &Export) -> Result<blake3::Hash> {
    let meta = local_metadata(&copy.path)?;
    ensure!(
        meta.is_file() && meta.len() == copy.after,
        "A saved copy changed. Fit it again before sharing."
    );
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&copy.path)?;
    let mut hasher = blake3::Hasher::new();
    hasher.update_reader(file.take(copy.after + 1))?;
    ensure!(
        hasher.count() == copy.after,
        "Saved file changed while reading."
    );
    Ok(hasher.finalize())
}

pub fn relay_executable(path: &Path) -> Result<()> {
    ensure!(
        path.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("Relay.exe")
                || name.eq_ignore_ascii_case("RustyRelay.exe")),
        "Choose your trusted Relay.exe or RustyRelay.exe."
    );
    let meta = local_metadata(path)?;
    ensure!(
        meta.is_file() && meta.len() > 0,
        "Choose a local Relay executable."
    );
    Ok(())
}

pub fn suggest_relay(local: Option<&Path>, current: Option<&Path>) -> Option<PathBuf> {
    let hub = local.map(|root| root.join(r"Rusty\Hub.WinUI\Rusty\apps"));
    let classic = local.map(|root| root.join(r"Rusty\apps"));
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
    [hub.as_deref(), sibling, classic.as_deref()]
        .into_iter()
        .flatten()
        .map(|dir| dir.join("Relay").join("Relay.exe"))
        .find(|path| relay_executable(path).is_ok())
}

pub fn relay_plan(exe: &Path, indices: &[usize], rows: &[super::Row]) -> Result<Value> {
    relay_executable(exe)?;
    ensure!(
        (1..=64).contains(&indices.len()),
        "Choose 1–64 fitted copies."
    );
    let mut paths = Vec::new();
    for &index in indices {
        let row = rows
            .get(index)
            .context("Choose a fitted copy from the current queue.")?;
        let copy = row.copy.as_ref().context("Fit and save before sharing.")?;
        ensure!(!paths.contains(&&copy.path), "Choose each copy only once.");
        ensure!(
            row.digest == Some(fingerprint(copy)?),
            "A copy changed since saving. Fit it again before sharing."
        );
        paths.push(&copy.path);
    }
    let length: usize = paths
        .iter()
        .map(|p| p.to_string_lossy().encode_utf16().count() + 3)
        .sum();
    ensure!(
        length + exe.to_string_lossy().encode_utf16().count() < 32_760,
        "Choose fewer files for this handoff."
    );
    Ok(json!({"executable":exe,"paths":paths}))
}
