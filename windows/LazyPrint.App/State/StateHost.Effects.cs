using System.Diagnostics;
using System.Text.Json;
using System.Text.Json.Nodes;
using LazyPrint.App.Printing;
using LazyPrint.App.Services;
using LazyPrint.Core;

namespace LazyPrint.App.State;

internal sealed partial class StateHost
{
    private readonly Dictionary<(string Job, int Pass), CancellationTokenSource> _passes = [];
    private readonly List<Timer> _timers = [];
    private Timer? _saveTimer;
    private CancellationTokenSource _loadStop = new();
    private string? _pendingSettings;
    private bool _networkStarted;

    private void Perform(JsonElement effect)
    {
        var c = effect.TryGetProperty("c", out var content) ? content : default;
        switch (effect.Variant())
        {
            case "ReadQueues":
                Start(_ =>
                      {
                          var queues = _printers.Queues();
                          return new Answer(StateJson.Event("QueuesRead", StateJson.ArrayOf(queues, StateJson.Queue)), () => Queues = queues);
                      },
                      _ => new Answer(StateJson.Event("QueuesFailed")));
                break;
            case "ReadCapabilities":
                ReadCapabilities(c.Text("printer_id"), c.Text("queue"));
                break;
            case "StartNetwork":
                StartNetwork();
                break;
            case "ReadNetwork":
                ReadNetwork(c.Property("request").GetUInt64(), c.Text("printer_id"), StateJson.Endpoint(c.Property("endpoint")));
                break;
            case "ResolveAgain":
                _network?.Restart();
                break;
            case "TrustCertificate":
                _network?.Trust(StateJson.Certificate(c.Property("certificate")), c.TextOrNull("device_uuid"), c.Text("name"));
                break;
            case "LoadFile":
                LoadFile(c.Property("request").GetUInt64(), c.Text("path"), c.TextOrNull("password"), SizeOf(c.Property("paper")));
                break;
            case "Relay":
                Relay(c.Property("document").GetUInt64(), SizeOf(c.Property("paper")));
                break;
            case "SendPass":
                SendPass(MapJob(c.Property("job")), c.Property("pass").GetInt32(), c.Flag("demo_out_of_paper"), c.Flag("demo_duplex"));
                break;
            case "CancelPass":
                if (_passes.TryGetValue((c.Text("job_id"), c.Property("pass").GetInt32()), out var running)) running.Cancel();
                break;
            case "BeginBackground":
            case "EndBackground":
                break;
            case "SaveSettings":
                SaveSettings(c.Text("json"), c.Flag("debounced"));
                break;
            case "SavePresets":
                SettingsStore.SavePresets(StateJson.FileOf<List<UserPreset>>(c.Text("json")), _directory);
                break;
            case "SavePrinterPrefs":
                _prefs = StateJson.FileOf<Dictionary<string, PrinterPrefs>>(c.Text("json"));
                SettingsStore.SavePrinters(_prefs, _directory);
                break;
            case "SavePendingBacks":
                // Windows does not bring a half-done two-sided job back after a restart.
                break;
            case "StartTimer":
                StartTimer(c.Text("timer"), c.Property("millis").GetInt64());
                break;
            case "OpenLazyScan":
                try
                {
                    _system.OpenLazyScan();
                }
                catch (Exception e)
                {
                    Trace.TraceWarning($"Lazy Scan did not start: {e.Message}");
                }
                break;
            default:
                throw new InvalidOperationException($"The state machine asked for {effect.Variant()}, which the host does not know.");
        }
    }

    private static LayoutSize SizeOf(JsonElement e) => new(e.Property("width").GetDouble(), e.Property("height").GetDouble());

    private static readonly TimeSpan CapabilityRetry = TimeSpan.FromSeconds(30);
    private readonly Dictionary<string, DateTimeOffset> _capabilityFailed = [];

