<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Rusty Fit: Fit images, PDFs and videos to an upload limit"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Fit</h1>
<p align="center"><a href="#windows-downloads">Install</a> &middot; <a href="#fit-a-batch">Fit a batch</a> &middot; <a href="#sharing-and-privacy">Privacy</a> &middot; <a href="#build-and-test">Build</a> &middot; <a href="https://github.com/rusty-win-tools/Fit/blob/main/docs/images/icon.ico?raw=true">Windows icon</a></p>

Make smaller copies of photos, PDFs and videos for a file-size limit. Fit is a native Windows app. It measures the encoded files before saving and never replaces an original or an earlier copy.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/Fit/releases/latest/download/Fit-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/Fit/releases/latest/download/Fit-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/Fit/releases/latest/download/Fit-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/Fit/releases/latest/download/Fit-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Fit** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the ZIP to a folder and run `Fit.exe`. No setup is required.

The [latest release](https://github.com/rusty-win-tools/Fit/releases/latest) includes standalone executables and checksums.
To verify an MSI, ZIP or EXE, open PowerShell in your download folder and run
`Get-FileHash .\Fit-windows-x64.msi -Algorithm SHA256`, replacing the filename with yours.
Compare the hash with the entry for that filename in `SHA256SUMS.txt` from the same release.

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

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

To reuse inputs, drop them into the app first. **Attach last drop** adds up to
64 local paths to a draft. Saving records the paths in plain text, not the files
or unsaved changes. Review the list and use **Open inputs in this view** to send
it through the normal drop handler. Existing format and item limits still apply.
Removing a workset never removes source files.

## WinUI 3 preview

The optional WinUI 3 interface uses a local Rust engine. It stores its own settings
and Worksets under `%LOCALAPPDATA%\Rusty\Fit.WinUI`. The release downloads
still use the original interface; some features and shortcuts differ.

From the repository root, with the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustyFit.csproj -c Release -r win-x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `RustyFit.exe` in the build output. Keep `rusty-fit-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

## Build and test

Use stable Rust for Windows MSVC, Visual Studio C++ Build Tools and the Windows SDK. The UI is vendored; Cargo resolves the Rust libraries, including `image`, `lopdf`, `windows`, `rfd` and `tempfile`. Tests generate local fixtures and exercise the Windows PDF and media services.

```powershell
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
.\release.ps1
```

For an ARM64 package use `.\release.ps1 -Architecture arm64` with the corresponding Rust target and MSVC libraries. Packages are written to `dist`.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 8 SDK or newer:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks the packaged executable against the ZIP before writing
the MSI to `dist`.
