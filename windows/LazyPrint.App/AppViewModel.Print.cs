using System.IO;
using LazyPrint.App.Printing;
using LazyPrint.App.Services;
using LazyPrint.App.State;
using LazyPrint.Core;

namespace LazyPrint.App;

/// <summary>Where a two-sided job done by hand waits for the user.</summary>
public enum DuplexStep
{
    /// <summary>No such job is waiting.</summary>
    None,
    /// <summary>The fronts are printed; the stack goes back in the tray.</summary>
    Reload,
    /// <summary>The check sheet's front is printed; the sheet goes back in the tray.</summary>
    CheckBack,
    /// <summary>Both sides of the check sheet are printed; the user says how the arrows point.</summary>
    CheckAnswer,
}

// Documents and printing: the pages to print, what the settings make of them, and the job that goes to the printer. The
// core keeps the job; each call here is one of its actions, and the Task it returns completes when the work it started has.
public sealed partial class AppViewModel
{
    private async Task DoAsync(Action<uniffi.lazyprint_state_ffi.StateCore> action)
    {
        _host.Act(action);
        await SettledAsync();
    }

    /// <summary>The pages of all documents, which the page range counts along.</summary>
    public int PageCount => S.Documents.Sum(document => document.Loaded.Pages.Count);

    /// <summary>The page range's problem ("Page 9 is past the end (8 pages)"); null when it is empty or fine.</summary>
    public string? PageRangeError => S.PageRangeError;

    public void SetPageRange(string text) => _host.Act(core => core.SetPageRange(text));

    /// <summary>
    /// Opens the files and adds them to the documents. A file that cannot be read is reported and the others still go in.
    /// While a job runs or waits for its backs the files wait, and are added when it ends.
    /// </summary>
    public Task AddFilesAsync(IEnumerable<string> paths)
    {
        string[] files = [.. paths];
        _host.Act(core => core.AddFiles(files, [], []));
        // While a job holds the documents the files only wait, and the job's own work is not theirs to wait for.
        return IsBusy || IsWaitingForBacks ? Task.CompletedTask : SettledAsync();
    }

    /// <summary>A drop or paste of nothing but folders: each is named in the error bar with why it was not taken.</summary>
    public void ReportFolders(IEnumerable<string> folders)
    {
        string[] names = [.. folders.Select(f => Path.GetFileName(f) ?? f)];
        string[] reasons = [.. names.Select(_ => DocumentText.NotSupported)];
        _host.Act(core => core.ReportNotAdded(names, reasons));
    }

    /// <summary>Stops opening files; what was already opened for the load is not added.</summary>
    public void CancelLoad()
    {
        _host.CancelLoads();
        _host.Act(core => core.CancelLoad());
    }

    /// <summary>Why the documents cannot be removed or moved; null when they can. The preview is of the job that waits for its backs.</summary>
    public string? DocumentsLockedReason => IsBusy ? "Printing…" : IsWaitingForBacks ? PrintText.FinishTwoSided : null;

    /// <summary>The same, and while files are still opening, when the strip and the picker stay off.</summary>
    public string? DocumentsEditLockedReason => DocumentsLockedReason ?? (IsAddingFiles ? "Opening files…" : null);

    public void RemoveDocument(LoadedDocument document)
    {
        int at = IndexOfDocument(document);
        if (DocumentsEditLockedReason is not null || at < 0) return;
        _host.Act(core => core.Remove((uint)at));
    }

    /// <summary>Moves a document earlier (negative) or later in the run; the end of the list stops it.</summary>
    public void MoveDocument(LoadedDocument document, int offset)
    {
        int at = IndexOfDocument(document);
        if (DocumentsEditLockedReason is not null || at < 0) return;
        _host.Act(core => core.MoveDocument((uint)at, offset));
    }

    /// <summary>Turns every page of a document a quarter turn (-1 left, 1 right). The document is replaced by a turned one in the same place.</summary>
    public void TurnDocument(LoadedDocument document, int quarter)
    {
        int at = IndexOfDocument(document);
        if (DocumentsEditLockedReason is not null || at < 0) return;
        _host.Act(core => core.Turn((uint)at, quarter));
    }

    /// <summary>Turns the pages (as the plan names them, by document and page) a quarter turn: every page on the sides that show them.</summary>
    public void TurnPages(IEnumerable<SourcePage> pages, int quarter)
    {
        if (S.Plan is not { } plan) return;
        var wanted = pages.ToHashSet();
        var sides = plan.Plan.Sheets.SelectMany(sheet => sheet.Back is { } back ? new[] { sheet.Front, back } : [sheet.Front]).ToList();
        uint[] shown = [.. Enumerable.Range(0, sides.Count).Where(i => sides[i].Placements.Any(p => wanted.Contains(p.Page))).Select(i => (uint)i)];
        if (shown.Length > 0) _host.Act(core => core.TurnPages(shown, quarter));
    }

    /// <summary>The sheets the settings make of the documents; null with nothing to print. A range that does not parse keeps the last one that did, so the preview stays while it is typed.</summary>
    public JobPlan? Plan() => S.Plan;

    /// <summary>What the Print button says it does: "Print", "Print 5 sheets", "Print 5 sheets × 3", "Print the fronts".</summary>
    public string PrintLabel => S.PrintLabel;

    /// <summary>Why Print is greyed out; null when it can run.</summary>
    public string? PrintDisabledReason => S.PrintDisabledReason;

