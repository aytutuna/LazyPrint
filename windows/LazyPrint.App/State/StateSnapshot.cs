using LazyPrint.Core;

namespace LazyPrint.App.State;

/// <summary>A document in the job. <paramref name="Loaded"/> is the loader's own object, so what the loader keeps of the file stays with it.</summary>
/// <param name="LaidOn">The paper a text document is laid out on; null for any other.</param>
internal sealed record StateDocument(ulong Id, string Path, LoadedDocument Loaded, LayoutSize? LaidOn);

/// <summary>An error or a notice for the bar above the content.</summary>
internal sealed record AppError(string Title, string Detail, PrinterProblem? Problem, bool SuggestsTroubleshooter, bool IsNotice);

/// <summary>The card of a two-sided job done by hand.</summary>
internal sealed record DuplexCard(DuplexStep Step, string Text, int Sheets);

/// <summary>A printer's certificate the user is asked about; answered with <c>TrustCertificate</c> or <c>DeclineCertificate</c> on the core.</summary>
internal sealed record CertificateRequest(IppCertificateException Certificate, string Name, string? DeviceUuid);

/// <summary>A locked PDF the alert asks the password of.</summary>
internal sealed record PasswordRequest(string Name, bool Wrong);

/// <summary>
/// Everything a view shows, as of one moment: what the core's snapshot says, with the printers, documents, settings and
/// presets as the C# types the rest of the app uses.
/// </summary>
internal sealed record StateSnapshot(
    ulong Revision,
    IReadOnlyList<PrinterInfo> Printers,
    PrinterInfo? SelectedPrinter,
    PrinterCapabilities? Capabilities,
    PrintSettings Settings,
    PrintTask? Task,
    PrintTask? CurrentTask,
    IReadOnlyList<UserPreset> UserPresets,
    string? AppliedPreset,
    IReadOnlyList<StateDocument> Documents,
    string PageRange,
    string? PageRangeError,
    int PreviewSide,
    DuplexCard? DuplexCard,
    IReadOnlyList<JobRecord> Jobs,
    AppError? Error,
    string? SentMessage,
    CertificateRequest? CertificateRequest,
    PasswordRequest? PasswordRequest,
    bool IsBusy,
    bool IsAddingFiles,
    bool CanCancelJob,
    string PrintLabel,
    string? PrintDisabledReason,
    string Status,
    string StatusAccessible,
    Lazy<JobPlan?> LazyPlan)
{
    /// <summary>The sheets the settings make of the documents, planned in C# from the snapshot; null with nothing to print.</summary>
    public JobPlan? Plan => LazyPlan.Value;
}