    /// <summary>The clock the retry wait of a failed capabilities read is counted on.</summary>
    internal Func<DateTimeOffset> Now { get; set; } = () => DateTimeOffset.UtcNow;

    /// <summary>The printer is chosen again, so its capabilities are asked for at once even if the last read failed lately.</summary>
    public void ForgetCapabilityFailure(string printerId)
    {
        lock (_gate) _capabilityFailed.Remove(printerId);
    }

    // The core has no clock, so a read that failed lately is answered as failed again without asking the platform.
    private void ReadCapabilities(string printerId, string queue)
    {
        if (_capabilityFailed.TryGetValue(printerId, out var failed) && Now() - failed < CapabilityRetry)
        {
            Answered(CapabilitiesRead(printerId, null));
            return;
        }
        Start(_ =>
              {
                  var capabilities = _printers.Capabilities(queue);
                  return new Answer(CapabilitiesRead(printerId, capabilities), () => NoteCapabilities(printerId, capabilities is not null));
              },
              _ => new Answer(CapabilitiesRead(printerId, null), () => NoteCapabilities(printerId, false)));
    }

    private void NoteCapabilities(string printerId, bool read)
    {
        if (read) _capabilityFailed.Remove(printerId);
        else _capabilityFailed[printerId] = Now();
    }

    private static string CapabilitiesRead(string printerId, PrinterCapabilities? capabilities) =>
        StateJson.Event("CapabilitiesRead", new JsonObject
        {
            ["printer_id"] = printerId,
            ["capabilities"] = capabilities is null ? null : StateJson.Capabilities(capabilities),
        });

    private void StartNetwork()
    {
        if (_network is null)
        {
            Answered(NetworkServices([]));
            return;
        }
        if (!_networkStarted)
        {
            _networkStarted = true;
            _network.Changed += OnNetworkChanged;
            _network.Start();
        }
        Answered(NetworkServices(_network.Services));
    }

    private string NetworkServices(IReadOnlyList<IppService> services)
    {
        Services = services;
        return StateJson.Event("NetworkServices", StateJson.ArrayOf(services, StateJson.Service));
    }

    private void OnNetworkChanged()
    {
        if (_network is null) return;
        var services = _network.Services;
        Post(() => Apply(NetworkServices(services)));
    }

    private void ReadNetwork(ulong request, string printerId, IppEndpoint endpoint)
    {
        if (_network is null)
        {
            Answered(NetworkFailed(request, printerId));
            return;
        }
        Start(async token =>
              {
                  var check = await _network.ReadAsync(endpoint, token).ConfigureAwait(false);
                  var answer = StateJson.Event("NetworkRead", new JsonObject
                  {
                      ["request"] = request,
                      ["printer_id"] = printerId,
                      ["check"] = StateJson.Check(check),
                  });
                  return new Answer(answer, () => _ippReads[printerId] = check);
              },
              _ => new Answer(NetworkFailed(request, printerId)));
    }

    private static string NetworkFailed(ulong request, string printerId) =>
        StateJson.Event("NetworkFailed", new JsonObject { ["request"] = request, ["printer_id"] = printerId });

    private void LoadFile(ulong request, string path, string? password, LayoutSize paper)
    {
        _loads++;
        var stop = CancellationTokenSource.CreateLinkedTokenSource(_stop.Token, _loadStop.Token);
        Start(async _ =>
              {
                  var document = await _loader.LoadAsync(path, stop.Token, password, paper).ConfigureAwait(false);
                  var loaded = StateJson.Loaded(document, document.Kind is DocumentKind.Imposed);
                  return new Answer(FileLoaded(request, new JsonObject { ["Ok"] = loaded }), () =>
                  {
                      _fresh.Add((path, document));
                      _loads--;
                      stop.Dispose();
                  });
              },
              e =>
              {
                  var error = e is PdfPasswordException
                      ? new JsonObject { ["t"] = "Locked" }
                      : new JsonObject { ["t"] = "Unreadable", ["c"] = e.Message };
                  return new Answer(FileLoaded(request, new JsonObject { ["Err"] = error }), () =>
                  {
                      _loads--;
                      stop.Dispose();
                  });
              });
    }

