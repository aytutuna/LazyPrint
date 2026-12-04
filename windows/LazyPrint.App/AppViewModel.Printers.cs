using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Windows.Media;
using LazyPrint.App.Printing;
using LazyPrint.App.Services;
using LazyPrint.App.State;
using LazyPrint.Core;

namespace LazyPrint.App;

/// <summary>One ink or toner bar under a printer's name in the sidebar.</summary>
public sealed class SupplyBar
{
    private static readonly Brush Fallback = Frozen(Color.FromRgb(0x8A, 0x8A, 0x8A));
    private static readonly Brush Low = Frozen(Color.FromRgb(0xE0, 0x9B, 0x00));

    public SupplyBar(Supply supply)
    {
        Fraction = Math.Clamp((supply.Level ?? 0) / 100.0, 0, 1);
        Fill = supply.IsLow ? Low : Parse(supply.Color) ?? Fallback;
        string level = supply.Level is { } percent ? $"{percent} %" : "level unknown";
        Description = $"{supply.Name}, {level}{(supply.IsLow ? ", low" : "")}";
    }

    /// <summary>How full the supply is, 0 to 1.</summary>
    public double Fraction { get; }
    public Brush Fill { get; }
    public string Description { get; }

    private static Brush? Parse(string? color)
    {
        if (color is { Length: 7 } && color[0] == '#' && int.TryParse(color.AsSpan(1), System.Globalization.NumberStyles.HexNumber, null, out int rgb))
        {
            return Frozen(Color.FromRgb((byte)(rgb >> 16), (byte)(rgb >> 8), (byte)rgb));
        }
        return null;
    }

    private static Brush Frozen(Color color)
    {
        var brush = new SolidColorBrush(color);
        brush.Freeze();
        return brush;
    }
}

/// <summary>
/// A printer's row in the sidebar: its name, a state dot, a line about its problem and its supplies. It is updated in
/// place, so the keyboard focus and a screen reader's position stay on the row while the printer's state changes.
/// </summary>
public sealed class PrinterRow : INotifyPropertyChanged
{
    public PrinterRow(PrinterInfo info)
    {
        Info = info;
        Supplies = BarsOf(info);
    }

    public event PropertyChangedEventHandler? PropertyChanged;

    public PrinterInfo Info { get; private set; }

    public void Update(PrinterInfo info)
    {
        if (Info == info) return;
        Info = info;
        Supplies = BarsOf(info);
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(string.Empty));
    }

    private static IReadOnlyList<SupplyBar> BarsOf(PrinterInfo info) => [.. info.Supplies.Where(s => s.Level is not null).Select(s => new SupplyBar(s))];

    public string Id => Info.Id;
    public string Name => Info.Name;

    /// <summary>The worst problem's title ("Out of paper"); empty when there is none.</summary>
    public string Problem => Info.Problems.Count > 0 ? Info.Problems[0].Title : "";

    /// <summary>The line under the name: the problem, or what the demo printer is.</summary>
    public string Subtitle => Problem.Length > 0 ? Problem : Info.Route == PrinterRoute.Demo ? "Demo (no hardware)" : "";

    public string StateLabel => Info.State switch
    {
        PrinterState.Idle => "Ready",
        PrinterState.Printing => "Printing",
        PrinterState.Stopped => "Stopped",
        PrinterState.Offline => "Offline",
        _ => "",
    };

    public IReadOnlyList<SupplyBar> Supplies { get; private set; }

    /// <summary>The name, then the state and the problem, for screen readers and the row's tooltip.</summary>
    public string Description =>
        string.Join(", ", new[] { Name, StateLabel, Subtitle }.Concat(Supplies.Select(supply => supply.Description)).Where(part => part.Length > 0));

    public override string ToString() => Name;
}

// The printer list: the core merges the spooler's queues with the network's and polls what the printers say; this adds
// what the core cannot read (the demo printer's ink, a queue's host) and holds what the troubleshooter reads.
public sealed partial class AppViewModel
{
    private IReadOnlyList<PrinterInfo> _printerInfos = [];
    private IReadOnlyList<Supply>? _demoSupplies;
    private bool _lazyScanInstalled;
    private (ServiceStatus Spooler, NetworkStatus Network) _systemState;
    /// <summary>The marker levels a queue's host answered over IPP, by printer id; null when it did not answer.</summary>
    private readonly Dictionary<string, PrinterCapabilities?> _hostReads = [];
    private readonly Dictionary<string, (PrinterCapabilities Read, IReadOnlyList<Supply> Supplies)> _hostSupplies = [];
    private static readonly string[] HostPaths = ["ipp/print", "ipp/printer"];
    private static readonly TimeSpan HostTimeout = TimeSpan.FromSeconds(4);
    private bool _hostsReading;
    private string? _lastLog;

