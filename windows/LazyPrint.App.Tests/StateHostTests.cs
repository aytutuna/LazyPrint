using System.IO;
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
