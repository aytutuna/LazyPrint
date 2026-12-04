using System.Collections.ObjectModel;
using System.ComponentModel;
using LazyPrint.App.Printing;
using LazyPrint.App.Services;
using LazyPrint.App.State;
using LazyPrint.Core;

namespace LazyPrint.App;

/// <summary>
/// What the window shows and does: the settings, the printers, the documents and the jobs. The state itself is the Rust
/// state machine's, run by <see cref="StateHost"/>; this follows its snapshot and turns the window's calls into its actions.
/// Split into partial files by feature, as in Lazy Scan. The system is reached only through the interfaces it is given, so
/// the tests pass stand-ins.
/// </summary>
public sealed partial class AppViewModel : INotifyPropertyChanged
{
    public event PropertyChangedEventHandler? PropertyChanged;

    private readonly IPrinterSystem _printerSystem;
    private readonly ISystemDiagnostics _system;
    private readonly INetworkPrinters? _networkPrinters;
    private readonly string? _logDirectory;
    private readonly string _directory;
    private readonly StateHost _host;
    private readonly SynchronizationContext? _context;

    private StateSnapshot S => _host.Snapshot;

    /// <summary>The clock a failed capabilities read waits on before it is asked again (tests move it).</summary>
    internal Func<DateTimeOffset> Now
    {
        get => _host.Now;
        set => _host.Now = value;
    }

    // MARK: Published state

    /// <summary>
    /// The settings the window edits. The window changes the object and calls <see cref="SettingsEdited"/>; when the core
    /// changes them itself (a task, a printer's own choices) the object is replaced.
    /// </summary>
    public PrintSettings Settings { get; private set; }

    /// <summary>The task in use; null until one is.</summary>
    public PrintTask? SelectedTask => S.Task;

    /// <summary>The built-in preset applied last while the settings still have its options; null once any of them changed.</summary>
    public PrintTask? CurrentTask => S.CurrentTask;

    /// <summary>The presets the user saved, in the order saved (presets.json).</summary>
    public IReadOnlyList<UserPreset> Presets => S.UserPresets;

    /// <summary>The user preset applied last; it is checked in the Preset menu while the settings still have its options (<see cref="IsCurrent"/>).</summary>
    public string? AppliedPreset => S.AppliedPreset;

    /// <summary>There were no saved settings when the app started.</summary>
    public bool IsFirstRun { get; }

    /// <summary>The documents to print, in order; their pages run on as one.</summary>
    public ObservableCollection<LoadedDocument> Documents { get; } = [];

    /// <summary>This session's jobs, newest first.</summary>
    public ObservableCollection<JobRecord> Jobs { get; } = [];

    /// <summary>A job is being prepared or printed; the task menu waits, the settings do not.</summary>
    public bool IsBusy => S.IsBusy;

    /// <summary>Files are being opened; Print waits for them.</summary>
    public bool IsAddingFiles => S.IsAddingFiles;

    /// <summary>The page range as typed ("1-3, 5"); empty is every page.</summary>
    public string PageRangeText => S.PageRange;

    /// <summary>The sentence the status line shortens; the whole of it is the line's name for screen readers.</summary>
    public string StatusMessage =>
        S.StatusAccessible == PrintText.Printed && S.Jobs.FirstOrDefault() is { } last && _host.WasUnconfirmed(last.Id)
            ? PrintText.SentStatus
            : S.StatusAccessible;

    public string? ErrorMessage => S.Error?.Detail;

    /// <summary>The error bar's title: what is wrong ("Out of paper"), or what could not be done.</summary>
    public string? ErrorTitle => S.Error?.Title;

    /// <summary>The error is about reaching a printer, so the error bar offers the troubleshooter.</summary>
    public bool ErrorSuggestsTroubleshooter => S.Error?.SuggestsTroubleshooter ?? false;

    /// <summary>The error bar is showing a notice, not a failure: it gets the info glyph.</summary>
    public bool ErrorIsNotice => S.Error?.IsNotice ?? false;

    /// <summary>The success bar's sentence after a job went out ("Sent 3 sheets to HP LaserJet"); null hides the bar.</summary>
    public string? SentMessage => S.SentMessage;

    /// <param name="demo">What the demo printer is like; the demo printer in <paramref name="sheets"/> shares it.</param>
    /// <param name="network">Printers on the network; without it only the spooler's queues are listed.</param>
    /// <param name="logDirectory">Where printers.txt is written; null writes no log.</param>
    public AppViewModel(IPrinterSystem printerSystem, IDocumentLoader loader, ISheetPrinter sheets, ISystemDiagnostics system,
                        string? settingsDirectory = null, DemoPrinterState? demo = null, INetworkPrinters? network = null,
                        string? logDirectory = null)
    {
        Demo = demo ?? new DemoPrinterState();
        _printerSystem = printerSystem;
        _system = system;
        _networkPrinters = network;
        _logDirectory = logDirectory;
        _directory = settingsDirectory ?? StoreFiles.DefaultDirectory;
        _context = SynchronizationContext.Current;
        _host = new StateHost(printerSystem, loader, sheets, system, _directory, _context, Demo, network);
        IsFirstRun = _host.Act(core => core.IsFirstRun());
        Settings = _adopted = S.Settings;
        _host.Changed += OnChanged;
        OnChanged();
    }

    private void NotifyAll() => PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(string.Empty));

    /// <summary>Call after changing <see cref="Settings"/> from the UI: the core keeps the file, written once the edits pause.</summary>
    public void SettingsEdited()
    {
        string json = StateJson.Settings(Settings);
        _host.Act(core => core.SetSettings(json));
    }

    /// <summary>Writes the settings now, without waiting for the edits to pause (the app is closing).</summary>
    public void FlushSettings() => _host.Act(core => core.FlushSettings());

    public void Shutdown()
    {
        FlushSettings();
        foreach (string path in _takenOpen.Concat(_takenHeld).ToList()) DeleteTaken(path);
        ShutdownCompanion();
        (_networkPrinters as IDisposable)?.Dispose();
        _host.Dispose();
    }

    // MARK: Messages

    /// <summary>Puts a notice in the bar: something that cannot be done, not something that failed.</summary>
    public void ShowNotice(string title, string message) => _host.Act(core => core.ShowNotice(title, message, false));

    /// <summary>Puts an error in the bar for a failure that is not about printing.</summary>
    private void ShowFailure(string title, string message) => _host.Act(core => core.ShowError(title, message));

    public void DismissError() => _host.Act(core => core.DismissError());

    public void DismissSent() => _host.Act(core => core.DismissSent());
}
