using System.Diagnostics;
using System.Globalization;
using System.Text.Json;
using System.Text.Json.Nodes;
using LazyPrint.App.Printing;
using LazyPrint.App.Services;
using LazyPrint.Core;
using uniffi.lazyprint_state_ffi;

namespace LazyPrint.App.State;

/// <summary>
/// The platform's side of the Rust state machine: owns the core, performs the effects it asks for with the app's own
/// services and feeds the answers back.
///
/// Threading. Every call into the core (actions, handle, take_effects, snapshot) happens on the view model's thread: the
/// <see cref="SynchronizationContext"/> the host was given, or, with none (the tests), a serial executor of its own that
/// runs one piece of work at a time. Effects never run inside a core call. After each action or event the host takes the
/// effects, and any work they ask for runs on the thread pool; its result is posted back to the view model's thread as an
/// event, so handle is never called from inside another core call or from a worker thread. Every read effect (queues,
/// capabilities, network, file, relay) is answered, with its failure event when the platform call throws or is cancelled.
/// Calls are also serialized by one lock, because a test's own thread is not the executor's.
/// </summary>
internal sealed partial class StateHost : IDisposable
{
    private static readonly TimeSpan DefaultSaveDelay = TimeSpan.FromMilliseconds(400);

    private readonly StateCore _core;
    private readonly IPrinterSystem _printers;
    private readonly IDocumentLoader _loader;
    private readonly ISheetPrinter _sheets;
    private readonly ISystemDiagnostics _system;
    private readonly INetworkPrinters? _network;
    private readonly string _directory;
    private readonly SynchronizationContext? _context;
    private readonly TimeSpan _saveDelay;
    private readonly CancellationTokenSource _stop = new();
    private readonly object _gate = new();

    private Dictionary<string, PrinterPrefs> _prefs;
    private StateSnapshot _snapshot = null!;
    private int _inFlight;
    private int _loads;
    private TaskCompletionSource? _idle;
    private bool _disposed;

    // The serial executor used when there is no context to post to.
    private readonly System.Collections.Concurrent.ConcurrentQueue<Action> _posted = new();
    private int _draining;

    /// <param name="context">The view model's context (the dispatcher's); none runs the host's own serial executor.</param>
    /// <param name="settingsDirectory">Where settings.json, printers.json and presets.json are kept.</param>
    /// <param name="demo">The demo printer's switches; the core's answers for it are copied here before a pass is sent.</param>
    /// <param name="network">Printers on the network; without it only the spooler's queues are listed.</param>
    /// <param name="saveDelay">How long settings edits have to pause before settings.json is written.</param>
    public StateHost(IPrinterSystem printers, IDocumentLoader loader, ISheetPrinter sheets, ISystemDiagnostics system,
                     string settingsDirectory, SynchronizationContext? context, DemoPrinterState? demo = null,
                     INetworkPrinters? network = null, TimeSpan? saveDelay = null)
    {
        _printers = printers;
        _loader = loader;
        _sheets = sheets;
        _system = system;
        _network = network;
        _directory = settingsDirectory;
        _context = context;
        _saveDelay = saveDelay ?? DefaultSaveDelay;
        Demo = demo ?? new DemoPrinterState();

        _prefs = SettingsStore.LoadPrinters(_directory);
        var startup = new JsonObject
        {
            ["platform"] = "Windows",
            ["region"] = RegionInfo.CurrentRegion.TwoLetterISORegionName,
            ["settings_json"] = SettingsStore.Load(_directory) is { } saved ? StateJson.FileText(saved) : null,
            ["printers_json"] = StateJson.FileText(_prefs),
            ["presets_json"] = StateJson.FileText(SettingsStore.LoadPresets(_directory)),
        };
        _core = new StateCore(startup.ToJsonString());
        lock (_gate) Pump();
    }

    public DemoPrinterState Demo { get; }

    public event Action? Changed;

    public StateSnapshot Snapshot => _snapshot;

    // What the troubleshooter and the printer log read, as last answered.

    public IReadOnlyList<SystemPrinter> Queues { get; private set; } = [];

    public IReadOnlyList<IppService> Services { get; private set; } = [];

    public IReadOnlyDictionary<string, AddressCheck> IppReads => _ippReads;
    private readonly Dictionary<string, AddressCheck> _ippReads = [];

    public PrinterFailure? LastFailure { get; private set; }

    /// <summary>The printer stopped telling how a pass went, so it may not have printed (the core has no word for it).</summary>
    public bool WasUnconfirmed(string jobId) => _unconfirmed.Contains(jobId);
    private readonly HashSet<string> _unconfirmed = [];

