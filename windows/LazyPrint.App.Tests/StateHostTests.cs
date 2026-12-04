using System.IO;
using LazyPrint.App.Services;
using LazyPrint.App.State;
using LazyPrint.Core;
using Xunit;

namespace LazyPrint.App.Tests;

public sealed class StateHostTests : IDisposable
{
    private readonly string _directory = Path.Combine(Path.GetTempPath(), "lazyprint-state-" + Guid.NewGuid().ToString("N"));
    private readonly FakePrinterSystem _spooler = new();
    private readonly FakeLoader _loader = new();
    private readonly FakeSheetPrinter _sheets = new();
    private readonly FakeDiagnostics _system = new();

    public void Dispose()
    {
        if (Directory.Exists(_directory)) Directory.Delete(_directory, true);
    }

    private StateHost Open(SynchronizationContext? context = null) =>
        new(_spooler, _loader, _sheets, _system, _directory, context, network: new FakeNetwork(), saveDelay: TimeSpan.FromMilliseconds(20));

    private static async Task Settled(StateHost host) => await host.WhenIdleAsync().WaitAsync(TimeSpan.FromSeconds(10));

    [Fact]
    public async Task AFilePrintsOnTheDemoPrinterAndTheJobIsDone()
    {
        using var host = Open();
        await Settled(host);
        host.Act(c => c.RefreshPrinters());
        await Settled(host);
        host.Act(c => c.SelectPrinter("demo"));
        await Settled(host);
        host.Act(c => c.AddFiles(["a.pdf"], [], []));
        await Settled(host);

        Assert.Equal(["a.pdf"], host.Snapshot.Documents.Select(d => d.Path));
        Assert.Null(host.Snapshot.PrintDisabledReason);

        host.Act(c => c.Print());
        await Settled(host);

        var (job, pass) = Assert.Single(_sheets.Passes);
        Assert.Equal(0, pass);
        Assert.Equal("demo", job.Printer.Id);
        Assert.Single(job.Documents);
        Assert.Equal(JobState.Done, Assert.Single(host.Snapshot.Jobs).State);
    }

    [Fact]
    public async Task EveryReadIsAnsweredWhenThePlatformThrows()
    {
        _spooler.Throws = true;
        using var host = Open();
        await Settled(host);
        host.Act(c => c.AddFiles(["x.bad"], [], []));
        await Settled(host);

        Assert.Empty(host.Queues);
        Assert.Empty(host.Snapshot.Documents);
        Assert.NotNull(host.Snapshot.Error);
        Assert.False(host.Snapshot.IsAddingFiles);
    }

    [Fact]
    public async Task APassThatFailsIsKeptForTheTroubleshooter()
    {
        using var host = Open();
        await Settled(host);
        host.Act(c => c.RefreshPrinters());
        await Settled(host);
        host.Act(c => c.SelectPrinter("demo"));
        host.Act(c => c.AddFiles(["a.pdf"], [], []));
        await Settled(host);
        _sheets.Fails = new PrintException(new PrintError.Unreachable("Demo printer", "timed out"));
        host.Act(c => c.Print());
        await Settled(host);

        Assert.NotNull(host.LastFailure);
        Assert.Equal(JobState.Failed, Assert.Single(host.Snapshot.Jobs).State);
    }

    [Fact]
    public async Task SettingsAreWrittenOnceTheEditsPause()
    {
        using var host = Open();
        await Settled(host);
        var edited = new PrintSettings { PaperId = "a5" };
        host.Act(c => c.SetSettings(StateJson.Settings(edited)));

        string file = Path.Combine(_directory, "settings.json");
        for (int i = 0; i < 100 && !(File.Exists(file) && File.ReadAllText(file).Contains("a5")); i++) await Task.Delay(50);
        Assert.Contains("a5", File.ReadAllText(file));
    }

    [Fact]
    public async Task TheCoreIsOnlyEnteredFromTheContextThePosts()
    {
        var context = new QueueContext();
        using var host = Open(context);
        context.Pump();
        host.Act(c => c.AddFiles(["a.pdf"], [], []));

        // The load finishes on the pool, but its answer waits in the context until the view model's thread takes it.
        for (int i = 0; i < 200 && context.Waiting == 0; i++) await Task.Delay(10);
        Assert.True(context.Waiting > 0);
        Assert.Empty(host.Snapshot.Documents);

        while (host.Snapshot.Documents.Count == 0 && context.Waiting > 0) context.Pump();
        Assert.Single(host.Snapshot.Documents);
    }

    [Fact]
    public async Task ClosingTheHostLeavesAJobInTheSpoolerAlone()
    {
        var queued = new HashSet<string>();
        var cancelled = false;
        var finish = new TaskCompletionSource();
        _sheets.While = async (job, _, token) =>
        {
            lock (queued) queued.Add(job.Id);
            try
            {
                await finish.Task.WaitAsync(token);
            }
            catch (OperationCanceledException)
            {
                // What following a spooled job does when it is cancelled: the job leaves the queue.
                cancelled = true;
                lock (queued) queued.Remove(job.Id);
                throw;
            }
        };
        var host = Open();
        await Settled(host);
        host.Act(c => c.RefreshPrinters());
        await Settled(host);
        host.Act(c => c.SelectPrinter("demo"));
        host.Act(c => c.AddFiles(["a.pdf"], [], []));
        await Settled(host);
        host.Act(c => c.Print());
        for (int i = 0; i < 200 && _sheets.Passes.Count == 0; i++) await Task.Delay(10);
        Assert.Single(_sheets.Passes);

        host.Dispose();
        await Task.Delay(200);

        Assert.False(cancelled);
        lock (queued) Assert.Single(queued);
        finish.SetResult();
    }

