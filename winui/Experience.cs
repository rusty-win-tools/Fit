using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.ApplicationModel.DataTransfer;
using Windows.Storage.Pickers;
using Windows.Storage.Streams;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private sealed record FileRow(string Name, string Path, string? Kind, ulong Before,
        string? Error, ulong? After, ulong? Target, string? Output, string? Details);

    private static readonly (string Amount, int Unit)[] Presets =
        [("100", 1), ("250", 1), ("1", 2), ("5", 2), ("10", 2), ("25", 2)];
    private readonly ComboBox preset = new() { ItemsSource = new[] { "100 KiB", "250 KiB", "1 MB", "5 MB", "10 MB", "25 MB", "Custom" },
        SelectedIndex = 2, Header = "Per-file limit", HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly ComboBox units = new() { ItemsSource = new[] { "bytes", "KiB", "MB" }, SelectedIndex = 2, Width = 94 };
    private readonly TextBox amount = new() { Text = "1", MaxLength = 32, Width = 112 };
    private readonly TextBlock bytes = Note("1,000,000 bytes per file");
    private readonly TextBlock destination = Note("Beside each original");
    private readonly CheckBox flatten = new() { Content = "Allow PDF image pages", IsChecked = false };
    private readonly ListView files = new() { SelectionMode = ListViewSelectionMode.Single };
    private readonly List<TextBlock> rowStates = [];
    private readonly TextBlock listTitle = Heading("Add files to begin");
    private readonly TextBlock detail = Note("Choose photos, PDFs or videos. Processing stays on this PC.");
    private readonly Image thumbnail = new() { Width = 108, Height = 90, Stretch = Stretch.Uniform };
    private readonly TextBlock originalPath = Note("");
    private readonly TextBlock outputPath = Note("");
    private readonly ProgressRing working = new() { IsActive = false, Width = 22, Height = 22 };
    private readonly TextBlock progress = Caption("Each output is measured before saving.");
    private readonly Button stop = new() { Content = "Cancel", Visibility = Visibility.Collapsed };
    private readonly ContentControl queueBody = StretchContent();
    private readonly ContentControl compareBody = StretchContent();
    private readonly TextBlock compareTitle = Label("Add files in Queue.");
    private readonly NumberBox page = new() { Minimum = 1, Maximum = 1, Value = 1, Width = 120, SpinButtonPlacementMode = NumberBoxSpinButtonPlacementMode.Compact };
    private readonly Slider position = new() { Minimum = 0, Maximum = 99, Value = 50, StepFrequency = 1, Width = 178 };
    private readonly TextBlock sampleTitle = Caption("");
    private readonly Button viewSample = new() { Content = "Show" };
    private readonly Button copy = new() { Content = "Copy output path", IsEnabled = false };
    private readonly Viewer original = new("Original");
    private readonly Viewer fitted = new("Fitted copy");
    private FileRow[] rows = [];
    private string? folder;
    private int selected = -1, limitVersion;
    private bool busy, cancel, changing, compareVisible, syncing;
    private FileRow? SelectedFile => selected >= 0 && selected < rows.Length ? rows[selected] : null;

    private static TextBlock Note(string text) => new() { Text = text, FontSize = 13, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true };
    private static ContentControl StretchContent() => new() { HorizontalContentAlignment = HorizontalAlignment.Stretch, VerticalContentAlignment = VerticalAlignment.Stretch };

    private static StackPanel Bar(params UIElement[] items)
    {
        var panel = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        foreach (var item in items) panel.Children.Add(item);
        return panel;
    }

    private static Grid Vertical(FrameworkElement title, FrameworkElement body, FrameworkElement footer)
    {
        var grid = new Grid { RowSpacing = 12 };
        grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        grid.RowDefinitions.Add(new RowDefinition());
        grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        Grid.SetRow(body, 1);
        Grid.SetRow(footer, 2);
        grid.Children.Add(title);
        grid.Children.Add(body);
        grid.Children.Add(footer);
        return grid;
    }

    private static Grid Split(FrameworkElement first, FrameworkElement second, double? rail = null)
    {
        var grid = new Grid { ColumnSpacing = 14 };
        grid.ColumnDefinitions.Add(new ColumnDefinition());
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = rail is double w ? new GridLength(w) : new GridLength(1, GridUnitType.Star) });
        Grid.SetColumn(second, 1);
        grid.Children.Add(first);
        grid.Children.Add(second);
        return grid;
    }

    private async Task RunAsync(Func<Task> action)
    {
        if (busy) return;
        busy = true;
        cancel = false;
        working.IsActive = true;
        queueBody.IsEnabled = compareBody.IsEnabled = false;
        try { await action(); }
        finally
        {
            working.IsActive = false;
            stop.Visibility = queueProgress.Visibility = Visibility.Collapsed;
            queueBody.IsEnabled = compareBody.IsEnabled = true;
            busy = false;
        }
    }

    private Button Command(string title, Func<Task> action, bool primary = false) =>
        ActionButton(title, () => RunAsync(action), primary);

    private void BuildPages()
    {
        ReceivePathsAsync = paths => RunAsync(() => AddFilesAsync(paths));
        ConnectQueueInput();
        CanClosePreviewAsync = () =>
        {
            if (busy) { cancel = true; Notify("Finishing the current operation. Close again when it stops."); }
            return Task.FromResult(!busy);
        };
        AutomationProperties.SetName(files, "Files to fit");
        AutomationProperties.SetName(thumbnail, "Selected source preview");
        AutomationProperties.SetName(amount, "Maximum size per file");
        AutomationProperties.SetName(units, "Size unit");
        AutomationProperties.SetName(page, "PDF page");
        AutomationProperties.SetName(position, "Video position in percent");
        preset.SelectionChanged += async (_, _) =>
        {
            if (preset.SelectedIndex < 0 || preset.SelectedIndex >= Presets.Length) return;
            changing = true;
            var value = Presets[preset.SelectedIndex];
            amount.Text = value.Amount;
            units.SelectedIndex = value.Unit;
            changing = false;
            await GuardAsync(ShowLimitAsync);
        };
        amount.TextChanged += async (_, _) => { if (!changing) { preset.SelectedIndex = 6; await GuardAsync(ShowLimitAsync); } };
        units.SelectionChanged += async (_, _) => { if (!changing) { preset.SelectedIndex = 6; await GuardAsync(ShowLimitAsync); } };
        var browse = Command("Choose folder", async () =>
        {
            if (await OpenFolderAsync() is not string path) return;
            await CallAsync(new { op = "destination", path });
            destination.Text = folder = path;
            await ShowLimitAsync();
        });
        var beside = Command("Reset", () => { folder = null; destination.Text = "Beside each original"; return ShowLimitAsync(); });
        var rail = new StackPanel { Spacing = 10, Children =
        {
            Heading("Upload limit"), preset, Bar(amount, units), bytes,
            Note("KiB = 1,024 bytes. MB = 1,000,000 bytes. Use a decimal point. Fractional bytes round down."),
            Heading("Save to"), destination, Bar(browse, beside),
            Heading("PDF settings"), flatten, Note("Fallback only. Image pages lose searchable text, forms and links. Rewriting a PDF invalidates digital signatures."),
            Heading("Original"), originalPath, Heading("Last copy"), outputPath, relayButton
        }};
        var remove = Command("Remove", () => RemoveAsync(selected));
        var clear = Command("Clear list", async () => await UpdateAsync(await CallAsync(new { op = "clear" }), -1));
        listTitle.TextTrimming = TextTrimming.CharacterEllipsis;
        var table = Row(Caption(""), listTitle, Bar(remove, clear));
        var compare = new Button { Content = "Compare" };
        compare.Click += (_, _) => GoTo(1);
        var selection = Card(Row(thumbnail, new ScrollViewer { Content = detail, MaxHeight = 120 },
            new StackPanel { Spacing = 6, Children = { compare, showSelected } }));
        files.SelectionChanged += async (_, _) =>
        {
            if (busy || files.SelectedIndex < 0) return;
            await GuardAsync(() => RunAsync(() => SelectAsync(files.SelectedIndex)));
        };
        files.DoubleTapped += (_, _) => { if (!busy && SelectedFile != null) GoTo(1); };
        queueBody.Content = Split(Vertical(table, Card(files), selection), new ScrollViewer { Content = Card(rail) }, 275);
        stop.Click += (_, _) => cancel = true;
        progress.VerticalAlignment = VerticalAlignment.Center;
        var body = new Grid { RowSpacing = 8 };
        body.RowDefinitions.Add(new RowDefinition());
        body.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        var status = new StackPanel { Spacing = 5, Children = { Row(working, progress, stop), queueProgress } };
        Grid.SetRow(status, 1);
        body.Children.Add(queueBody);
        body.Children.Add(status);
        AddPage("Queue", "\uE8FD", body, () => { compareVisible = false; return Task.CompletedTask; },
            Bar(Command("Add files", AddAsync), fitSelected, fitQueue));
        BuildCompare();
        BuildGuide();
    }

    private async Task ShowLimitAsync()
    {
        int version = ++limitVersion;
        await Task.Delay(140);
        if (version != limitVersion || hostClosing) return;
        try
        {
            var data = await CallAsync(new { op = "limit", amount = amount.Text, unit = units.SelectedIndex });
            if (version == limitVersion)
            {
                ulong target = data.GetProperty("target").GetUInt64();
                bytes.Text = $"{target:N0} bytes per file";
                int pending = 0;
                for (int i = 0; i < rows.Length; i++)
                {
                    var file = rows[i];
                    bool needsFit = file.Error != null || file.Output == null || file.Target != target ||
                        !string.Equals(Path.GetDirectoryName(file.Output), folder ?? Path.GetDirectoryName(file.Path), StringComparison.OrdinalIgnoreCase);
                    if (needsFit) pending++;
                    rowStates[i].Text = file.Error != null ? "Failed" : file.After is ulong saved
                        ? $"{(needsFit ? "New target" : "Saved")} · {saved:N0} B · {Reduction(file)}"
                        : file.Before <= target ? "Fits as is" : "Ready";
                }
                if (rows.Length > 0) bytes.Text += $"\n{pending} of {rows.Length} pending";
                fitQueue.Content = pending > 1 ? $"Fit {pending} files" : "Fit & save";
                fitQueue.IsEnabled = pending > 0;
                fitSelected.IsEnabled = SelectedFile != null;
            }
        }
        catch (PreviewException error)
        {
            if (version == limitVersion)
            {
                bytes.Text = error.Message;
                fitQueue.IsEnabled = fitSelected.IsEnabled = false;
            }
        }
    }

    private async Task AddAsync()
    {
        var picker = new FileOpenPicker();
        WinRT.Interop.InitializeWithWindow.Initialize(picker, Hwnd);
        foreach (var ext in new[] { ".png", ".jpg", ".jpeg", ".bmp", ".webp", ".pdf", ".mp4", ".mov", ".m4v", ".avi", ".wmv", ".mkv", ".webm" })
            picker.FileTypeFilter.Add(ext);
        var paths = (await picker.PickMultipleFilesAsync()).Select(p => p.Path).ToArray();
        if (paths.Length > 0) await AddFilesAsync(paths);
    }

    private async Task AddFilesAsync(string[] paths)
    {
        if (paths.Length is < 1 or > 128) throw new InvalidOperationException("Choose 1–128 local files.");
        if (hostIndex != 0) GoTo(0);
        int before = rows.Length;
        var previousStatus = progress.Text;
        progress.Text = "Checking selected files…";
        bool complete = false;
        try
        {
            var result = await CallAsync(new { op = "add", paths });
            while (result.GetProperty("running").GetBoolean())
            {
                stop.Visibility = queueProgress.Visibility = Visibility.Visible;
                progress.Text = result.GetProperty("summary").GetString() ?? "";
                queueProgress.Value = result.GetProperty("fraction").GetDouble();
                result = await CallAsync(new { op = cancel ? "cancel" : "poll" });
            }
            await UpdateAsync(result, result.GetProperty("rows").GetArrayLength() > before ? before : selected);
            complete = true;
        }
        finally
        {
            if (!complete) progress.Text = previousStatus;
        }
    }

    private async Task UpdateAsync(JsonElement result, int index)
    {
        rows = result.GetProperty("rows").Deserialize<FileRow[]>(new JsonSerializerOptions { PropertyNameCaseInsensitive = true }) ?? [];
        files.Items.Clear();
        rowStates.Clear();
        for (int i = 0; i < rows.Length; i++)
        {
            var file = rows[i];
            var title = Label(file.Name);
            var state = Caption(file.Error != null ? "Failed" : file.After is ulong size ? $"Saved · {size:N0} B · {Reduction(file)}" : "Ready");
            rowStates.Add(state);
            var line = Row(new FontIcon { Glyph = file.Kind switch { "Pdf" => "\uEA90", "Video" => "\uE714", _ => "\uEB9F" }, FontSize = 16 },
                new StackPanel { Children = { title, Caption($"{file.Kind ?? "Unsupported"} · {file.Before:N0} bytes") } }, state);
            var item = new ListViewItem { Content = line, HorizontalContentAlignment = HorizontalAlignment.Stretch };
            item.ContextFlyout = FileMenu(i);
            ToolTipService.SetToolTip(item, file.Path);
            files.Items.Add(item);
        }
        listTitle.Text = rows.Length == 0 ? "Drop files to begin" : $"{rows.Length} files · {rows.Count(f => f.Output != null)} saved · {rows.Count(f => f.Error != null)} failed";
        relayButton.IsEnabled = rows.Any(f => f.Output != null);
        var summary = result.GetProperty("summary").GetString();
        progress.Text = string.IsNullOrWhiteSpace(summary) ? "Original files are never replaced." : summary;
        if (result.GetProperty("failed").GetInt32() > 0) Notify("Some files could not be fitted. Select a failed row for details.", InfoBarSeverity.Warning);
        await SelectAsync(rows.Length == 0 ? -1 : Math.Clamp(index, 0, rows.Length - 1));
        await ShowLimitAsync();
    }

    private static async Task<BitmapImage> BitmapAsync(JsonElement data)
    {
        using var stream = new InMemoryRandomAccessStream();
        using (var writer = new DataWriter(stream))
        {
            writer.WriteBytes(data.GetProperty("image").GetBytesFromBase64());
            await writer.StoreAsync();
            writer.DetachStream();
        }
        stream.Seek(0);
        var image = new BitmapImage();
        await image.SetSourceAsync(stream);
        return image;
    }

    private int Sample => SelectedFile?.Kind switch { "Video" => (int)position.Value, "Pdf" => double.IsFinite(page.Value) ? (int)page.Value : 1, _ => 1 };
    private Task<JsonElement> PreviewAsync(bool saved) => CallAsync(new { op = "preview", index = selected, sample = Sample, saved });

    private async Task SelectAsync(int index)
    {
        if (selected != index) { page.Value = 1; position.Value = 50; }
        selected = index;
        files.SelectedIndex = index;
        thumbnail.Source = null;
        originalPath.Text = SelectedFile?.Path ?? "None selected";
        outputPath.Text = SelectedFile?.Output ?? "No copy yet";
        copy.IsEnabled = showCopy.IsEnabled = relayCopy.IsEnabled = SelectedFile?.Output != null;
        fitSelected.Content = SelectedFile?.Error != null ? "Retry" : "Fit selected";
        showSelected.IsEnabled = SelectedFile != null;
        if (SelectedFile is not FileRow file)
        {
            detail.Text = "Choose photos, PDFs or videos. Processing stays on this PC.";
            if (compareVisible) await CompareAsync();
            return;
        }
        files.ScrollIntoView(files.Items[index]);
        detail.Text = file.Error ?? (file.After is ulong size
            ? $"{file.Before:N0} → {size:N0} bytes\nLimit {file.Target:N0} bytes\n{file.Details}"
            : $"Original: {file.Before:N0} bytes\n{KindHint(file.Kind)}");
        if (file.Kind != null)
        {
            try
            {
                var source = await PreviewAsync(false);
                thumbnail.Source = await BitmapAsync(source);
                if (file.Kind == "Pdf") page.Maximum = source.GetProperty("pages").GetUInt32();
            }
            catch (PreviewException error) { detail.Text = file.Error ?? error.Message; }
        }
        if (compareVisible) await CompareAsync();
    }

    private async Task FitAsync(bool only)
    {
        if (only && SelectedFile == null) { Notify("Select a file first."); return; }
        var settings = new { amount = amount.Text, unit = units.SelectedIndex, folder, flatten = flatten.IsChecked == true, only = only ? selected : (int?)null };
        var plan = await CallAsync(new { op = "plan", settings });
        string message = $"Limit: {plan.GetProperty("target").GetUInt64():N0} bytes per file.\nSave to: {destination.Text}\n\nAlready-small files are copied unchanged, including metadata. Re-encoding can remove metadata.";
        if (plan.GetProperty("pdf").GetBoolean())
            message += "\nPDF rewrites invalidate signatures." + (settings.flatten ? " Image fallback removes text, links, forms and attachments." : "");
        if (plan.GetProperty("video").GetBoolean()) message += "\nVideo re-encoding can discard subtitles, extra tracks and HDR.";
        if (!await ConfirmAsync($"Fit {plan.GetProperty("count").GetInt32()} files?", message, "Fit & save")) return;
        if (compareVisible) GoTo(0);
        limitVersion++;
        stop.Visibility = queueProgress.Visibility = Visibility.Visible;
        queueProgress.Value = 0;
        var result = await CallAsync(new { op = "start", settings });
        while (result.GetProperty("running").GetBoolean())
        {
            progress.Text = cancel ? "Stopping after the current codec operation…" : result.GetProperty("summary").GetString() ?? "";
            if (result.TryGetProperty("fraction", out var value)) queueProgress.Value = value.GetDouble();
            if (result.TryGetProperty("completed", out var completed))
                foreach (var row in completed.EnumerateArray())
                    rowStates[row[0].GetInt32()].Text = row[1].ValueKind == JsonValueKind.Number
                        ? $"Saved · {row[1].GetUInt64():N0} bytes" : "Failed";
            if (result.TryGetProperty("index", out var active) && active.ValueKind == JsonValueKind.Number)
            {
                rowStates[active.GetInt32()].Text = "Working…";
                files.ScrollIntoView(files.Items[active.GetInt32()]);
            }
            await Task.Delay(140);
            result = await CallAsync(new { op = cancel ? "cancel" : "poll" });
        }
        await UpdateAsync(result, selected);
    }

    private sealed class Viewer
    {
        public readonly Image Image = new() { Stretch = Stretch.Uniform };
        public readonly ScrollViewer View = new() { ZoomMode = ZoomMode.Enabled, MinZoomFactor = 1, MaxZoomFactor = 10,
            HorizontalScrollMode = ScrollMode.Enabled, HorizontalScrollBarVisibility = ScrollBarVisibility.Auto };
        public readonly TextBlock Description = Note("");
        public Border Body { get; }

        public Viewer(string title)
        {
            AutomationProperties.SetName(Image, title);
            View.Content = Image;
            View.SizeChanged += (_, _) => { Image.Width = View.ActualWidth; Image.Height = View.ActualHeight; };
            Body = Card(Vertical(Heading(title), View, new ScrollViewer { Content = Description, MaxHeight = 100 }));
        }
    }

    private void BuildCompare()
    {
        void Sync(ScrollViewer from, ScrollViewer to)
        {
            if (syncing || !compareVisible || to.ActualWidth == 0) return;
            syncing = true;
            try
            {
                if (Math.Abs(zoomLevel.Value - from.ZoomFactor) > .01) zoomLevel.Value = from.ZoomFactor;
                if (Math.Abs(from.HorizontalOffset - to.HorizontalOffset) < 1 && Math.Abs(from.VerticalOffset - to.VerticalOffset) < 1 &&
                    Math.Abs(from.ZoomFactor - to.ZoomFactor) < .001) return;
                to.ChangeView(from.HorizontalOffset, from.VerticalOffset, from.ZoomFactor, true);
            }
            finally { syncing = false; }
        }
        original.View.ViewChanged += (_, _) => Sync(original.View, fitted.View);
        fitted.View.ViewChanged += (_, _) => Sync(fitted.View, original.View);
        WirePan(original);
        WirePan(fitted);
        AutomationProperties.SetName(zoomLevel, "Linked preview zoom");
        zoomLevel.ValueChanged += (_, _) =>
        {
            if (!syncing && Math.Abs(zoomLevel.Value - original.View.ZoomFactor) > .01)
                original.View.ChangeView(null, null, (float)zoomLevel.Value, true);
        };
        var zoom = new Button { Content = "Reset" };
        zoom.Click += (_, _) => original.View.ChangeView(0, 0, 1);
        Button Step(string text, int delta) => Command(text, () => rows.Length == 0 ? Task.CompletedTask :
            SelectAsync(Math.Clamp(selected + delta, 0, rows.Length - 1)));
        sampleTitle.VerticalAlignment = VerticalAlignment.Center;
        position.ValueChanged += (_, _) => sampleTitle.Text = $"{position.Value:0}%";
        viewSample.Click += async (_, _) => await GuardAsync(() => RunAsync(CompareAsync));
        copy.Click += async (_, _) => await GuardAsync(() =>
        {
            if (SelectedFile?.Output is string path)
            {
                var package = new DataPackage();
                package.SetText(path);
                Clipboard.SetContent(package);
                Notify("Output path copied.", InfoBarSeverity.Success);
            }
            return Task.CompletedTask;
        });
        var top = Row(Step("Previous", -1), compareTitle, Step("Next", 1));
        var footer = new StackPanel { Spacing = 6, Children = {
            compareSavings, quotaUse, Row(Bar(sampleTitle, page, position, viewSample), Caption(""), Bar(showCopy, relayCopy, copy))
        }};
        compareBody.Content = Vertical(top, Split(original.Body, fitted.Body), footer);
        AddPage("Compare", "\uE8AF", compareBody, async () =>
        {
            compareVisible = true;
            if (busy) { Notify("Return to Queue to see progress or cancel."); return; }
            await RunAsync(CompareAsync);
        }, Bar(ActionButton("Queue", () => { GoTo(0); return Task.CompletedTask; }), zoomLevel, zoom, Command("Fit selected", () => FitAsync(true), true)));
    }

    private async Task CompareAsync()
    {
        syncing = true;
        try
        {
            zoomLevel.Value = 1;
            foreach (var viewer in new[] { original, fitted })
            {
                viewer.Image.Source = null;
                viewer.View.ChangeView(0, 0, 1, true);
                viewer.Description.Text = "Choose files in Queue.";
            }
            var file = SelectedFile;
            quotaUse.Visibility = ShowIf(file?.After != null);
            compareSavings.Text = "";
            if (file is { After: ulong after, Target: ulong target })
            {
                quotaUse.Value = (double)after / target;
                compareSavings.Text = $"{Reduction(file)} saved · {target - after:N0} bytes below the limit · {file.Details}";
            }
            compareTitle.Text = file?.Name ?? "No file selected";
            page.Visibility = ShowIf(file?.Kind == "Pdf");
            position.Visibility = ShowIf(file?.Kind == "Video");
            viewSample.Visibility = ShowIf(file?.Kind is "Video" or "Pdf");
            sampleTitle.Text = file?.Kind switch { "Video" => $"{position.Value:0}%", "Pdf" => $"Page (of {page.Maximum:0})", _ => "Drag to pan both views." };
            if (file == null) return;
            async Task Draw(Viewer viewer, bool saved)
            {
                viewer.Description.Text = "Loading…";
                try
                {
                    var data = await PreviewAsync(saved);
                    viewer.Image.Source = await BitmapAsync(data);
                    if (!saved && file.Kind == "Pdf") page.Maximum = data.GetProperty("pages").GetUInt32();
                    viewer.Description.Text = $"{data.GetProperty("description").GetString()} · {(saved ? file.After : file.Before):N0} bytes";
                    if (saved) viewer.Description.Text += $"\n{file.Details}\n{file.Output}";
                }
                catch (PreviewException error) { viewer.Description.Text = error.Message; }
            }
            await Draw(original, false);
            if (file.Output != null) await Draw(fitted, true);
            else fitted.Description.Text = file.Error ?? "Choose Fit selected to make a new copy.";
        }
        finally { syncing = false; }
    }
}