    /// <summary>Stops the files being opened now, so their answers come back at once; files asked for later are not touched.</summary>
    public void CancelLoads()
    {
        CancellationTokenSource old;
        lock (_gate)
        {
            old = _loadStop;
            _loadStop = new CancellationTokenSource();
        }
        old.Cancel();
        old.Dispose();
    }

    private static string FileLoaded(ulong request, JsonObject result) =>
        StateJson.Event("FileLoaded", new JsonObject { ["request"] = request, ["result"] = result });

    // Answered on the view model's thread once the snapshot is read, so the document is the version the core now lists.
    private void Relay(ulong document, LayoutSize paper) => Answered(() =>
    {
        var paperNode = new JsonObject { ["width"] = paper.Width, ["height"] = paper.Height };
        LoadedDocument? laid = null;
        if (_snapshot.Documents.FirstOrDefault(d => d.Id == document) is { } current)
        {
            try
            {
                laid = _loader.Relayout(current.Loaded, paper);
                if (laid is not null) _versions[document].Add(laid);
                else if (current.Loaded.Kind is DocumentKind.Imposed && current.Loaded.Pages.All(page => page == paper)) laid = current.Loaded;
            }
            catch (Exception e)
            {
                Trace.TraceWarning($"A text document was not laid out again: {e.Message}");
            }
        }
        if (laid is null) return StateJson.Event("RelayFailed", new JsonObject { ["document"] = document, ["paper"] = paperNode });
        return StateJson.Event("Relaid", new JsonObject
        {
            ["document"] = document,
            ["paper"] = paperNode,
            ["loaded"] = StateJson.Loaded(laid, true),
        });
    });

    private void Failed(JsonElement effect, Exception e)
    {
        var c = effect.TryGetProperty("c", out var content) ? content : default;
        switch (effect.Variant())
        {
            case "ReadQueues":
                Answered(StateJson.Event("QueuesFailed"));
                break;
            case "ReadCapabilities":
                Answered(CapabilitiesRead(c.Text("printer_id"), null));
                break;
            case "ReadNetwork":
                Answered(NetworkFailed(c.Property("request").GetUInt64(), c.Text("printer_id")));
                break;
            case "LoadFile":
                Answered(FileLoaded(c.Property("request").GetUInt64(), new JsonObject { ["Err"] = new JsonObject { ["t"] = "Unreadable", ["c"] = e.Message } }));
                break;
            case "Relay":
                var paper = c.Property("paper");
                Answered(StateJson.Event("RelayFailed", new JsonObject
                {
                    ["document"] = c.Property("document").GetUInt64(),
                    ["paper"] = new JsonObject { ["width"] = paper.Property("width").GetDouble(), ["height"] = paper.Property("height").GetDouble() },
                }));
                break;
            case "SendPass":
                string jobId = c.Property("job").Text("id");
                int pass = c.Property("pass").GetInt32();
                _passes.Remove((jobId, pass));
                Answered(StateJson.Event("PassEnded", new JsonObject { ["job_id"] = jobId, ["pass"] = pass, ["outcome"] = StateJson.Outcome(e) }));
                break;
        }
    }

