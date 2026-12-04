using LazyPrint.App;
using LazyPrint.App.Printing;
using LazyPrint.App.Services;
using LazyPrint.Core;
using Xunit;

namespace LazyPrint.App.Tests;

/// <summary>The documents of a print: their order, removing them, and what the real loader's files plan to.</summary>
public sealed class DocumentListTests
{
    private static string[] Names(Rig rig) => [.. rig.Model.Documents.Select(d => d.Name)];

    [Fact]
    public async Task ADocumentMovesEarlierAndLater()
    {
        using var rig = new Rig();
        await rig.Model.AddFilesAsync(["a.pdf", "b.pdf", "c.pdf"]);

        rig.Model.MoveDocument(rig.Model.Documents[2], -1);
        Assert.Equal(["a.pdf", "c.pdf", "b.pdf"], Names(rig));

        rig.Model.MoveDocument(rig.Model.Documents[0], 1);
        Assert.Equal(["c.pdf", "a.pdf", "b.pdf"], Names(rig));
    }

    [Fact]
    public async Task CancelingTheLoadAddsNothingAndLetsPrintGo()
    {
        using var rig = new Rig();
        rig.Loader.Holds["slow.pdf"] = new TaskCompletionSource().Task;

        var adding = rig.Model.AddFilesAsync(["a.pdf", "slow.pdf"]);
        var waiting = rig.Model.AddFilesAsync(["b.pdf"]);
        Assert.True(rig.Model.IsAddingFiles);
        rig.Model.CancelLoad();
        await adding;
        await waiting;

        // Files that were queued behind the canceled load are not part of it and still go in.
        await rig.Model.SettledAsync();
        Assert.False(rig.Model.IsAddingFiles);
        Assert.Equal(["b.pdf"], Names(rig));
        await rig.Model.AddFilesAsync(["c.pdf"]);
        Assert.Equal(["b.pdf", "c.pdf"], Names(rig));
    }

    [Fact]
    public async Task FilesAddedTogetherEndInTheOrderTheyCameAndPrintWaitsForThem()
    {
        using var rig = new Rig(demo: true);
        await rig.Model.RefreshPrintersAsync();
        await rig.Model.AddFilesAsync(["first.pdf"]);
        Assert.True(rig.Model.CanPrint);

        var slow = new TaskCompletionSource();
        rig.Loader.Holds["slow.pdf"] = slow.Task;
        var one = rig.Model.AddFilesAsync(["slow.pdf"]);
        var two = rig.Model.AddFilesAsync(["quick.pdf"]);

        Assert.True(rig.Model.IsAddingFiles);
        Assert.False(rig.Model.CanPrint);
        Assert.Equal("Opening files…", rig.Model.PrintDisabledReason);
        Assert.Equal("Opening files…", rig.Model.StatusMessage);
        Assert.Equal(["first.pdf"], Names(rig));

        slow.SetResult();
        await Task.WhenAll(one, two);
        Assert.Equal(["first.pdf", "slow.pdf", "quick.pdf"], Names(rig));
        Assert.False(rig.Model.IsAddingFiles);
        Assert.True(rig.Model.CanPrint);
    }

    [Fact]
    public void FoldersAreNamedInTheErrorBarWithWhyTheyWereNotTaken()
    {
        using var rig = new Rig();
        rig.Model.ReportFolders([@"C:\Docs\Taxes", @"C:\Docs\Trip"]);

        Assert.Equal("Not added", rig.Model.ErrorTitle);
        Assert.Equal($"Taxes: {DocumentText.NotSupported}\nTrip: {DocumentText.NotSupported}", rig.Model.ErrorMessage);
    }

