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
    private readonly ComboBox units = new() { ItemsSource = new[] { "bytes", "KiB", "MB" }, SelectedIndex = 2, HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly TextBox amount = new() { Text = "1", MaxLength = 32, MinWidth = 0 };
    private readonly TextBlock bytes = Note("1,000,000 bytes per file");
    private readonly TextBlock destination = Note("Beside each original");
    private readonly CheckBox flatten = new() { Content = "Allow PDF image pages", IsChecked = false };
    private readonly ListView files = new() { SelectionMode = ListViewSelectionMode.Single };
    private readonly List<(TextBlock State, TextBlock Output, TextBlock Saved)> rowStates = [];
    private readonly Grid activeQueue = new() { Visibility = Visibility.Collapsed };
    private readonly Border queueEmpty = RustyUi.Empty("\uE8FD", "Drop files to fit",
        "Add up to 128 local photos, PDFs or videos. Choose a limit for each file, then review the batch before saving new copies.");
    private readonly Border filePaths = new() { Visibility = Visibility.Collapsed };
    private readonly TextBlock listTitle = Heading("");
    private readonly TextBlock detail = Note("");
    private readonly Image thumbnail = new() { Width = 92, Height = 76, Stretch = Stretch.Uniform };
    private readonly TextBlock originalPath = Note("");
    private readonly TextBlock outputPath = Note("");
    private readonly ProgressRing working = new() { IsActive = false, Width = 22, Height = 22 };
    private readonly TextBlock progress = Caption("Each output is measured before saving.");
    private readonly Button stop = new() { Content = "Cancel", Visibility = Visibility.Collapsed };
    private readonly ContentControl queueBody = StretchContent();
    private readonly ContentControl compareBody = StretchContent();
    private readonly Grid compareFiles = new() { Visibility = Visibility.Collapsed };
    private readonly Border compareEmpty = RustyUi.Empty("\uE8AF", "Select a file in Queue",
        "Drop a file here to add it to the queue. Save a fitted copy to compare both versions at the same zoom.");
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

    private static Border Section(params UIElement[] items)
    {
        var panel = new StackPanel { Spacing = 8 };
        foreach (var item in items) panel.Children.Add(item);
        return Card(panel);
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

    private static Grid Split(FrameworkElement first, FrameworkElement second, bool settings = false)
    {
        var grid = new Grid();
        grid.ColumnDefinitions.Add(new ColumnDefinition());
        grid.ColumnDefinitions.Add(new ColumnDefinition());
        grid.RowDefinitions.Add(new RowDefinition());
        grid.RowDefinitions.Add(new RowDefinition());
        grid.Children.Add(first);
        grid.Children.Add(second);
        void Fit()
        {
            bool show = second.Visibility == Visibility.Visible;
            bool stack = show && grid.ActualWidth < 680 && (settings || grid.ActualHeight > grid.ActualWidth);
            grid.ColumnSpacing = show && !stack ? 12 : 0;
            grid.RowSpacing = stack ? 12 : 0;
            Grid.SetRow(second, stack ? 1 : 0);
            Grid.SetColumn(second, stack ? 0 : 1);
            grid.ColumnDefinitions[1].Width = stack || !show ? new GridLength(0) :
                settings ? new GridLength(Math.Clamp(grid.ActualWidth * .31, 276, 324)) : new GridLength(1, GridUnitType.Star);
            grid.RowDefinitions[1].Height = stack ? new GridLength(settings ? .65 : 1, GridUnitType.Star) : new GridLength(0);
        }
        Fit();
        second.RegisterPropertyChangedCallback(UIElement.VisibilityProperty, (_, _) => Fit());
        grid.SizeChanged += (_, _) => Fit();
        return grid;
    }

    private static Grid QueueColumns(FrameworkElement file, TextBlock before, TextBlock after, TextBlock saved, bool header = false)
    {
        var row = RustyUi.Cells((file, 2.4), (before, 1.65), (after, 1.65), (saved, 1));
        row.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        row.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        row.SizeChanged += (_, e) =>
        {
            bool compact = e.NewSize.Width < 515;
            row.ColumnDefinitions[0].Width = compact ? new GridLength(0) : new GridLength(2.4, GridUnitType.Star);
            Grid.SetColumnSpan(file, compact ? 4 : 1);
            file.Visibility = ShowIf(!compact || !header);
            Grid.SetRow(before, compact && !header ? 1 : 0);
            Grid.SetRow(after, Grid.GetRow(before));
            Grid.SetRow(saved, Grid.GetRow(before));
        };
        return row;
    }

    private void ShowRow(int index, string state, ulong? size)
    {
        var cells = rowStates[index];
        cells.State.Text = state;
        cells.Output.Text = size?.ToString("N0") ?? "—";
        cells.Saved.Text = size is ulong after ? Reduction(rows[index].Before, after) : "—";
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
        ToolTipService.SetToolTip(beside, "Save beside each original");
        filePaths.Child = Section(Heading("Original"), originalPath, Heading("Last copy"), outputPath, relayButton);
        var rail = new StackPanel { Spacing = 12, Children =
        {
            Section(preset, RustyUi.Cells((amount, 1.3), (units, 1)), RustyUi.Inset(bytes),
                Note("KiB = 1,024 bytes. MB = 1,000,000 bytes. Use a decimal point. Fractional bytes round down.")),
            Section(Heading("Save to"), destination, RustyUi.Toolbar(browse, beside)),
            Section(Heading("PDF settings"), flatten, Note("Fallback only. Image pages lose searchable text, forms and links. Rewriting a PDF invalidates digital signatures.")),
            filePaths
        }};
        var remove = Command("Remove", () => RemoveAsync(selected));
        var clear = Command("Clear list", async () => await UpdateAsync(await CallAsync(new { op = "clear" }), -1));
        ToolTipService.SetToolTip(remove, "Remove the selected row (Delete)");
        listTitle.TextTrimming = TextTrimming.CharacterEllipsis;
        var columns = RustyUi.Inset(QueueColumns(Caption("File"), RustyUi.Cell("Original (B)", true, true),
            RustyUi.Cell("Copy (B)", true, true), RustyUi.Cell("Saved", true, true), header: true));
        columns.Padding = new Thickness(10, 5, 14, 5);
        var table = new StackPanel { Spacing = 8, Children =
        {
            Row(new FontIcon { Glyph = "\uE8FD", FontSize = 16 }, listTitle, RustyUi.Toolbar(remove, clear)), columns
        }};
        var compare = new Button { Content = "Compare" };
        compare.Click += (_, _) => GoTo(1);
        var description = new ScrollViewer { Content = detail, MaxHeight = 88 };
        var commands = new StackPanel { Spacing = 6, Children = { compare, showSelected } };
        var selection = RustyUi.Inset(Row(thumbnail, description, commands));
        activeQueue.SizeChanged += (_, e) =>
        {
            bool compact = e.NewSize.Height < 322;
            thumbnail.Visibility = ShowIf(!compact);
            description.MaxHeight = compact ? 42 : 88;
            commands.Orientation = compact ? Orientation.Horizontal : Orientation.Vertical;
            selection.Padding = compact ? new Thickness(6) : new Thickness(12, 10, 12, 10);
        };
        files.SelectionChanged += async (_, _) =>
        {
            if (busy || files.SelectedIndex < 0) return;
            await GuardAsync(() => RunAsync(() => SelectAsync(files.SelectedIndex)));
        };
        files.DoubleTapped += (_, _) => { if (!busy && SelectedFile != null) GoTo(1); };
        var list = Card(Vertical(table, files, selection));
        list.Padding = new Thickness(12);
        activeQueue.Children.Add(list);
        queueEmpty.MaxWidth = 460;
        queueEmpty.VerticalAlignment = VerticalAlignment.Center;
        var workspace = new Grid { Children = { queueEmpty, activeQueue } };
        queueBody.Content = Split(workspace, new ScrollViewer { Content = rail, Padding = new Thickness(0, 0, 6, 0) }, settings: true);
        stop.Click += (_, _) => cancel = true;
        ToolTipService.SetToolTip(stop, "Stop after the current operation (Esc)");
        progress.VerticalAlignment = VerticalAlignment.Center;
        progress.TextWrapping = TextWrapping.Wrap;
        progress.TextTrimming = TextTrimming.None;
        var body = new Grid { RowSpacing = 8 };
        body.RowDefinitions.Add(new RowDefinition());
        body.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        var status = new StackPanel { Spacing = 5, Children = { Row(working, progress, stop), queueProgress } };
        Grid.SetRow(status, 1);
        body.Children.Add(queueBody);
        body.Children.Add(status);
        var add = Command("Add files", AddAsync);
        ToolTipService.SetToolTip(add, "Add files (Ctrl+O)");
        ToolTipService.SetToolTip(fitQueue, "Review pending files before saving (Ctrl+Enter)");
        AddPage("Queue", "\uE8FD", body, () => { compareVisible = false; return Task.CompletedTask; },
            RustyUi.Toolbar(add, fitSelected, fitQueue));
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
                    rowStates[i].State.Text = file.Error != null ? "Failed" : file.After.HasValue
                        ? needsFit ? "New target" : "Saved"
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
        activeQueue.Visibility = filePaths.Visibility = ShowIf(rows.Length > 0);
        queueEmpty.Visibility = ShowIf(rows.Length == 0);
        for (int i = 0; i < rows.Length; i++)
        {
            var file = rows[i];
            var state = RustyUi.Cell("", muted: true);
            var output = RustyUi.Cell("", true);
            var saved = RustyUi.Cell("", true);
            rowStates.Add((state, output, saved));
            ShowRow(i, file.Error != null ? "Failed" : file.After.HasValue ? "Saved" : "Ready", file.After);
            var name = new StackPanel { Spacing = 2, Children =
            {
                RustyUi.Cell(file.Name), RustyUi.Toolbar(Caption(file.Kind ?? "Unsupported"), state)
            }};
            var line = QueueColumns(name, RustyUi.Cell($"{file.Before:N0}", true), output, saved);
            var item = new ListViewItem { Style = StyleFor("ResultItem"), Padding = new Thickness(10, 5, 14, 5), Content = line };
            item.ContextFlyout = FileMenu(i);
            ToolTipService.SetToolTip(item, file.Path);
            files.Items.Add(item);
        }
        listTitle.Text = $"{rows.Length} files · {rows.Count(f => f.Output != null)} saved · {rows.Count(f => f.Error != null)} failed";
        ToolTipService.SetToolTip(listTitle, listTitle.Text);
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
        showSelected.Content = SelectedFile?.Output != null ? "Show copy" : "Show file";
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
                {
                    int index = row[0].GetInt32();
                    if (row[1].ValueKind == JsonValueKind.Number) ShowRow(index, "Saved", row[1].GetUInt64());
                    else ShowRow(index, "Failed", rows[index].After);
                }
            if (result.TryGetProperty("index", out var active) && active.ValueKind == JsonValueKind.Number)
            {
                rowStates[active.GetInt32()].State.Text = "Working…";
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
        public readonly TextBlock Size = RustyUi.Cell("", true);
        public Border Body { get; }

        public Viewer(string title)
        {
            AutomationProperties.SetName(Image, title);
            AutomationProperties.SetName(View, title + ", linked zoom");
            View.Content = Image;
            View.SizeChanged += (_, _) => { Image.Width = View.ActualWidth; Image.Height = View.ActualHeight; };
            var preview = RustyUi.Inset(View);
            preview.Padding = new Thickness(0);
            var text = new ScrollViewer { Content = Description, Height = 56 };
            Body = Card(Vertical(RustyUi.Cells((Heading(title), 1), (Size, 1.3)), preview, text));
            Body.Padding = new Thickness(12);
            Body.SizeChanged += (_, e) => text.Height = e.NewSize.Height < 264 ? 32 : 56;
        }
    }

    private void BuildCompare()
    {
        void Sync(ScrollViewer from, ScrollViewer to)
        {
            if (syncing || !compareVisible) return;
            syncing = true;
            try
            {
                if (Math.Abs(zoomLevel.Value - from.ZoomFactor) > .01) zoomLevel.Value = from.ZoomFactor;
                if (fitted.Body.Visibility != Visibility.Visible || to.ActualWidth == 0) return;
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
        var zoom = new Button { Content = "Reset zoom" };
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
        compareTitle.TextAlignment = TextAlignment.Center;
        var top = Row(Step("Previous", -1), compareTitle, Step("Next", 1));
        var samples = RustyUi.Toolbar(sampleTitle, page, position, viewSample);
        var actions = RustyUi.Toolbar(showCopy, relayCopy, copy);
        actions.HorizontalAlignment = HorizontalAlignment.Right;
        var footer = new StackPanel { Spacing = 8, Children =
        {
            new ScrollViewer { Content = compareSavings, MaxHeight = 72 }, quotaUse, RustyUi.Pair(samples, actions, 698)
        }};
        compareFiles.Children.Add(Vertical(top, Split(original.Body, fitted.Body), footer));
        compareEmpty.MaxWidth = 470;
        compareEmpty.VerticalAlignment = VerticalAlignment.Center;
        compareBody.Content = new Grid { Children = { compareFiles, compareEmpty } };
        AddPage("Compare", "\uE8AF", compareBody, async () =>
        {
            compareVisible = true;
            if (busy) { Notify("Return to Queue to see progress or cancel."); return; }
            await RunAsync(CompareAsync);
        }, RustyUi.Toolbar(ActionButton("Queue", () => { GoTo(0); return Task.CompletedTask; }), zoomLevel, zoom,
            Command("Fit selected", () => FitAsync(true), true)));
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
                viewer.Size.Text = viewer.Description.Text = "";
            }
            var file = SelectedFile;
            compareEmpty.Visibility = ShowIf(file == null);
            compareFiles.Visibility = ShowIf(file != null);
            fitted.Body.Visibility = ShowIf(file?.Output != null);
            quotaUse.Visibility = ShowIf(file?.After != null);
            compareSavings.Text = file?.Error ?? "Choose Fit selected to create a copy for comparison.";
            if (file is { After: ulong after, Target: ulong target })
            {
                quotaUse.Value = (double)after / target;
                ToolTipService.SetToolTip(quotaUse, $"{quotaUse.Value:P1} of the saved limit used");
                compareSavings.Text = $"{Reduction(file.Before, after)} saved · {target - after:N0} bytes below the {target:N0}-byte limit · {file.Details}";
            }
            compareTitle.Text = file == null ? "" : $"{selected + 1}/{rows.Length} · {file.Name}";
            ToolTipService.SetToolTip(compareTitle, file?.Path);
            page.Visibility = ShowIf(file?.Kind == "Pdf");
            position.Visibility = ShowIf(file?.Kind == "Video");
            viewSample.Visibility = ShowIf(file?.Kind is "Video" or "Pdf");
            sampleTitle.Text = file?.Kind switch
            {
                "Video" => $"{position.Value:0}%",
                "Pdf" => $"Page (of {page.Maximum:0})",
                _ => file?.Output == null ? "Double-click to zoom." : "Drag to pan both views."
            };
            if (file == null) return;
            async Task Draw(Viewer viewer, bool saved)
            {
                viewer.Description.Text = "Loading…";
                viewer.Size.Text = $"{(saved ? file.After : file.Before):N0} bytes";
                try
                {
                    var data = await PreviewAsync(saved);
                    viewer.Image.Source = await BitmapAsync(data);
                    if (!saved && file.Kind == "Pdf")
                    {
                        page.Maximum = data.GetProperty("pages").GetUInt32();
                        sampleTitle.Text = $"Page (of {page.Maximum:0})";
                    }
                    viewer.Description.Text = $"{data.GetProperty("description").GetString()}\n{(saved ? file.Output : file.Path)}";
                }
                catch (PreviewException error) { viewer.Description.Text = error.Message; }
            }
            await Draw(original, false);
            if (file.Output != null) await Draw(fitted, true);
        }
        finally { syncing = false; }
    }
}