    public IReadOnlyList<(string Path, bool IsPdf)> FilesOf(string jobId) => _jobFiles.TryGetValue(jobId, out var files) ? files : [];
    private readonly Dictionary<string, IReadOnlyList<(string Path, bool IsPdf)>> _jobFiles = [];

    public PrinterPrefs PrefsOf(string printerId) => _prefs.TryGetValue(printerId, out var prefs) ? prefs : new PrinterPrefs();

    public void Act(Action<StateCore> action)
    {
        lock (_gate)
        {
            Guarded(() =>
            {
                action(_core);
                Pump();
            });
        }
    }

    public T Act<T>(Func<StateCore, T> action)
    {
        lock (_gate)
        {
            T result = default!;
            Guarded(() =>
            {
                result = action(_core);
                Pump();
            });
            return result;
        }
    }

    /// <summary>
    /// A call into the core that threw (a panic in the library comes out as an exception): the error bar says so once, and
    /// the core, which the library recovers after a panic, goes on from the state it was left in.
    /// </summary>
    private void Guarded(Action call)
    {
        try
        {
            call();
            _failureShown = false;
        }
        catch (Exception e)
        {
            Trace.TraceError($"The state machine failed: {e}");
            if (_failureShown) return;
            _failureShown = true;
            try
            {
                _core.ShowError("Something went wrong", e.Message);
                Refresh();
            }
            catch (Exception again)
            {
                Trace.TraceError($"The state machine could not report it: {again.Message}");
            }
        }
    }

    private bool _failureShown;

    public SheetJob? CurrentSheetJob()
    {
        lock (_gate)
        {
            string? json = _core.CurrentSheetJob();
            Pump();
            if (json is null) return null;
            using var document = JsonDocument.Parse(json);
            var job = MapJob(document.RootElement);
            // The file is printed elsewhere, so a two-sided job stays as fronts and backs in one pass.
            if (!job.Plan.ManualDuplex) return job;
            var sides = job.Plan.Plan.Sheets.SelectMany(sheet => sheet.Back is { } back ? new[] { sheet.Front, back } : [sheet.Front]).ToList();
            return job with { Plan = job.Plan with { ManualDuplex = false, Passes = [new DuplexPass(sides, [])] } };
        }
    }