    /// <summary>
    /// Asks whether to trust a printer's certificate (the window shows it); null refuses. Asked only when the user
    /// just chose the printer or printed to it, never from the background reads.
    /// </summary>
    public Func<IppCertificateException, Task<bool>>? ConfirmCertificate { get; set; }

    /// <summary>
    /// Asks for the password of a locked PDF, given its name and whether the last one was wrong; null is Cancel. Without it a
    /// locked PDF is refused.
    /// </summary>
    public Func<string, bool, Task<string?>>? AskPassword { get; set; }

    /// <summary>The printers on the network, for the window that adds one by address; null without them.</summary>
    public INetworkPrinters? Network => _networkPrinters;

    /// <summary>The demo printer's switches, ink and folders.</summary>
    public DemoPrinterState Demo { get; }

    /// <summary>The sidebar's rows; the window keeps the selection on <see cref="SelectedPrinter"/>.</summary>
    public ObservableCollection<PrinterRow> Printers { get; } = [];

    public IReadOnlyList<PrinterInfo> PrinterInfos => _printerInfos;

    /// <summary>
    /// The printer in use: the one chosen, else the system's default printer, else the first printer found. The demo
    /// printer is used only when it is the one chosen, so a machine with no printer has none in use. A chosen printer
    /// that has not been listed yet is waited for, and one that has gone away is not used.
    /// </summary>
    public PrinterInfo? SelectedPrinter => S.SelectedPrinter is { } chosen ? _printerInfos.FirstOrDefault(p => p.Id == chosen.Id) : null;

    /// <summary>What the printer in use can do, once read; null until then and for a printer that would not say.</summary>
    public PrinterCapabilities? SelectedCapabilities => S.Capabilities;

    public PrinterPrefs SelectedPrefs => SelectedPrinter is { } printer ? _host.PrefsOf(printer.Id) : new PrinterPrefs();

    /// <summary>A printer other than the demo printer is listed; without one the sidebar offers the troubleshooter.</summary>
    public bool HasRealPrinters => _printerInfos.Any(p => p.Route != PrinterRoute.Demo);

    /// <summary>
    /// The core's rows with what it cannot read added: the demo printer's ink, and the marker levels a plain queue's host
    /// answered. A row that did not change stays the same object, so the sidebar sees no change.
    /// </summary>
    private bool SyncPrinters(StateSnapshot s)
    {
        var rows = s.Printers.Select(WithLocalState).ToList();
        if (_printerInfos.SequenceEqual(rows)) return false;
        _printerInfos = rows;
        var ids = rows.Select(p => p.Id).ToHashSet();
        foreach (string gone in _hostReads.Keys.Where(id => !ids.Contains(id)).ToList())
        {
            _hostReads.Remove(gone);
            _hostSupplies.Remove(gone);
        }
        for (int i = 0; i < rows.Count; i++)
        {
            int at = Printers.ToList().FindIndex(row => row.Id == rows[i].Id);
            if (at < 0)
            {
                Printers.Insert(i, new PrinterRow(rows[i]));
                continue;
            }
            if (at != i) Printers.Move(at, i);
            Printers[i].Update(rows[i]);
        }
        for (int i = Printers.Count - 1; i >= rows.Count; i--) Printers.RemoveAt(i);
        return true;
    }

    private PrinterInfo WithLocalState(PrinterInfo info)
    {
        if (info.Route == PrinterRoute.Demo)
        {
            var supplies = Demo.Supplies();
            if (_demoSupplies is null || !_demoSupplies.SequenceEqual(supplies)) _demoSupplies = supplies;
            return info with { Supplies = _demoSupplies };
        }
        if (info.IppEndpoint is null && _hostReads.TryGetValue(info.Id, out var read) && read is not null)
        {
            if (!_hostSupplies.TryGetValue(info.Id, out var kept) || !ReferenceEquals(kept.Read, read))
                _hostSupplies[info.Id] = kept = (read, PrinterMerge.SuppliesOf(read));
            return info with { Supplies = kept.Supplies };
        }
        return info;
    }

    /// <summary>The queue's name for a printer printed to through the system.</summary>
    private static string QueueName(PrinterInfo printer) => printer.Id["system:".Length..];

    /// <summary>
    /// Reads the spooler's queues again; the core rebuilds the list when something changed. A spooler that does not answer
    /// keeps the queues last read. Called when the window opens and every five seconds while it is open.
    /// </summary>
    public async Task RefreshPrintersAsync()
    {
        _host.Act(core => core.RefreshPrinters());
        await SettledAsync();
        // A queue that was just matched to a host has not been asked yet.
        if (_networkPrinters is not null && NotAskedHosts().Count > 0) _ = ReadNewHostsAsync();
        WriteLog();
    }

