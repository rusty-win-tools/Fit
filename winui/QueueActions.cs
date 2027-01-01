using System.Diagnostics;
using System.Text.Json;
using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Windows.ApplicationModel.DataTransfer;
using Windows.Foundation;
using Windows.Storage;
using Windows.System;
using Windows.UI.Core;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private readonly Button fitQueue = new() { Content = "Fit & save", IsEnabled = false };
    private readonly Button fitSelected = new() { Content = "Fit selected", IsEnabled = false };
    private readonly Button showSelected = new() { Content = "Show file", IsEnabled = false };
    private readonly Button showCopy = new() { Content = "Show copy", IsEnabled = false };
    private readonly Button relayButton = new() { Content = "Open in Relay…", IsEnabled = false };
    private readonly Button relayCopy = new() { Content = "Relay…", IsEnabled = false };
    private readonly Button forgetRelay = new() { Content = "Forget Relay location", IsEnabled = false };
    private readonly ProgressBar queueProgress = new() { Maximum = 1, Visibility = Visibility.Collapsed };
    private readonly ProgressBar quotaUse = new() { Maximum = 1, Visibility = Visibility.Collapsed };
    private readonly Slider zoomLevel = new() { Minimum = 1, Maximum = 10, StepFrequency = .1, Width = 116, Value = 1 };
    private readonly TextBlock compareSavings = Note("");
    private string? relayLocation;

    private static string KindHint(string? kind) => kind switch
    {
        "Pdf" => "Fit tries to keep the original text and graphics before considering image pages.",
        "Video" => "H.264 MP4 with AAC when audio is present. Extra tracks and subtitles may not survive.",
        _ => "PNG or JPEG. JPEG fills transparent areas with white. Re-encoding can remove metadata."
    };

    private static string Reduction(ulong before, ulong after) =>
        before > 0 ? $"{1 - (double)after / before:P1}" : "—";

    private void ConnectQueueInput()
    {
        AutomationProperties.SetName(queueProgress, "Files completed");
        AutomationProperties.SetName(quotaUse, "Fraction of the file-size limit used");
        fitQueue.Style = StyleFor("AccentButtonStyle");
        fitQueue.Click += async (_, _) => await GuardAsync(() => RunAsync(() => FitAsync(false)));
        fitSelected.Click += async (_, _) => await GuardAsync(() => RunAsync(() => FitAsync(true)));
        relayButton.Click += async (_, _) => await GuardAsync(() => RunAsync(() => ReviewRelayAsync(null)));
        relayCopy.Click += async (_, _) => await GuardAsync(() => RunAsync(() => ReviewRelayAsync(selected)));
        foreach (var button in new[] { showCopy, showSelected })
            button.Click += async (_, _) => await GuardAsync(() => RunAsync(() => ShowFileAsync(selected)));
        Root.PreviewKeyDown += FitKey;
        PageSurface.AllowDrop = true;
        PageSurface.DragOver += (_, e) =>
        {
            e.AcceptedOperation = !busy && e.DataView.Contains(StandardDataFormats.StorageItems)
                ? DataPackageOperation.Copy : DataPackageOperation.None;
            e.Handled = true;
        };
        PageSurface.Drop += async (_, e) =>
        {
            e.Handled = true;
            if (busy || !e.DataView.Contains(StandardDataFormats.StorageItems)) return;
            var deferral = e.GetDeferral();
            try
            {
                await GuardAsync(() => RunAsync(async () =>
                {
                    var items = await e.DataView.GetStorageItemsAsync();
                    if (items.Any(item => item is not StorageFile)) throw new InvalidOperationException("Drop individual files, not folders.");
                    await AddFilesAsync(items.Select(item => item.Path).ToArray());
                }));
            }
            finally { deferral.Complete(); }
        };
    }

    private async void FitKey(object sender, KeyRoutedEventArgs e)
    {
        if (hostClosing || hostDialog || hostCheckingClose) return;
        if (e.Key == VirtualKey.Escape)
        {
            if (busy && stop.Visibility == Visibility.Visible) cancel = true;
            else if (!busy && hostIndex != 0) GoTo(0);
            else return;
            e.Handled = true;
            return;
        }
        static bool Down(VirtualKey key) =>
            (InputKeyboardSource.GetKeyStateForCurrentThread(key) & CoreVirtualKeyStates.Down) != 0;
        if (busy || Down(VirtualKey.Menu) || Down(VirtualKey.Shift)) return;
        Func<Task>? command = null;
        if (Down(VirtualKey.Control))
            command = e.Key switch
            {
                VirtualKey.O => AddAsync,
                VirtualKey.Enter when hostIndex == 0 && rows.Length > 0 => () => FitAsync(false),
                _ => null
            };
        else if (hostIndex == 0 && e.Key == VirtualKey.Delete && SelectedFile != null &&
            FocusManager.GetFocusedElement(Root.XamlRoot) is not (TextBox or NumberBox or ComboBox))
            command = () => RemoveAsync(selected);
        if (command == null) return;
        e.Handled = true;
        await GuardAsync(() => RunAsync(command));
    }

    private async Task RemoveAsync(int index)
    {
        if (index < 0 || index >= rows.Length) return;
        await UpdateAsync(await CallAsync(new { op = "remove", index }), index);
    }

    private MenuFlyout FileMenu(int index)
    {
        var menu = new MenuFlyout();
        void Add(string label, Func<Task> action)
        {
            var item = new MenuFlyoutItem { Text = label };
            item.Click += async (_, _) =>
            {
                if (!busy) await GuardAsync(action);
            };
            menu.Items.Add(item);
        }
        Add("Compare", async () =>
        {
            await RunAsync(() => SelectAsync(index));
            GoTo(1);
        });
        Add(rows[index].Error != null ? "Retry this file" : "Fit this file", () => RunAsync(async () =>
        {
            await SelectAsync(index);
            await FitAsync(true);
        }));
        Add("Show in Explorer", () => RunAsync(() => ShowFileAsync(index)));
        if (rows[index].Output != null)
            Add("Open copy in Relay…", () => RunAsync(() => ReviewRelayAsync(index)));
        menu.Items.Add(new MenuFlyoutSeparator());
        Add("Remove from list", () => RunAsync(() => RemoveAsync(index)));
        return menu;
    }

    private async Task ShowFileAsync(int index)
    {
        if (index < 0 || index >= rows.Length) return;
        var row = rows[index];
        var file = await StorageFile.GetFileFromPathAsync(row.Output ?? row.Path);
        var options = new FolderLauncherOptions();
        options.ItemsToSelect.Add(file);
        if (!await Launcher.LaunchFolderAsync(await file.GetParentAsync(), options))
            throw new InvalidOperationException("Cannot show this file in Explorer.");
    }

    private static void WirePan(Viewer pane)
    {
        uint? pointer = null;
        Point anchor = default;
        double x = 0, y = 0;
        pane.Image.PointerPressed += (_, args) =>
        {
            var p = args.GetCurrentPoint(pane.View);
            if (!p.Properties.IsLeftButtonPressed || !pane.Image.CapturePointer(args.Pointer)) return;
            pointer = args.Pointer.PointerId;
            anchor = p.Position;
            x = pane.View.HorizontalOffset;
            y = pane.View.VerticalOffset;
            args.Handled = true;
        };
        pane.Image.PointerMoved += (_, args) =>
        {
            if (pointer != args.Pointer.PointerId) return;
            var point = args.GetCurrentPoint(pane.View).Position;
            pane.View.ChangeView(x + anchor.X - point.X, y + anchor.Y - point.Y, null, true);
        };
        pane.Image.PointerReleased += (_, args) =>
        {
            if (pointer == args.Pointer.PointerId) pane.Image.ReleasePointerCapture(args.Pointer);
        };
        pane.Image.PointerCaptureLost += (_, _) => pointer = null;
        pane.Image.DoubleTapped += (_, _) => pane.View.ChangeView(0, 0, pane.View.ZoomFactor > 1 ? 1 : 3);
    }

    private async Task ReviewRelayAsync(int? only)
    {
        if (hostDialog) return;
        var choices = Enumerable.Range(0, rows.Length)
            .Where(i => rows[i].Output != null && (!only.HasValue || only == i)).ToArray();
        if (choices.Length == 0) { Notify("Fit and save a copy first."); return; }
        string? executable = relayLocation ?? (await CallAsync(new { op = "locate_relay" })).GetProperty("path").GetString();
        var location = Note(executable ?? "Choose a trusted local Relay.exe or RustyRelay.exe.");
        var statement = Note("I trust the Relay application shown here.");
        statement.IsTextSelectionEnabled = false;
        var trust = new CheckBox { Content = statement };
        var list = new StackPanel { Spacing = 6 };
        var checks = new List<(CheckBox Box, int Index)>();
        var dialog = new ContentDialog
        {
            XamlRoot = Root.XamlRoot, RequestedTheme = Root.RequestedTheme, Title = "Open fitted copies in Relay?", PrimaryButtonText = "Open in Relay",
            CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Close
        };
        int[] Checked() => checks.Where(c => c.Box.IsChecked == true).Select(c => c.Index).ToArray();
        void Update()
        {
            int count = Checked().Length;
            dialog.IsPrimaryButtonEnabled = count is > 0 and <= 64 && executable != null && trust.IsChecked == true;
            dialog.PrimaryButtonText = $"Open in Relay ({count})";
        }
        foreach (int index in choices)
        {
            var file = rows[index];
            var label = Note(file.Output ?? "");
            label.IsTextSelectionEnabled = false;
            var box = new CheckBox { Content = RustyUi.Cells((label, 2.4), (RustyUi.Cell($"{file.After:N0} B", true), 1)),
                IsChecked = only == index || selected == index, HorizontalAlignment = HorizontalAlignment.Stretch,
                HorizontalContentAlignment = HorizontalAlignment.Stretch };
            AutomationProperties.SetName(box, $"{file.Output}, {file.After:N0} bytes");
            box.Checked += (_, _) => Update();
            box.Unchecked += (_, _) => Update();
            checks.Add((box, index));
            list.Children.Add(box);
        }
        var browse = ActionButton("Choose Relay…", async () =>
        {
            if (await OpenFileAsync(".exe") is not string file) return;
            executable = location.Text = file;
            trust.IsChecked = false;
            Update();
        });
        trust.Checked += (_, _) => Update();
        trust.Unchecked += (_, _) => Update();
        dialog.Content = new ScrollViewer { MaxHeight = 440, Content = new StackPanel { Spacing = 10, Children =
        {
            Note("Only checked copies (up to 64) will be queued. You still need to choose Send inside Relay."),
            RustyUi.Inset(new ScrollViewer { Content = list, MaxHeight = 185 }),
            Heading("Relay application"), location, browse, trust
        }}};
        Update();
        hostDialog = true;
        try
        {
            if (await dialog.ShowAsync() != ContentDialogResult.Primary) return;
        }
        finally { hostDialog = false; }
        if (executable == null || trust.IsChecked != true) return;
        var indices = Checked();
        var plan = await CallAsync(new { op = "prepare_relay", executable, indices });
        string[] approved = plan.GetProperty("paths").Deserialize<string[]>() ?? [];
        if (plan.GetProperty("executable").GetString() != executable || approved.Length == 0 ||
            !approved.SequenceEqual(indices.Select(i => rows[i].Output)))
            throw new InvalidOperationException("The selection changed. Review the fitted copies again.");
        var start = new ProcessStartInfo(executable) { UseShellExecute = false, WorkingDirectory = Path.GetDirectoryName(executable) };
        foreach (string path in approved) start.ArgumentList.Add(path);
        using var relay = Process.Start(start) ?? throw new InvalidOperationException("Could not start Relay.");
        relayLocation = executable;
        forgetRelay.IsEnabled = true;
        Notify("Opened Relay. Nothing has been sent by Fit.", InfoBarSeverity.Success);
    }

    private void BuildGuide()
    {
        Grid Shortcut(string key, string action) => RustyUi.Cells((RustyUi.Badge(key), 1), (Note(action), 1.9));
        var queue = Section(Heading("Queue shortcuts"), Shortcut("Ctrl+O", "Add up to 128 files"),
            Shortcut("Ctrl+Enter", "Review pending files"), Shortcut("Esc", "Cancel or return to Queue"),
            Shortcut("Delete", "Remove a row, not the file"), Note("Double-click to compare, or right-click for actions."));
        var limit = Section(Heading("One limit per file"),
            Note("Use whole bytes, KiB (1,024 bytes) or MB (1,000,000 bytes). KiB and MB allow up to ten decimals. Fractional bytes round down."),
            Note("Already-small files are copied with metadata. Every copy is measured and must fit. Change the limit or folder to fit the queue again. Fit selected always creates another copy."));
        Border Format(string name, string size, string notes) =>
            Section(Row(Heading(name), new Grid(), RustyUi.Badge(size)), Note(notes));
        var formats = RustyUi.Tiles(new[]
        {
            Format("Photos", "256 MiB", "Still JPEG, PNG, BMP or WebP up to 64 megapixels. Non-JPEG images try lossless PNG first. JPEG quality and resolution can be reduced. Transparency is filled white and metadata can be lost."),
            Format("PDFs", "512 MiB", "Fit first tries to repack streams in files up to 128 MiB. Optional image pages lose text, links, forms, accessibility and attachments. Any rewrite invalidates digital signatures."),
            Format("Videos", "32 GiB", "Windows codecs encode H.264 MP4 with AAC if audio is present. Extra tracks, HDR, metadata or subtitles can be lost. Codec availability depends on your PC.")
        }, 228, 3);
        var sharing = Section(Heading("Sharing"), Note("Open in Relay checks that saved copies still match the fitted files. Confirm the output paths and your trusted local application. The path to Relay is remembered only until Fit closes. Sending is a separate action in Relay."));
        var body = new StackPanel { Spacing = 12, Padding = new Thickness(0, 0, 6, 0),
            Children = { RustyUi.Pair(limit, queue, 665), formats, sharing } };
        forgetRelay.Click += (_, _) => { relayLocation = null; forgetRelay.IsEnabled = false; Notify("Relay location forgotten."); };
        AddPage("How it works", "\uE946", new ScrollViewer { Content = body },
            () => { compareVisible = false; return Task.CompletedTask; }, forgetRelay);
    }
}