    private SheetJob MapJob(JsonElement job)
    {
        string id = job.Text("id");
        string name = job.Text("name");
        var printer = StateJson.Printer(job.Property("printer"));
        var capabilities = job.IsNull("capabilities") ? null : StateJson.Capabilities(job.Property("capabilities"));
        var settings = StateJson.Settings(job.Property("settings"));
        switch (job.Property("kind").Variant())
        {
            case "Documents":
                var documents = job.List("documents", d => Resolve(d.Property("id").GetUInt64(), d.Text("path"), d.Property("loaded")));
                _jobFiles[id] = [.. job.List("documents", d => (d.Text("path"), d.Property("loaded").Property("kind").Variant() == "Pdf"))];
                _jobDocuments[id] = [.. job.List("documents", d => d.Property("id").GetUInt64())];
                IReadOnlyList<int>? range = job.IsNull("range") ? null : job.List("range", r => r.GetInt32());
                var plan = PrintJobs.Plan(documents, range, settings, capabilities, PrefsOf(printer.Id));
                return new SheetJob(name, printer, capabilities, settings, plan, documents, id);
            case "TestPage":
                var itemSettings = SheetJob.ItemSettings(settings);
                var area = PrintJobs.Area(itemSettings, capabilities);
                var info = new TestPageInfo(printer.Name, printer.Model ?? capabilities?.MakeAndModel ?? "", printer.Address ?? "", DateTime.Now.ToString("g"));
                return SheetJob.OfItems(id, name, printer, capabilities, settings, area, [new DrawnItems(TestPage.Make(area, info))]);
            default:
                var (front, back) = ManualDuplex.CheckSheet(PrintJobs.Area(settings, capabilities));
                var kind = job.Property("kind");
                var side = kind.Variant() == "CheckFront"
                    ? new DrawnItems(front)
                    : new DrawnItems(back, kind.Property("c").Flag("turned"));
                return SheetJob.OfItems(id, name, printer, capabilities, settings, PrintJobs.Area(settings, capabilities), [side]);
        }
    }

    private void SendPass(SheetJob job, int pass, bool outOfPaper, bool duplex)
    {
        Demo.OutOfPaper = outOfPaper;
        Demo.Duplex = duplex;
        var cancel = new CancellationTokenSource();
        _passes[(job.Id, pass)] = cancel;
        var progress = new ProgressReport(status => Post(() => Apply(
            StateJson.Event("PassProgress", new JsonObject { ["job_id"] = job.Id, ["pass"] = pass, ["status"] = StateJson.Status(status) }),
            () =>
            {
                if (status.Unconfirmed) _unconfirmed.Add(job.Id);
            })));

        Answer Ended(Exception? error) => new(
            StateJson.Event("PassEnded", new JsonObject { ["job_id"] = job.Id, ["pass"] = pass, ["outcome"] = StateJson.Outcome(error) }),
            () =>
            {
                _passes.Remove((job.Id, pass));
                cancel.Dispose();
                LastFailure = error is null ? null : PrinterFailure.From(job.Printer.Name, error) ?? LastFailure;
            });

        Start(async _ =>
              {
                  try
                  {
                      await _sheets.PrintAsync(job, pass, progress, cancel.Token).ConfigureAwait(false);
                      return Ended(null);
                  }
                  catch (Exception e)
                  {
                      return Ended(e);
                  }
              },
              Ended);
    }

    private sealed class ProgressReport(Action<JobStatus> report) : IProgress<JobStatus>
    {
        public void Report(JobStatus value) => report(value);
    }

    private void SaveSettings(string json, bool debounced)
    {
        _pendingSettings = json;
        if (!debounced)
        {
            FlushSettings();
            return;
        }
        _saveTimer ??= new Timer(_ =>
        {
            lock (_gate) FlushSettings();
        });
        _saveTimer.Change(_saveDelay, Timeout.InfiniteTimeSpan);
    }

    private void FlushSettings()
    {
        if (_pendingSettings is not { } json) return;
        _pendingSettings = null;
        SettingsStore.Save(StateJson.FileOf<PrintSettings>(json), _directory);
    }

    private void StartTimer(string timer, long millis)
    {
        Timer? started = null;
        started = new Timer(_ =>
        {
            Post(() => Apply(StateJson.Event("Timer", JsonValue.Create(timer))));
            lock (_gate) _timers.Remove(started!);
            started?.Dispose();
        }, null, TimeSpan.FromMilliseconds(millis), Timeout.InfiniteTimeSpan);
        _timers.Add(started);
    }
}