    public bool CanPrint => PrintDisabledReason is null;

    /// <summary>Why the sheets cannot be saved as a PDF; null when they can. No printer is needed.</summary>
    public string? SavePdfDisabledReason =>
        IsBusy ? "Printing…"
        : IsAddingFiles ? "Opening files…"
        : IsWaitingForBacks ? PrintText.FinishTwoSided
        : S.Documents.Count == 0 ? "Add files to save"
        : PageRangeError is { } error ? error
        : null;

    /// <summary>
    /// The job the saved PDF is laid out from: the plan of the settings for the selected printer's paper, one copy, no printer
    /// to send it to. Two-sided sheets stay as front and back, whatever the printer does, since the file is printed elsewhere.
    /// </summary>
    public SheetJob? SaveJob() => _host.CurrentSheetJob();

    public void ReportSaved(string path) => ShowNotice("Saved as PDF", Path.GetFileName(path));

    public void ReportNotSaved(string reason) => ShowFailure("Not saved", reason);

    /// <summary>The job being followed is in the system's print queue, which keeps it when the app closes.</summary>
    public bool JobIsInSpooler =>
        IsBusy && SelectedPrinter is { Route: PrinterRoute.System }
        && S.Jobs.FirstOrDefault() is { State: JobState.Waiting or JobState.Printing or JobState.NeedsUser };

    /// <summary>The worst problem of the printer in use (paused, offline, out of paper); Print still works, as the queue takes the job.</summary>
    public string? PrinterTrouble => SelectedPrinter?.Problems.FirstOrDefault(p => p.IsError)?.Title;

    public Task PrintAsync() => DoAsync(core => core.Print());

    /// <summary>The test page goes straight to the printer in use.</summary>
    public Task PrintTestPageAsync() => DoAsync(core => core.PrintTestPage());

    /// <summary>Stops the job being printed; the printer keeps what it already took.</summary>
    public void CancelJob() => _host.Act(core => core.CancelRunningJob());

    /// <summary>Stops the job being printed and returns once its pass has ended, so closing the app does not leave it in the queue. False when there was no job to stop.</summary>
    public async Task<bool> CancelJobAndWaitAsync()
    {
        if (!IsBusy) return false;
        await DoAsync(core => core.CancelRunningJob());
        return true;
    }

    /// <summary>The Jobs tab's Cancel for a job still going.</summary>
    public void CancelJob(string id) => _host.Act(core => core.CancelJob(id));

    /// <summary>The Jobs tab's Print again: the job is planned once more from what it was made of, with what is known of the printer now.</summary>
    public Task PrintAgainAsync(string id) => DoAsync(core => core.PrintAgain(id));

    /// <summary>The folder the demo printer put a job's sides in; null for any other job.</summary>
    public string? DemoFolderOf(string id) => Demo.Folders.GetValueOrDefault(id);

    /// <summary>Shows the demo printer's folder of a job in Explorer.</summary>
    public void ShowDemoFolder(string id)
    {
        if (DemoFolderOf(id) is not { } folder) return;
        try
        {
            _system.OpenFolder(folder);
        }
        catch (Exception e)
        {
            ShowFailure("Show folder", e.Message);
        }
    }

    // MARK: Two-sided by hand

    /// <summary>The step the two-sided card is on; <see cref="DuplexStep.None"/> hides the card.</summary>
    public DuplexStep ManualStep => S.DuplexCard?.Step ?? DuplexStep.None;

    /// <summary>A two-sided job has printed its fronts and waits for its backs.</summary>
    public bool IsWaitingForBacks => S.DuplexCard is not null;

    /// <summary>The card's heading.</summary>
    public string ManualTitle => ManualStep == DuplexStep.Reload ? PrintText.LoadBacks : ManualDuplexText.CheckTitle;

    /// <summary>The paper path of the printer on the card has the stack turned over to go back (else it goes back as it lies).</summary>
    public bool StackIsTurnedOver => S.DuplexCard is null || SelectedPrefs.PaperPath.TurnStackOver;

    /// <summary>What the card tells the user to do: how the stack goes back, or the check's question.</summary>
    public string ManualText => S.DuplexCard?.Text ?? "";

    /// <summary>The user put the stack back: the backs go to the printer in the order the paper path asks for.</summary>
    public Task PrintBacksAsync() => DoAsync(core => core.PrintBacks());

    /// <summary>Prints the check sheet's front, a big 1 with an arrow to its top edge.</summary>
    public Task CheckDuplexAsync() => DoAsync(core => core.CheckDuplex());

    /// <summary>Prints the check sheet's back as a back is printed with the paper path assumed: turned when it says so.</summary>
    public Task PrintCheckBackAsync() => DoAsync(core => core.PrintCheckBack());

    /// <summary>
    /// The user's answer to the check: the paper path it teaches is kept for the printer and the backs are planned again
    /// with it. Both numbers on one side means the stack goes back the other way, so the card asks to check again.
    /// </summary>
    public void AnswerDuplexCheck(DuplexCheckAnswer answer)
    {
        string name = answer.ToString();
        _host.Act(core => core.AnswerDuplexCheck(name));
    }

    /// <summary>Gives up on the backs; the fronts stay printed.</summary>
    public void CancelManualDuplex() => _host.Act(core => core.CancelManualDuplex());
}