    /// <summary>The demo printer's switch for two-sided; the tasks that need it see the change at once.</summary>
    public async Task SetDemoDuplexAsync(bool on)
    {
        Demo.Duplex = on;
        _host.Act(core => core.SetDemoDuplex(on));
        await SettledAsync();
    }

    /// <summary>The demo printer's "Out of paper" toggle: the printer says so in its row and the next job stops.</summary>
    public void SetDemoOutOfPaper(bool on)
    {
        Demo.OutOfPaper = on;
        _host.Act(core => core.SetDemoOutOfPaper(on));
    }

    /// <summary>Uses the printer for the next job; the choice is kept in the settings.</summary>
    public async Task SelectPrinterAsync(string id)
    {
        _host.ForgetCapabilityFailure(id);
        _host.Act(core => core.SelectPrinter(id));
        await SettledAsync();
    }

    // MARK: Network printers

    /// <summary>Starts the search for network printers and the checks of the addresses added by hand; the list follows them.</summary>
    public void StartNetwork() => _host.Act(core => core.StartNetwork());

    /// <summary>Looks for network printers again (the troubleshooter's Refresh) and asks the listed ones how they are.</summary>
    public void RefreshNetwork()
    {
        _networkPrinters?.Restart();
        _ = RefreshNetworkStatusAsync();
    }

    /// <summary>
    /// Asks the network printers, and the system queues that point at one, for their state, problems and supplies. Called
    /// every 30 s while the window is open; <paramref name="onlyNew"/> asks only the ones not asked yet.
    /// </summary>
    public async Task RefreshNetworkStatusAsync(bool onlyNew = false)
    {
        if (_networkPrinters is null) return;
        _host.Act(core => core.RefreshNetworkStatus(onlyNew));
        await SettledAsync();
        await ReadHostsAsync(_printerInfos.Where(p => IsPlainQueue(p) && (!onlyNew || !_hostReads.ContainsKey(p.Id))).ToList());
        WriteLog();
    }

    /// <summary>A system queue with a host in its port, or on a WSD port, and no IPP printer matched to it.</summary>
    private bool IsPlainQueue(PrinterInfo printer) =>
        printer.Route == PrinterRoute.System && printer.IppEndpoint is null
        && (printer.Address is { Length: > 0 } || PrinterMapping.IsWsdPort(PortOf(printer)));

    private string? PortOf(PrinterInfo printer) => _host.Queues.FirstOrDefault(q => "system:" + q.Name == printer.Id)?.Port;

    private List<PrinterInfo> NotAskedHosts() => [.. _printerInfos.Where(p => IsPlainQueue(p) && !_hostReads.ContainsKey(p.Id))];

    private async Task ReadNewHostsAsync()
    {
        if (_hostsReading) return;
        _hostsReading = true;
        try
        {
            await ReadHostsAsync(NotAskedHosts());
        }
        finally
        {
            _hostsReading = false;
        }
    }

    /// <summary>
    /// Asks the host of a queue on a TCP/IP, WSD or ipp:// port for its marker levels, at the usual IPP paths and, for an
    /// ipp:// port, the port number it names. A host that does not answer shows no levels, as before. The core has no
    /// word for this read, so the answers stay here.
    /// </summary>
    private async Task ReadHostsAsync(IReadOnlyList<PrinterInfo> rows)
    {
        if (_networkPrinters is not { } network || rows.Count == 0) return;
        var reads = await Task.WhenAll(rows.Select(async printer =>
        {
            string? queuePort = PortOf(printer);
            string? host = PrinterMapping.IsWsdPort(queuePort) ? await Task.Run(() => _printerSystem.PortHost(queuePort!)) : printer.Address;
            if (host is null) return (printer.Id, Capabilities: (PrinterCapabilities?)null);
            var (secure, port) = PrinterMapping.IppPortOf(queuePort) ?? (false, PrinterAddress.DefaultPort);
            foreach (string path in HostPaths)
            {
                if (PrinterAddress.Create(secure, host, port, path) is not { } address) break;
                using var timeout = new CancellationTokenSource(HostTimeout);
                try
                {
                    var check = await network.CheckAsync(address, null, timeout.Token);
                    if (check.Capabilities is { } capabilities) return (printer.Id, Capabilities: capabilities);
                }
                catch (Exception)
                {
                    // No answer in time, or none that makes sense; the next path is tried.
                }
            }
            return (printer.Id, Capabilities: (PrinterCapabilities?)null);
        }));
        lock (_sync)
        {
            foreach (var (id, capabilities) in reads) _hostReads[id] = capabilities;
            SyncPrinters(S);
        }
        NotifyAll();
    }

    /// <summary>Lists a printer added by address, and uses it for the next job.</summary>
    public async Task SelectAddedAsync(PrinterAddress address)
    {
        string json = StateJson.Address(address).ToJsonString();
        _host.Act(core => core.SelectAdded(json));
        await SettledAsync();
    }