    /// <summary>
    /// Completes when no effect work is in flight and no effects are waiting. A timer that has not run out and a settings
    /// write that waits for the edits to pause are not work in flight.
    /// </summary>
    public Task WhenIdleAsync()
    {
        lock (_gate)
        {
            if (_inFlight == 0) return Task.CompletedTask;
            return (_idle ??= new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously)).Task;
        }
    }

    public void Dispose()
    {
        lock (_gate)
        {
            if (_disposed) return;
            _disposed = true;
            // A pass keeps its own token: a job in the print queue is left there, as it was when the app closed before.
            _stop.Cancel();
            if (_network is not null) _network.Changed -= OnNetworkChanged;
            foreach (var timer in _timers) timer.Dispose();
            FlushSettings();
            _saveTimer?.Dispose();
        }
        _core.Dispose();
    }

    private void Pump()
    {
        while (true)
        {
            using var effects = JsonDocument.Parse(_core.TakeEffects());
            if (effects.RootElement.GetArrayLength() == 0) break;
            foreach (var effect in effects.RootElement.EnumerateArray())
            {
                try
                {
                    Perform(effect);
                }
                catch (Exception e)
                {
                    Trace.TraceError($"The host could not perform {effect.Variant()}: {e.Message}");
                    Failed(effect, e);
                }
            }
        }
        Refresh();
    }

    private void Refresh()
    {
        using var document = JsonDocument.Parse(_core.Snapshot());
        _snapshot = ReadSnapshot(document.RootElement);
        if (_loads == 0) _fresh.Clear();
        Prune();
        Changed?.Invoke();
    }

    private void Post(Action work)
    {
        void Run()
        {
            lock (_gate)
            {
                if (!_disposed) work();
            }
        }

        if (_context is not null)
        {
            _context.Post(_ => Run(), null);
            return;
        }
        _posted.Enqueue(Run);
        if (Interlocked.CompareExchange(ref _draining, 1, 0) == 0) ThreadPool.QueueUserWorkItem(_ => Drain());
    }

    private void Drain()
    {
        while (true)
        {
            while (_posted.TryDequeue(out var work)) work();
            Volatile.Write(ref _draining, 0);
            if (_posted.IsEmpty || Interlocked.CompareExchange(ref _draining, 1, 0) != 0) return;
        }
    }

    private void Apply(string eventJson, Action? record = null)
    {
        try
        {
            record?.Invoke();
        }
        catch (Exception e)
        {
            Trace.TraceError($"The host could not note an answer: {e.Message}");
        }
        Guarded(() =>
        {
            _core.Handle(eventJson);
            Pump();
        });
    }

    private readonly record struct Answer(string Event, Action? Record = null);

    private void Start(Func<CancellationToken, Task<Answer>> work, Func<Exception, Answer> failed)
    {
        _inFlight++;
        var token = _stop.Token;
        _ = Task.Run(async () =>
        {
            Answer answer;
            try
            {
                answer = await work(token).ConfigureAwait(false);
            }
            catch (Exception e)
            {
                answer = failed(e);
            }
            Post(() =>
            {
                Apply(answer.Event, answer.Record);
                if (--_inFlight == 0 && _idle is { } idle)
                {
                    _idle = null;
                    idle.TrySetResult();
                }
            });
        });
    }

    private void Start(Func<CancellationToken, Answer> work, Func<Exception, Answer> failed) =>
        Start(token => Task.FromResult(work(token)), failed);

    private void Answered(string eventJson) => Answered(() => eventJson);

    private void Answered(Func<string> eventJson)
    {
        _inFlight++;
        Post(() =>
        {
            try
            {
                Apply(eventJson());
            }
            catch (Exception e)
            {
                Trace.TraceError($"The host could not make an answer: {e.Message}");
            }
            if (--_inFlight == 0 && _idle is { } idle)
            {
                _idle = null;
                idle.TrySetResult();
            }
        });
    }

    internal int TrackedDocuments => _versions.Count;

    // The ids of the documents each job was made from, so print again can still find the loader's objects for them.
    private readonly Dictionary<string, IReadOnlyList<ulong>> _jobDocuments = [];
    private const int KeptAgain = 10;

    // The core keeps the last KeptAgain jobs to print again and any job still going; the rest need nothing of the host's.
    private void Prune()
    {
        var jobs = _snapshot.Jobs;
        var listed = jobs.Select(job => job.Id).ToHashSet();
        var documents = _snapshot.Documents.Select(d => d.Id).ToHashSet();
        for (int i = 0; i < jobs.Count; i++)
        {
            bool over = jobs[i].State is JobState.Done or JobState.Failed or JobState.Canceled;
            if ((i < KeptAgain || !over) && _jobDocuments.TryGetValue(jobs[i].Id, out var ids)) documents.UnionWith(ids);
        }
        foreach (ulong id in _versions.Keys.Where(id => !documents.Contains(id)).ToList()) _versions.Remove(id);
        foreach (string id in _jobFiles.Keys.Where(id => !listed.Contains(id)).ToList()) _jobFiles.Remove(id);
        foreach (string id in _jobDocuments.Keys.Where(id => !listed.Contains(id)).ToList()) _jobDocuments.Remove(id);
        foreach (string id in _started.Keys.Where(id => !listed.Contains(id)).ToList()) _started.Remove(id);
        _unconfirmed.IntersectWith(listed);
    }

    // The loader's own objects, by the id the core gave the document. A document that was turned or laid out again has
    // one object for each state it was in, since a job that is printed again may still hold an earlier one.
    private readonly Dictionary<ulong, List<LoadedDocument>> _versions = [];

    // Documents the loader opened that the core has not listed yet.
    private readonly List<(string Path, LoadedDocument Document)> _fresh = [];

    private LoadedDocument Resolve(ulong id, string path, JsonElement loaded)
    {
        var wanted = StateJson.Document(loaded);
        if (!_versions.TryGetValue(id, out var versions))
        {
            int at = _fresh.FindIndex(f => f.Path == path);
            var first = wanted;
            if (at >= 0)
            {
                first = _fresh[at].Document;
                _fresh.RemoveAt(at);
            }
            _versions[id] = versions = [first];
        }
        if (versions.FirstOrDefault(v => v.Equals(wanted)) is { } same) return same;
        if (versions.FirstOrDefault(v => v.Pages.SequenceEqual(wanted.Pages)) is not { } like)
        {
            versions.Add(wanted);
            return wanted;
        }
        var turned = like with { Turns = wanted.Turns };
        _loader.Carry(like, turned);
        versions.Add(turned);
        return turned;
    }

    private PrinterCapabilities? _capabilities;
    private string? _capabilitiesText;
    private IReadOnlyList<int>? _lastValidRange;

    // The printer list as the core last said it, kept while its text is the same so a view can tell nothing changed.
    private IReadOnlyList<PrinterInfo>? _printerRows;
    private string? _printersText;

    private StateSnapshot ReadSnapshot(JsonElement s)
    {
        string printersText = s.Property("printers").GetRawText();
        if (printersText != _printersText || _printerRows is null)
        {
            _printerRows = s.List("printers", StateJson.Printer);
            _printersText = printersText;
        }
        var printers = _printerRows;
        string? selectedId = s.TextOrNull("selected_printer");
        var selected = printers.FirstOrDefault(p => p.Id == selectedId);

        PrinterCapabilities? capabilities = null;
        if (!s.IsNull("capabilities"))
        {
            string text = s.Property("capabilities").GetRawText();
            if (text != _capabilitiesText)
            {
                _capabilities = StateJson.Capabilities(s.Property("capabilities"));
                _capabilitiesText = text;
            }
            capabilities = _capabilities;
        }
        else
        {
            _capabilitiesText = null;
        }

        var settings = StateJson.Settings(s.Property("settings"));
        var documents = s.List("documents", d =>
        {
            ulong id = d.Property("id").GetUInt64();
            var laid = d.IsNull("laid_on") ? (LayoutSize?)null : new LayoutSize(d.Property("laid_on").Property("width").GetDouble(), d.Property("laid_on").Property("height").GetDouble());
            return new StateDocument(id, d.Text("path"), Resolve(id, d.Text("path"), d.Property("loaded")), laid);
        });
        string pageRange = s.Text("page_range");
        var jobs = s.List("jobs", j =>
        {
            string id = j.Text("id");
            if (!_started.TryGetValue(id, out var started)) _started[id] = started = DateTimeOffset.Now;
            return new JobRecord(id, j.Text("name"), j.Text("printer_name"), j.Number("sheets"), j.Number("copies"),
                                 Enum.Parse<JobState>(j.Text("state")), j.TextOrNull("detail"), started);
        });

        var range = RangeOf(documents, pageRange);
        var prefs = selected is null ? new PrinterPrefs() : PrefsOf(selected.Id);
        var plan = new Lazy<JobPlan?>(() => documents.Count == 0 ? null : PrintJobs.Plan([.. documents.Select(d => d.Loaded)], range, settings, capabilities, prefs));
        return new StateSnapshot(
            s.Property("revision").GetUInt64(), printers, selected, capabilities, settings,
            s.IsNull("task") ? null : PrintTasks.TryParse(s.Text("task")),
            s.IsNull("current_task") ? null : PrintTasks.TryParse(s.Text("current_task")),
            StateJson.FileOf<List<UserPreset>>(s.Property("user_presets").GetRawText()),
            s.TextOrNull("applied_preset"), documents, pageRange, s.TextOrNull("page_range_error"), s.Number("preview_side"),
            s.IsNull("duplex_card") ? null : DuplexCardOf(s.Property("duplex_card")),
            jobs,
            s.IsNull("error") ? null : ErrorOf(s.Property("error")),
            s.TextOrNull("sent_message"),
            s.IsNull("certificate_request") ? null : CertificateRequestOf(s.Property("certificate_request")),
            s.IsNull("password_request") ? null : new PasswordRequest(s.Property("password_request").Text("name"), s.Property("password_request").Flag("wrong")),
            s.Flag("is_busy"), s.Flag("is_adding_files"), s.Flag("can_cancel_job"), s.Text("print_label"),
            s.TextOrNull("print_disabled_reason"), s.Text("status"), s.Text("status_accessible"), plan);
    }

    private readonly Dictionary<string, DateTimeOffset> _started = [];

    private static DuplexCard DuplexCardOf(JsonElement e) => new(Enum.Parse<DuplexStep>(e.Text("step")), e.Text("text"), e.Number("sheets"));

    private static AppError ErrorOf(JsonElement e) => new(
        e.Text("title"), e.Text("detail"), e.IsNull("problem") ? null : StateJson.Problem(e.Property("problem")),
        e.Flag("suggests_troubleshooter"), e.Flag("is_notice"));

    private static CertificateRequest CertificateRequestOf(JsonElement e) =>
        new(StateJson.Certificate(e.Property("certificate")), e.Text("name"), e.TextOrNull("device_uuid"));

    // A range that does not parse keeps the last one that did, so the preview stays while it is typed.
    private IReadOnlyList<int>? RangeOf(IReadOnlyList<StateDocument> documents, string pageRange)
    {
        if (documents.Count == 0)
        {
            _lastValidRange = null;
            return null;
        }
        IReadOnlyList<int>? range = null;
        if (pageRange.Trim().Length > 0)
        {
            var parsed = PageRange.Parse(pageRange, documents.Sum(d => d.Loaded.Pages.Count));
            range = parsed.IsSuccess ? parsed.Pages : _lastValidRange;
        }
        _lastValidRange = range;
        return range;
    }
}
