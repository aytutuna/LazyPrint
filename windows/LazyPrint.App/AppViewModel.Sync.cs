using System.Collections.ObjectModel;
using System.Diagnostics;
using System.IO;
using LazyPrint.App.Services;
using LazyPrint.App.State;
using LazyPrint.Core;

namespace LazyPrint.App;

// Following the core: what the window holds is the snapshot's, copied over after every action and every event, plus the
// few things the core has no word for (the files taken from the phone inbox, the recent files, the questions it asks).
public sealed partial class AppViewModel
{
    private readonly object _sync = new();
    private PrintSettings _adopted;
    private readonly HashSet<ulong> _knownDocuments = [];
    private readonly Dictionary<string, JobState> _knownJobs = [];
    private object? _logKey;

    /// <summary>Raised on the view model's thread, after the core handled an action or an event.</summary>
    private void OnChanged()
    {
        bool listChanged;
        lock (_sync)
        {
            var s = S;
            if (s.Settings != _adopted)
            {
                _adopted = s.Settings;
                if (Settings != s.Settings) Settings = s.Settings;
            }
            SyncDocuments(s);
            SyncJobs(s);
            listChanged = SyncPrinters(s);
            FollowFiles(s);
            AskQuestions(s);
        }
        var key = (_host.Queues, _host.Services, _host.IppReads.Count);
        if (listChanged || !Equals(key, _logKey))
        {
            _logKey = key;
            WriteLog();
        }
        NotifyAll();
    }

    private void SyncDocuments(StateSnapshot s)
    {
        var wanted = s.Documents.Select(d => d.Loaded).ToList();
        for (int i = 0; i < wanted.Count; i++)
        {
            if (i < Documents.Count && ReferenceEquals(Documents[i], wanted[i])) continue;
            int at = IndexOfDocument(wanted[i], i + 1);
            if (at >= 0) Documents.Move(at, i);
            else Documents.Insert(i, wanted[i]);
        }
        while (Documents.Count > wanted.Count) Documents.RemoveAt(Documents.Count - 1);
    }

    // LoadedDocument compares by value, so the same file added twice has to be found by reference.
    private int IndexOfDocument(LoadedDocument document, int from = 0)
    {
        for (int i = from; i < Documents.Count; i++)
            if (ReferenceEquals(Documents[i], document)) return i;
        return -1;
    }

    private void SyncJobs(StateSnapshot s)
    {
        // The state machine has no word for a job the printer stopped telling about; the host remembers it.
        var wanted = s.Jobs.Select(job => job.State == JobState.Done && _host.WasUnconfirmed(job.Id) ? job with { Detail = PrintText.SentStatus } : job).ToList();
        for (int i = 0; i < wanted.Count; i++)
        {
            if (i < Jobs.Count && Jobs[i].Id == wanted[i].Id)
            {
                if (Jobs[i] != wanted[i]) Jobs[i] = wanted[i];
            }
            else
            {
                Jobs.Insert(i, wanted[i]);
            }
        }
        while (Jobs.Count > wanted.Count) Jobs.RemoveAt(Jobs.Count - 1);
    }

    // MARK: Files taken from the phone inbox

    // Files moved out of the phone inbox that are not open yet; the same, once open and while the document is in the job; and
    // those whose document was removed but that a job which can be printed again may still draw from the file.
    private readonly HashSet<string> _takenPaths = new(StringComparer.OrdinalIgnoreCase);
    private readonly HashSet<string> _takenOpen = new(StringComparer.OrdinalIgnoreCase);
    private readonly HashSet<string> _takenHeld = new(StringComparer.OrdinalIgnoreCase);

    /// <summary>The files of the jobs that can be printed again, oldest first (as many as the core keeps).</summary>
    private readonly List<HashSet<string>> _keptJobs = [];
    private const int KeptAgain = 10;

