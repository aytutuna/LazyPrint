using LazyPrint.Core;

namespace LazyPrint.App;

// The tasks: whether each can be started, and what picking one does.
public sealed partial class AppViewModel
{
    private TaskContext TaskContext =>
        new(HasPrinter: SelectedPrinter is not null, LazyScanInstalled: _lazyScanInstalled, AppPlatform.Windows);

    /// <summary>Looks for Lazy Scan again, off the UI thread: the look can take a couple of seconds.</summary>
    public async Task RefreshLazyScanAsync()
    {
        _lazyScanInstalled = await Task.Run(_system.LazyScanInstalled);
        bool installed = _lazyScanInstalled;
        _host.Act(core => core.SetLazyScanInstalled(installed));
    }

    /// <summary>Whether a task can be started now, and if not, why.</summary>
    public TaskAvailability AvailabilityOf(PrintTask task) => TaskCatalog.Availability(task, TaskContext);

    /// <summary>
    /// Picks a task: it starts from the defaults; the printer, paper, color, copies and page choices carry over. The test page prints at once;
    /// Scan and print hands over to Lazy Scan; From your phone opens the Phone window.
    /// </summary>
    public async Task StartTaskAsync(PrintTask task)
    {
        if (!AvailabilityOf(task).IsAvailable) return;
        switch (task)
        {
            case PrintTask.ScanAndPrint:
                try
                {
                    _system.OpenLazyScan();
                }
                catch (Exception e)
                {
                    ShowFailure("Lazy Scan did not open", e.Message);
                }
                return;
            case PrintTask.FromPhone:
                PhoneWindowRequested?.Invoke();
                return;
        }
        string id = task.RawValue();
        await DoAsync(core => core.StartTask(id));
    }

    /// <summary>Leaves the task: the settings stay, no task is current.</summary>
    public void ClearTask() => _host.Act(core => core.ClearTask());
}
