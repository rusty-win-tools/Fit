![Rusty Fit](docs/images/banner.svg)

# Rusty Fit

Make smaller copies of photos, PDFs and videos for a file-size limit. Fit is a native Windows app. It measures the encoded files before saving and never replaces an original or an earlier copy.

[Download the latest Windows release](https://github.com/rusty-win-tools/Fit/releases/latest) · Choose the x64 or ARM64 ZIP, extract it and run `Fit.exe`.

## Fit a batch

1. Drop files into the window or press **Ctrl+O**. Shelf, Hub and the command line can also pass one or more file paths to `Fit.exe` at launch.
2. Choose a preset from 100 KiB to 25 MB, or enter a precise limit in whole **bytes**, **KiB** (1,024 bytes) or **MB** (1,000,000 bytes). Decimal KiB and MB values support ten decimal places; fractional bytes round down. The displayed byte limit applies to **each file**, not the batch total.
3. Choose **Save to…** or leave the destination beside each original. **Fit & save** (**Ctrl+Enter**) processes pending files in order. Files already within the limit are copied byte-for-byte. New names look like `Trip - Fit.jpg`, then `Trip - Fit (2).jpg`.
4. Select a row for exact sizes and encoding details. Double-click or choose **Compare** to inspect the original and saved copy side by side. Zoom and drag to pan both previews. Choose a page for PDFs or a position in the video for still frames. Previews are scaled for display.
5. If a file fails, the queue continues. Increase the limit and retry, or change the output folder. **Fit selected** creates another copy from the original, even if it already succeeded. Changing the limit or destination makes previous successes eligible again.

**Esc** cancels the active queue; a codec may need to finish its current operation. Already saved copies remain. **Delete** removes a row, and **Clear list** clears the queue without deleting files. Right-click a row for compare, retry, Explorer and sharing actions. **Ctrl+B** toggles the navigation rail.

## Quality and compatibility

Fit tries multiple settings, keeping a completed result within the cap. It does not pad a smaller file, truncate a video or drop pages to hit an exact number. No acceptable result means an error, not an oversized export. Very small limits can produce hard-to-read images or video; inspect the copy before using it.

| Input | Processing and limitations |
| --- | --- |
| Still JPEG, PNG, BMP, WebP | Fit applies orientation and tries lossless PNG for non-JPEG inputs. Otherwise it searches JPEG quality, reducing resolution from the original when needed. JPEG flattens transparency on white. Re-encoding can discard metadata and color profiles. Limit: 64 megapixels, 65,535 pixels per side. Fit stops shrinking at a 32-pixel long edge or the original size if smaller. |
| PDF | Fit first tries to preserve text and graphics by removing unused objects and compressing streams in documents up to 128 MiB. With **Allow PDF image pages if needed** enabled, Windows can instead render every visible page to JPEG. Fit searches 12–240 dpi, capped at 4,096 pixels per edge and 256 MiB of page images per attempt. This fallback loses searchable text, links, forms, accessibility structure and attachments. **Any rewrite invalidates digital signatures.** Disable image pages if text is essential. Password-protected files are not supported. |
| MP4, MOV, M4V, AVI, WMV, MKV, WebM | Windows Media Composition re-encodes the video as H.264 MP4, with stereo AAC when audio is present. Fit uses duration and measured sizes to adjust bitrate, dimensions and frame rate over up to six passes. Extra tracks, subtitles, HDR and metadata may not survive. Support depends on installed Windows decoders and encoders. Windows N editions may require the Media Feature Pack. No FFmpeg installation is needed. |

## Sharing and privacy

**Open in Relay…** lets you check exactly which saved copies to queue. Fit suggests `%LOCALAPPDATA%\Rusty\apps\Relay\Relay.exe` or the adjacent Hub install when present. You can browse to another trusted `Relay.exe`. Confirm the path and selections before launching. Only checked output paths are passed as individual arguments; sending still requires a separate action in Relay. The location is remembered only until Fit closes. Use **Show in Explorer** without Relay.

Fit processes files locally and does not upload them. Queue state, previews and file paths are not saved as a history. The shared Windows UI stores appearance settings and a session lock under `%LOCALAPPDATA%\Fit`. Encoding uses working files beside the destination, so allow extra disk space. A forced shutdown can leave `.fit-…` working files. Cloud-synced or network folders follow their own storage policies.

## Build and test

Use stable Rust for Windows MSVC, Visual Studio C++ Build Tools and the Windows SDK. The UI is vendored; Cargo resolves the Rust libraries, including `image`, `lopdf`, `windows`, `rfd` and `tempfile`. Tests generate local fixtures and exercise the Windows PDF and media services.

```powershell
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
.\release.ps1
```

For an ARM64 package use `.\release.ps1 -Architecture arm64` with the corresponding Rust target and MSVC libraries. Packages are written to `dist`.