    private void FollowFiles(StateSnapshot s)
    {
        var present = new HashSet<string>(s.Documents.Select(d => d.Path), StringComparer.OrdinalIgnoreCase);
        foreach (var document in s.Documents)
        {
            if (!_knownDocuments.Add(document.Id)) continue;
            if (_takenPaths.Remove(document.Path)) _takenOpen.Add(document.Path);
            else Recent.Add(document.Path);
        }
        foreach (string gone in _takenOpen.Where(path => !present.Contains(path)).ToList())
        {
            _takenOpen.Remove(gone);
            _takenHeld.Add(gone);
        }
        foreach (var job in s.Jobs)
        {
            bool known = _knownJobs.TryGetValue(job.Id, out var before);
            _knownJobs[job.Id] = job.State;
            var files = _host.FilesOf(job.Id);
            if (!known)
            {
                _keptJobs.Add([.. files.Select(f => f.Path).Where(path => _takenOpen.Contains(path) || _takenHeld.Contains(path))]);
                if (_keptJobs.Count > KeptAgain) _keptJobs.RemoveAt(0);
            }
            // A PDF is read whole when it opens, so once printed its file can go; a picture is read from its file again for the preview.
            if (job.State == JobState.Done && before != JobState.Done)
            {
                foreach (var (path, isPdf) in files)
                    if (isPdf) DeleteTaken(path);
            }
        }
        ReleaseHeld();
    }

    private void ReleaseHeld()
    {
        foreach (string path in _takenHeld.ToList())
        {
            if (_keptJobs.Any(kept => kept.Contains(path))) continue;
            DeleteTaken(path);
        }
    }

    /// <summary>Deletes the file a document was taken from the phone inbox as; any other document has none.</summary>
    private void DeleteTaken(string path)
    {
        if (!_takenOpen.Remove(path) && !_takenHeld.Remove(path)) return;
        try
        {
            File.Delete(path);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            Trace.TraceWarning($"Could not delete a file from your phone: {e.Message}");
        }
    }

    // MARK: What the core asks the user

    private bool _certificateAsked;
    private bool _passwordAsked;
    private readonly List<Task> _asks = [];

    /// <summary>
    /// Asks the question the core is waiting on, on the view model's thread and not inside the core's call, since the
    /// answer is a window. The core is answered when the user has.
    /// </summary>
    private void AskQuestions(StateSnapshot s)
    {
        if (s.CertificateRequest is not { } certificate)
        {
            _certificateAsked = false;
        }
        else if (!_certificateAsked)
        {
            _certificateAsked = true;
            Ask(async () =>
            {
                bool trusted = ConfirmCertificate is { } confirm && await confirm(certificate.Certificate);
                _certificateAsked = false;
                if (trusted) _host.Act(core => core.TrustCertificate());
                else _host.Act(core => core.DeclineCertificate());
            });
        }

        if (s.PasswordRequest is not { } request)
        {
            _passwordAsked = false;
        }
        else if (!_passwordAsked)
        {
            _passwordAsked = true;
            Ask(async () =>
            {
                string? password = AskPassword is { } ask ? await ask(request.Name, request.Wrong) : null;
                _passwordAsked = false;
                if (password is null) _host.Act(core => core.SkipPassword());
                else _host.Act(core => core.SubmitPassword(password));
            });
        }
    }

    private void Ask(Func<Task> question)
    {
        var done = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        async Task Run()
        {
            try
            {
                await question();
            }
            catch (Exception e)
            {
                Trace.TraceError($"A question to the user failed: {e}");
            }
            finally
            {
                done.SetResult();
            }
        }

        if (_context is not null) _context.Post(_ => _ = Run(), null);
        else _ = Task.Run(Run);
        lock (_asks) _asks.Add(done.Task);
    }

    /// <summary>Completes when the core has nothing in flight and no question to the user is open.</summary>
    internal async Task SettledAsync()
    {
        while (true)
        {
            await _host.WhenIdleAsync();
            Task[] open;
            bool answered;
            lock (_asks)
            {
                // An answer given since the core was last idle may have started more work, so look again.
                answered = _asks.RemoveAll(task => task.IsCompleted) > 0;
                open = [.. _asks];
            }
            if (open.Length == 0 && !answered) return;
            if (open.Length > 0) await Task.WhenAll(open);
        }
    }
}