    [Fact]
    public async Task EqualDocumentsAreToldApartByReference()
    {
        using var rig = new Rig();
        await rig.Model.AddFilesAsync(["a.pdf", "a.pdf", "b.pdf"]);
        var first = rig.Model.Documents[0];
        var second = rig.Model.Documents[1];
        Assert.Equal(first, second);

        rig.Model.MoveDocument(second, 1);
        Assert.Same(first, rig.Model.Documents[0]);
        Assert.Equal(["a.pdf", "b.pdf", "a.pdf"], Names(rig));
        Assert.Same(second, rig.Model.Documents[2]);

        rig.Model.RemoveDocument(second);
        Assert.Equal(["a.pdf", "b.pdf"], Names(rig));
        Assert.Same(first, rig.Model.Documents[0]);
    }

    [Fact]
    public async Task TheEndsOfTheListStopAMove()
    {
        using var rig = new Rig();
        await rig.Model.AddFilesAsync(["a.pdf", "b.pdf"]);

        rig.Model.MoveDocument(rig.Model.Documents[0], -1);
        rig.Model.MoveDocument(rig.Model.Documents[1], 1);

        Assert.Equal(["a.pdf", "b.pdf"], Names(rig));
    }

    [Fact]
    public async Task ThePageRangeGoesWithTheLastDocumentOnly()
    {
        using var rig = new Rig();
        rig.Loader.Pages = [new LayoutSize(612, 792), new LayoutSize(612, 792)];
        await rig.Model.AddFilesAsync(["a.pdf", "b.pdf"]);
        rig.Model.SetPageRange("1-3");

        rig.Model.RemoveDocument(rig.Model.Documents[0]);
        Assert.Equal("1-3", rig.Model.PageRangeText);

        rig.Model.RemoveDocument(rig.Model.Documents[0]);
        Assert.Equal("", rig.Model.PageRangeText);
        await rig.Model.AddFilesAsync(["c.pdf"]);
        Assert.Equal(2, rig.Model.PageCount);
        Assert.Null(rig.Model.PageRangeError);
    }

    [Fact]
    public async Task ARemovedDocumentTakesItsPagesOutOfThePlan()
    {
        using var rig = new Rig();
        rig.Loader.Pages = [new LayoutSize(612, 792), new LayoutSize(612, 792)];
        await rig.Model.AddFilesAsync(["a.pdf", "b.pdf"]);
        Assert.Equal(4, rig.Model.PageCount);

        rig.Model.RemoveDocument(rig.Model.Documents[0]);

        Assert.Equal(["b.pdf"], Names(rig));
        Assert.Equal(2, rig.Model.PageCount);
        Assert.Equal("Print 2 sheets", rig.Model.PrintLabel);
    }

    [Fact]
    public async Task NothingChangesWhileAJobIsRunning()
    {
        using var rig = new Rig();
        rig.Spooler.Queue.Add(Rig.Queue("HP LaserJet", isDefault: true));
        var printing = new TaskCompletionSource();
        var slow = new SlowSheetPrinter(printing.Task);
        var busy = new AppViewModel(rig.Spooler, rig.Loader, slow, rig.Diagnostics, rig.Directory);
        await busy.RefreshPrintersAsync();
        await busy.AddFilesAsync(["a.pdf", "b.pdf"]);

        var job = busy.PrintAsync();
        busy.MoveDocument(busy.Documents[1], -1);
        busy.RemoveDocument(busy.Documents[0]);
        printing.SetResult();
        await job;

        Assert.Equal(["a.pdf", "b.pdf"], busy.Documents.Select(d => d.Name));
    }

    [Fact]
    public async Task RealFilesPlanTheirSheets()
    {
        using var rig = new Rig();
        var model = new AppViewModel(rig.Spooler, new DocumentLoader(), rig.Sheets, rig.Diagnostics, rig.Directory);
        model.Settings.PaperId = "letter";
        model.SettingsEdited();

        await model.AddFilesAsync([DocumentFixtures.PathOf("mixed.pdf"), DocumentFixtures.PathOf("halves-300dpi.png")]);

        Assert.Equal(["mixed.pdf", "halves-300dpi.png"], model.Documents.Select(d => d.Name));
        Assert.Equal(4, model.PageCount);
        var plan = model.Plan()!;
        Assert.Equal(4, plan.Plan.Sheets.Count);
        Assert.Equal("Print 4 sheets", model.PrintLabel);
        // Shrinking a page to the margin is what was asked for, so it is not a note.
        Assert.Empty(plan.Notes);
    }