    [Fact]
    public async Task ATextFileIsLaidOutOnTheChosenPaper()
    {
        using var host = Open();
        await Settled(host);
        host.Act(c => c.SetSettings(StateJson.Settings(new PrintSettings { PaperId = "a4" })));
        host.Act(c => c.AddFiles(["a.txt"], [], []));
        await Settled(host);

        var a4 = PaperSizes.PointsOf("a4")!.Value;
        Assert.Equal(a4, Assert.Single(_loader.Papers));
        var document = Assert.Single(host.Snapshot.Documents);
        Assert.Equal(a4, document.LaidOn);
        Assert.Equal(a4, Assert.Single(document.Loaded.Pages));
        Assert.Null(host.Snapshot.Error);
    }

    [Fact]
    public async Task ADocumentThatIsAlreadyOnThePaperIsLaidOutAgainWithoutAnError()
    {
        // A loader that sets text on the region's paper whatever it was asked for.
        var letter = PaperSizes.PointsOf("letter")!.Value;
        var loader = new RegionLoader(letter);
        using var host = new StateHost(_spooler, loader, _sheets, _system, _directory, null, network: new FakeNetwork());
        await Settled(host);
        host.Act(c => c.SetSettings(StateJson.Settings(new PrintSettings { PaperId = "a4" })));
        host.Act(c => c.AddFiles(["a.txt"], [], []));
        await Settled(host);
        host.Act(c => c.SetSettings(StateJson.Settings(new PrintSettings { PaperId = "letter" })));
        await Settled(host);

        Assert.Null(host.Snapshot.Error);
        var document = Assert.Single(host.Snapshot.Documents);
        Assert.Equal(letter, document.LaidOn);
        Assert.Equal(letter, Assert.Single(document.Loaded.Pages));
    }

    private sealed class RegionLoader(LayoutSize region) : IDocumentLoader
    {
        public Task<LoadedDocument> LoadAsync(string path, CancellationToken token, string? password = null, LayoutSize? paper = null) =>
            Task.FromResult(new LoadedDocument(Path.GetFileName(path), new DocumentKind.Imposed(), [region]));
    }

    [Fact]
    public async Task WhatTheCoreNoLongerListsIsLetGo()
    {
        using var host = Open();
        await Settled(host);
        host.Act(c => c.RefreshPrinters());
        await Settled(host);
        host.Act(c => c.SelectPrinter("demo"));
        host.Act(c => c.AddFiles(["a.pdf", "b.pdf"], [], []));
        await Settled(host);
        Assert.Equal(2, host.TrackedDocuments);

        host.Act(c => c.Remove(1));
        host.Act(c => c.Remove(0));
        Assert.Equal(0, host.TrackedDocuments);

        host.Act(c => c.AddFiles(["a.pdf"], [], []));
        await Settled(host);
        host.Act(c => c.Print());
        await Settled(host);
        var first = Assert.Single(_sheets.Passes).Job;
        host.Act(c => c.Remove(0));
        string jobId = Assert.Single(host.Snapshot.Jobs).Id;

        // The job can be printed again, so its document is still known, and it is the same object.
        Assert.Equal(1, host.TrackedDocuments);
        host.Act(c => c.PrintAgain(jobId));
        await Settled(host);
        Assert.Same(first.Documents![0], _sheets.Passes[^1].Job.Documents![0]);
    }

    [Fact]
    public async Task OneEffectThatThrowsDoesNotLoseTheRestOfTheBatch()
    {
        var network = new FakeNetwork { StartThrows = true };
        using var host = new StateHost(_spooler, _loader, _sheets, _system, _directory, null, network: network);
        await Settled(host);
        _spooler.Queue.Add(Rig.Queue("HP LaserJet", isDefault: true));

        host.Act(c =>
        {
            c.StartNetwork();
            c.RefreshPrinters();
        });
        await Settled(host);

        Assert.Equal("HP LaserJet", Assert.Single(host.Queues).Name);
    }

    [Fact]
    public async Task LazyScanIsNotLookedForWhileTheHostStarts()
    {
        using var host = Open();
        await Settled(host);

        Assert.Equal(0, _system.LazyScanLooks);
        Assert.NotNull(host.Act(c => c.TaskAvailability("scanAndPrint")));
        host.Act(c => c.SetLazyScanInstalled(true));
        Assert.Null(host.Act(c => c.TaskAvailability("scanAndPrint")));
    }

    [Fact]
    public async Task ClosingTheHostWritesTheSettingsWaitingForTheEditsToPause()
    {
        var host = new StateHost(_spooler, _loader, _sheets, _system, _directory, null, network: new FakeNetwork(), saveDelay: TimeSpan.FromMinutes(5));
        await Settled(host);
        host.Act(c => c.SetSettings(StateJson.Settings(new PrintSettings { PaperId = "a5" })));
        string file = Path.Combine(_directory, "settings.json");
        Assert.False(File.Exists(file));

        host.Dispose();

        Assert.Contains("a5", File.ReadAllText(file));
    }

    private sealed class QueueContext : SynchronizationContext
    {
        private readonly Queue<(SendOrPostCallback, object?)> _work = new();

        public int Waiting
        {
            get
            {
                lock (_work) return _work.Count;
            }
        }

        public override void Post(SendOrPostCallback d, object? state)
        {
            lock (_work) _work.Enqueue((d, state));
        }

        public void Pump()
        {
            while (true)
            {
                (SendOrPostCallback, object?) next;
                lock (_work)
                {
                    if (_work.Count == 0) return;
                    next = _work.Dequeue();
                }
                next.Item1(next.Item2);
            }
        }
    }
}