    /// <summary>
    /// Writes the printer list, how it was made and the troubleshooter's checks to %LOCALAPPDATA%\Lazy Print\Logs\printers.txt
    /// whenever they change, so a user's setup can be read from one file. Best effort.
    /// </summary>
    private void WriteLog()
    {
        if (_logDirectory is not { } folder) return;
        string report = DiagnosticsText(TroubleshootSnapshot());
        lock (_sync)
        {
            if (report == _lastLog) return;
            _lastLog = report;
        }
        try
        {
            Directory.CreateDirectory(folder);
            File.WriteAllText(Path.Combine(folder, "printers.txt"), report);
        }
        catch (Exception e)
        {
            Trace.TraceWarning($"Could not write the printer log: {e.Message}");
        }
    }

    /// <summary>The text of printers.txt and of Copy diagnostics: the troubleshooter's checks, then how the list was made.</summary>
    public string DiagnosticsText(PrinterSnapshot snapshot) =>
        Troubleshooter.Report(snapshot, Troubleshooter.Diagnose(snapshot)) + "\n"
        + PrinterLog.Report(_host.Queues, _host.Services, _printerInfos, _host.IppReads);

    /// <summary>The folder printers.txt goes in.</summary>
    public static string DefaultLogDirectory =>
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Lazy Print", "Logs");

    // MARK: Troubleshooter ("Why isn't my printer listed?")

    /// <summary>Everything the troubleshooter looks at, as last read (<see cref="ReadSystemStateAsync"/> reads the system again).</summary>
    public PrinterSnapshot TroubleshootSnapshot() => new()
    {
        Platform = AppPlatform.Windows,
        Printers = _printerInfos,
        Network = _systemState.Network,
        Spooler = _systemState.Spooler,
        Discovery = _networkPrinters?.Discovery ?? DiscoveryStatus.Unknown,
        DiscoveryDetail = _networkPrinters?.DiscoveryDetail,
        ManualHosts = _networkPrinters?.Hosts ?? [],
        StuckJobs = [.. _host.Queues.Where(q => q.Jobs.Count > 0).Select(q => new StuckJobs("system:" + q.Name, q.Name, q.Jobs.Count, q.Jobs.OldestMinutes, q.Jobs.AnyInError))],
        LastFailure = _host.LastFailure,
    };

    /// <summary>Reads the Print Spooler and the network off the UI thread (the network list can be slow). Only reads.</summary>
    public async Task ReadSystemStateAsync()
    {
        var system = _system;
        try
        {
            _systemState = await Task.Run(() => (system.Spooler(), system.Network()));
        }
        catch (Exception e)
        {
            // A stand-in that throws: keep what was read before.
            Trace.TraceWarning($"Could not read the system's state: {e.Message}");
        }
        WriteLog();
    }

    /// <summary>Copies the checks as text; a refusal is reported in the error bar.</summary>
    public bool CopyDiagnostics(PrinterSnapshot snapshot)
    {
        try
        {
            _system.CopyText(DiagnosticsText(snapshot));
            return true;
        }
        catch (Exception e)
        {
            ShowFailure("Copy diagnostics", e.Message);
            return false;
        }
    }

    /// <summary>Opens a page of Windows Settings; nothing is changed there. A refusal is reported in the error bar.</summary>
    public bool OpenSystemSettings(TroubleshootAction action)
    {
        try
        {
            _system.OpenSettings(action);
            return true;
        }
        catch (Exception e)
        {
            ShowFailure(Troubleshooter.Label(action, AppPlatform.Windows), e.Message);
            return false;
        }
    }

    /// <summary>Removes the jobs waiting in the printer of a "stuckJobs:" check. The window asks first.</summary>
    public async Task<bool> ClearStuckJobsAsync(string printerId)
    {
        string? queue = QueueOfId(printerId);
        if (queue is null) return false;
        try
        {
            await Task.Run(() => _printerSystem.ClearJobs(queue));
        }
        catch (Exception e)
        {
            ShowFailure("Clear stuck jobs", e.Message);
            return false;
        }
        await RefreshPrintersAsync();
        return true;
    }

    /// <summary>Resumes the printer of a "paused:" check. The window asks first.</summary>
    public async Task<bool> ResumePrinterAsync(string printerId)
    {
        string? queue = QueueOfId(printerId);
        if (queue is null) return false;
        try
        {
            await Task.Run(() => _printerSystem.Resume(queue));
        }
        catch (Exception e)
        {
            ShowFailure("Resume printer", e.Message);
            return false;
        }
        await RefreshPrintersAsync();
        return true;
    }

    private static string? QueueOfId(string printerId) =>
        printerId.StartsWith("system:", StringComparison.Ordinal) ? printerId["system:".Length..] : null;
}
