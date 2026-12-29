use anyhow::{Context, Result, ensure};
use std::path::Path;
use windows::{
    Storage::{
        StorageFile,
        Streams::{DataReader, IInputStream},
    },
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::HSTRING,
};

pub fn with_runtime<T>(operation: impl FnOnce() -> Result<T>) -> Result<T> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // Balance this thread's successful RoInitialize, including on errors.
            unsafe { RoUninitialize() };
        }
    }
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }
        .context("Could not initialize Windows media services")?;
    let _apartment = Apartment;
    operation()
}

pub fn storage_file(path: &Path) -> Result<StorageFile> {
    let path = std::path::absolute(path)?;
    StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_path()))?
        .get()
        .with_context(|| format!("Windows could not open {}", path.display()))
}

pub fn stream_bytes(stream: IInputStream, size: u64) -> Result<Vec<u8>> {
    ensure!(
        (1..=128 * 1024 * 1024).contains(&size),
        "Invalid image stream size: {size} bytes."
    );
    let reader = DataReader::CreateDataReader(&stream)?;
    let read = reader.LoadAsync(size as u32)?.get()?;
    ensure!(
        u64::from(read) == size,
        "Windows returned an incomplete image."
    );
    let mut bytes = vec![0; read as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(bytes)
}