    [Fact]
    public async Task TheSheetsAreSavedAsOnePdfWithNoPrinter()
    {
        using var rig = new Rig();
        var loader = new DocumentLoader();
        var model = new AppViewModel(rig.Spooler, loader, rig.Sheets, rig.Diagnostics, rig.Directory);
        Assert.Equal("Add files to save", model.SavePdfDisabledReason);
        model.Settings.PaperId = "letter";
        model.Settings.Copies = 3;
        model.SettingsEdited();
        await model.AddFilesAsync([DocumentFixtures.PathOf("mixed.pdf"), DocumentFixtures.PathOf("halves-300dpi.png")]);

        Assert.Null(model.SavePdfDisabledReason);
        var job = model.SaveJob()!;
        byte[] pdf = await StaWork.Run(() => SheetPdf.Make(job, SheetPdf.AllSides(job), loader, loader));

        using var saved = PdfiumDocument.Open(pdf)!;
        Assert.Equal(4, saved.PageCount);
        Assert.Equal((612, 792), saved.PageSize(0));
    }

    [Fact]
    public async Task ATwoSidedJobIsSavedAsFrontsAndBacksInOrderWithNoPrinter()
    {
        using var rig = new Rig();
        var model = new AppViewModel(rig.Spooler, new DocumentLoader(), rig.Sheets, rig.Diagnostics, rig.Directory);
        await model.StartTaskAsync(PrintTask.Booklet);
        model.Settings.PaperId = "letter";
        model.SettingsEdited();
        await model.AddFilesAsync([DocumentFixtures.PathOf("mixed.pdf")]);

        var job = model.SaveJob()!;
        var sides = SheetPdf.AllSides(job);

        var sheet = Assert.Single(job.Plan.Plan.Sheets);
        Assert.True(job.Plan.Plan.Duplex);
        Assert.False(job.Plan.ManualDuplex);
        Assert.Equal([sheet.Front, sheet.Back], sides.Select(s => s.Side));
        Assert.All(sides, s => Assert.False(s.Turned || s.Marked));
    }

    [Fact]
    public async Task ARefusedFileSaysWhyAndTheOthersGoIn()
    {
        using var rig = new Rig();
        var model = new AppViewModel(rig.Spooler, new DocumentLoader(), rig.Sheets, rig.Diagnostics, rig.Directory);

        await model.AddFilesAsync([DocumentFixtures.PathOf("locked.pdf"), DocumentFixtures.PathOf("red-letter.pdf")]);

        Assert.Equal(["red-letter.pdf"], model.Documents.Select(d => d.Name));
        Assert.Equal("Left out", model.ErrorTitle);
        Assert.Equal("locked.pdf is locked, so it was left out.", model.ErrorMessage);
    }

    [Fact]
    public async Task TheCutMarksOfAPhotoPrintAreDrawnOnItsSheet()
    {
        using var rig = new Rig();
        var model = new AppViewModel(rig.Spooler, new DocumentLoader(), rig.Sheets, rig.Diagnostics, rig.Directory);
        await model.StartTaskAsync(PrintTask.Photos);
        model.Settings.PhotoSizeId = "4x6";
        model.Settings.PaperId = "letter";
        model.SettingsEdited();
        await model.AddFilesAsync([DocumentFixtures.PathOf("halves-300dpi.png")]);
        var marked = model.Plan()!.Plan.Sheets[0].Front.CutCells;
        model.Settings.CutMarks = false;
        model.SettingsEdited();

        Assert.NotEmpty(marked);
        Assert.Empty(model.Plan()!.Plan.Sheets[0].Front.CutCells);
    }

    private sealed class SlowSheetPrinter(Task release) : ISheetPrinter
    {
        public async Task PrintAsync(SheetJob job, int pass, IProgress<JobStatus> progress, CancellationToken token) => await release;
    }
}
