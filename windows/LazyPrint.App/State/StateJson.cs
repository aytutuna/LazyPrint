using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using LazyPrint.App.Services;
using LazyPrint.Core;

namespace LazyPrint.App.State;

/// <summary>
/// The state machine's JSON (see the doc comment of core/lazyprint-state-ffi) and the C# types it stands for. Field names
/// are the Rust ones; an enum that carries data is {"t": name, "c": payload}. Settings, presets and printer prefs are the
/// settings files' own format, which <see cref="StoreFiles"/> already reads and writes.
/// </summary>
internal static class StateJson
{
    // MARK: Small helpers

    private static JsonObject Tag(string name, JsonNode? content = null)
    {
        var tagged = new JsonObject { ["t"] = name };
        if (content is not null) tagged["c"] = content;
        return tagged;
    }

    public static JsonArray ArrayOf<T>(IEnumerable<T> items, Func<T, JsonNode?> map) => new([.. items.Select(map)]);

    private static JsonArray Strings(IEnumerable<string> items) => ArrayOf(items, s => JsonValue.Create(s));

    private static JsonNode? Optional(string? text) => text is null ? null : JsonValue.Create(text);

    public static JsonElement Property(this JsonElement element, string name) =>
        element.TryGetProperty(name, out var value) ? value : throw new JsonException($"No \"{name}\" in {element.GetRawText()}");

    public static bool IsNull(this JsonElement element, string name) =>
        !element.TryGetProperty(name, out var value) || value.ValueKind == JsonValueKind.Null;

    public static string Text(this JsonElement element, string name) => element.Property(name).GetString() ?? "";

    public static string? TextOrNull(this JsonElement element, string name) =>
        element.IsNull(name) ? null : element.Property(name).GetString();

    public static int Number(this JsonElement element, string name) => element.Property(name).GetInt32();

    public static bool Flag(this JsonElement element, string name) => element.Property(name).GetBoolean();

    public static List<T> List<T>(this JsonElement element, string name, Func<JsonElement, T> map) =>
        [.. element.Property(name).EnumerateArray().Select(map)];

    public static List<string> TextList(this JsonElement element, string name) => element.List(name, e => e.GetString() ?? "");

    /// <summary>The variant name of an enum written as {"t": name, "c": payload}.</summary>
    public static string Variant(this JsonElement element) => element.Text("t");

    // MARK: Events, from the platform's side

    public static string Event(string name, JsonNode? content = null) => Tag(name, content).ToJsonString();

    public static JsonObject Queue(SystemPrinter queue) => new()
    {
        ["name"] = queue.Name,
        ["model"] = queue.Model,
        ["port"] = queue.Port,
        ["is_default"] = queue.IsDefault,
        ["is_virtual"] = queue.IsVirtual,
        ["states"] = Strings(queue.States.Select(s => s.ToString())),
        ["uuid"] = queue.Uuid,
    };

    public static JsonObject Service(IppService service) => new()
    {
        ["instance_name"] = service.InstanceName,
        ["secure"] = service.Secure,
        ["host_name"] = service.HostName,
        ["addresses"] = Strings(service.Addresses),
        ["port"] = service.Port,
        ["text_attributes"] = Strings(service.TextAttributes),
    };

    public static JsonObject Address(PrinterAddress address) => new()
    {
        ["secure"] = address.Secure,
        ["host"] = address.Host,
        ["port"] = address.Port,
        ["resource_path"] = address.ResourcePath,
    };

    public static JsonObject Check(AddressCheck check) => new()
    {
        ["address"] = Address(check.Address),
        ["capabilities"] = check.Capabilities is { } capabilities ? Capabilities(capabilities) : null,
        ["certificate"] = check.Certificate is { } certificate ? Certificate(certificate) : null,
        ["error"] = check.Error,
    };

    public static JsonObject Certificate(IppCertificateException certificate) => new()
    {
        ["verdict"] = certificate.Verdict.ToString(),
        ["device_name"] = certificate.DeviceName,
        ["device_uuid"] = certificate.DeviceUuid,
        ["authority"] = certificate.Authority,
        ["fingerprint"] = certificate.Fingerprint,
        ["previous"] = certificate.Previous is { } previous ? Trusted(previous) : null,
        ["subject"] = certificate.Subject,
    };

    private static JsonObject Trusted(IppTrustedCertificate trusted) => new()
    {
        ["fingerprint"] = trusted.Fingerprint,
        ["device_uuid"] = trusted.DeviceUuid,
        ["addresses"] = Strings(trusted.Addresses),
        ["name"] = trusted.Name,
        ["trusted"] = trusted.Trusted is { } when ? JsonValue.Create(when.ToString("O")) : null,
    };

    public static JsonObject Loaded(LoadedDocument document, bool relayable) => new()
    {
        ["document"] = Document(document),
        ["relayable"] = relayable,
    };

    private static JsonObject Document(LoadedDocument document) => new()
    {
        ["name"] = document.Name,
        ["kind"] = document.Kind switch
        {
            DocumentKind.Pdf pdf => Tag("Pdf", new JsonObject { ["encrypted"] = pdf.Encrypted }),
            DocumentKind.Photo => Tag("Photo"),
            _ => Tag("Imposed"),
        },
        ["pages"] = ArrayOf(document.Pages, p => new JsonObject { ["width"] = p.Width, ["height"] = p.Height }),
        ["turns"] = ArrayOf(document.Turns, t => JsonValue.Create(t)),
    };

    /// <summary>
    /// What a printer reports of a pass. The state machine has no word for "unconfirmed" (the printer stopped telling, so
    /// the job may not be printed): <see cref="StateHost.WasUnconfirmed"/> keeps it.
    /// </summary>
    public static JsonObject Status(JobStatus status) => new()
    {
        ["state"] = status.State.ToString(),
        ["sides_done"] = status.SidesDone,
        ["detail"] = status.Detail,
        ["cancelable"] = true,
    };

    /// <summary>How a pass ended; null is that it did.</summary>
    public static JsonObject Outcome(Exception? error) => error switch
    {
        null => Tag("Done"),
        OperationCanceledException => Tag("Canceled"),
        PrintException print => Failed(Tag("Print", PrintErrorJson(print.Error))),
        PrinterProblemException problem => Failed(Tag("Problem", Problem(problem.Problem))),
        IppCertificateException certificate => Failed(Tag("Certificate", Certificate(certificate))),
        _ => Failed(Tag("Other", error.Message)),
    };

    private static JsonObject Failed(JsonObject reason) => Tag("Failed", reason);

    private static JsonObject PrintErrorJson(PrintError error) => error switch
    {
        PrintError.Unreachable e => Tag("Unreachable", new JsonObject { ["name"] = e.Name, ["reason"] = e.Reason }),
        PrintError.LostContact e => Tag("LostContact", new JsonObject { ["name"] = e.Name }),
        PrintError.Refused e => Tag("Refused", new JsonObject { ["status"] = (int)e.Status, ["detail"] = e.Detail }),
        PrintError.Unreadable e => Tag("Unreadable", e.Sentence),
        PrintError.BadResponse => Tag("BadResponse"),
        PrintError.NeedsDriver => Tag("NeedsDriver"),
        PrintError.Busy => Tag("Busy"),
        PrintError.CertificateChanged => Tag("CertificateChanged"),
        PrintError.NeedsSignIn => Tag("NeedsSignIn"),
        PrintError.BadRaster => Tag("BadRaster"),
        PrintError.NoPrinter => Tag("NoPrinter"),
        _ => Tag("Unreadable", error.Message),
    };

    private static JsonObject Problem(PrinterProblem problem) => new()
    {
        ["title"] = problem.Title,
        ["advice"] = problem.Advice,
        ["is_error"] = problem.IsError,
    };

    // MARK: Capabilities

    public static JsonObject Capabilities(PrinterCapabilities c) => new()
    {
        ["name"] = c.Name,
        ["make_and_model"] = c.MakeAndModel,
        ["uuid"] = c.Uuid,
        ["ipp_versions_supported"] = ArrayOf(c.IppVersionsSupported, v => new JsonObject { ["major"] = (int)v.Major, ["minor"] = (int)v.Minor }),
        ["state"] = c.State.ToString(),
        ["state_reasons"] = Strings(c.StateReasons),
        ["state_message"] = c.StateMessage,
        ["is_accepting_jobs"] = c.IsAcceptingJobs,
        ["page_ranges_supported"] = c.PageRangesSupported,
        ["document_formats_supported"] = Strings(c.DocumentFormatsSupported),
        ["sides_supported"] = Strings(c.SidesSupported),
        ["print_color_modes_supported"] = Strings(c.PrintColorModesSupported),
        ["copies_supported"] = new JsonArray(c.CopiesSupported.Lower, c.CopiesSupported.Upper),
        ["multiple_document_handling_supported"] = Strings(c.MultipleDocumentHandlingSupported),
        ["media_col_supported"] = Strings(c.MediaColSupported),
        ["media"] = new JsonObject
        {
            ["media_col_database"] = ArrayOf(c.MediaColDatabase, Entry),
            ["media_col_ready"] = ArrayOf(c.MediaColReady, Entry),
            ["media_ready"] = Strings(c.MediaReady),
            ["media_supported"] = Strings(c.MediaSupported),
            ["custom_paper"] = c.CustomPaper is { } range
                ? new JsonObject
                {
                    ["min_width"] = range.MinWidth, ["max_width"] = range.MaxWidth,
                    ["min_height"] = range.MinHeight, ["max_height"] = range.MaxHeight,
                }
                : null,
        },
        ["media_type_supported"] = Strings(c.MediaTypeSupported),
        ["media_source_supported"] = Strings(c.MediaSourceSupported),
        ["print_quality_supported"] = ArrayOf(c.PrintQualitySupported, q => JsonValue.Create(q)),
        ["print_scaling_supported"] = Strings(c.PrintScalingSupported),
        ["output_bin_default"] = c.OutputBinDefault,
        ["output_trays"] = Strings(c.OutputTrays),
        ["pwg_raster_resolutions"] = ArrayOf(c.PwgRasterResolutions, r => new JsonArray(r.X, r.Y)),
        ["pwg_raster_types"] = Strings(c.PwgRasterTypes),
        ["pwg_raster_sheet_back"] = c.PwgRasterSheetBack,
        ["urf_supported"] = Strings(c.UrfSupported),
        ["supplies"] = ArrayOf(c.Supplies, s => new JsonObject
        {
            ["name"] = s.Name, ["color"] = s.Color, ["supply_type"] = s.Type, ["level"] = s.Level,
            ["low_level"] = s.LowLevel, ["high_level"] = s.HighLevel,
        }),
        ["more_info"] = c.MoreInfo,
        ["supply_info_uri"] = c.SupplyInfoUri,
    };

    private static JsonObject Entry(MediaEntry entry) => new()
    {
        ["width"] = entry.Width,
        ["height"] = entry.Height,
        ["is_variable"] = entry.IsVariable,
        ["margins"] = entry.Margins is { } m
            ? new JsonObject { ["top"] = m.Top, ["left"] = m.Left, ["bottom"] = m.Bottom, ["right"] = m.Right }
            : null,
        ["media_type"] = entry.Type,
        ["source"] = entry.Source,
        ["attributes"] = ArrayOf(entry.Attributes, Member),
    };

    private static JsonObject Member(IppAttribute attribute) => new()
    {
        ["name"] = attribute.Name,
        ["values"] = ArrayOf(attribute.Values, MemberValue),
    };

    // The state machine keeps the values a media-col takes; any text-like one is a keyword to it, and what it cannot use is "other".
    private static JsonObject MemberValue(IppValue value) => value switch
    {
        IppValue.Integer v => Tag("Integer", v.Value),
        IppValue.Name v => Tag("Name", v.Value),
        IppValue.Text v => Tag("Text", v.Value),
        IppValue.Octets v => Tag("Octets", ArrayOf(v.Value, b => JsonValue.Create(b))),
        IppValue.Collection v => Tag("Collection", ArrayOf(v.Members, Member)),
        IppValue.Keyword v => Tag("Keyword", v.Value),
        IppValue.Uri v => Tag("Keyword", v.Value),
        IppValue.UriScheme v => Tag("Keyword", v.Value),
        IppValue.MimeType v => Tag("Keyword", v.Value),
        IppValue.Charset v => Tag("Keyword", v.Value),
        IppValue.Language v => Tag("Keyword", v.Value),
        _ => Tag("Other", value.ToString()),
    };

    // MARK: Settings

    /// <summary>The settings as the state machine takes them: the settings file's keys and the three the file leaves out.</summary>
    public static string Settings(PrintSettings settings)
    {
        var node = JsonSerializer.SerializeToNode(settings, StoreFiles.JsonOptions)!.AsObject();
        node["copies"] = settings.Copies;
        node["pageSelection"] = JsonNamingPolicy.CamelCase.ConvertName(settings.PageSelection.ToString());
        node["reverseOrder"] = settings.ReverseOrder;
        return node.ToJsonString();
    }

    public static PrintSettings Settings(JsonElement element)
    {
        var settings = StoreFiles.Decode<PrintSettings>(Encoding.UTF8.GetBytes(element.GetRawText()));
        settings.Copies = element.TryGetProperty("copies", out var copies) && copies.TryGetInt32(out int n) ? n : 1;
        settings.PageSelection = element.TryGetProperty("pageSelection", out var selection)
            && Enum.TryParse<PageSelection>(selection.GetString(), ignoreCase: true, out var picked) ? picked : PageSelection.All;
        settings.ReverseOrder = element.TryGetProperty("reverseOrder", out var reverse) && reverse.ValueKind == JsonValueKind.True;
        return settings;
    }

    /// <summary>A settings file's text, read the way the stores read it.</summary>
    public static T FileOf<T>(string text) where T : class => StoreFiles.Decode<T>(Encoding.UTF8.GetBytes(text));

    public static string FileText<T>(T value) => JsonSerializer.Serialize(value, StoreFiles.JsonOptions);

    // MARK: From the state machine

    public static PrinterAddress Address(JsonElement e) =>
        PrinterAddress.Create(e.Flag("secure"), e.Text("host"), e.Number("port"), e.Text("resource_path"))
        ?? throw new JsonException("A printer address is not usable.");

    public static IppEndpoint Endpoint(JsonElement e) => new()
    {
        Key = e.Text("key"),
        Name = e.Text("name"),
        Txt = Txt(e.Property("txt")),
        Addresses = e.List("addresses", Address),
        InstanceNames = e.TextList("instance_names"),
    };

    private static IppTxtRecord Txt(JsonElement e) => new()
    {
        ResourcePath = e.Text("resource_path"),
        Model = e.TextOrNull("model"),
        Product = e.TextOrNull("product"),
        DocumentFormats = e.TextList("document_formats"),
        Color = e.IsNull("color") ? null : e.Flag("color"),
        Duplex = e.IsNull("duplex") ? null : e.Flag("duplex"),
        Uuid = e.TextOrNull("uuid"),
        AdminUrl = e.TextOrNull("admin_url"),
        Note = e.TextOrNull("note"),
        Urf = e.TextList("urf"),
        Tls = e.TextOrNull("tls"),
        Kind = e.TextList("kind"),
        PaperMax = e.TextOrNull("paper_max"),
    };

    public static IppCertificateException Certificate(JsonElement e) => new(
        Enum.Parse<IppTrustVerdict>(e.Text("verdict")), e.Text("device_name"), e.TextOrNull("device_uuid"), e.Text("authority"),
        e.Text("fingerprint"), e.Text("subject"), e.IsNull("previous") ? null : Trusted(e.Property("previous")));

    private static IppTrustedCertificate Trusted(JsonElement e) => new()
    {
        Fingerprint = e.Text("fingerprint"),
        DeviceUuid = e.Text("device_uuid"),
        Addresses = e.TextList("addresses"),
        Name = e.Text("name"),
        Trusted = e.Property("trusted") is { ValueKind: JsonValueKind.String } when && DateTimeOffset.TryParse(when.GetString(), out var parsed) ? parsed : null,
    };

    public static PrinterProblem Problem(JsonElement e) => new(e.Text("title"), e.Text("advice"), e.Flag("is_error"));

    public static PrinterInfo Printer(JsonElement e) => new(
        e.Text("id"), e.Text("name"), e.TextOrNull("model"), e.TextOrNull("address"),
        Enum.Parse<PrinterRoute>(e.Text("route")),
        e.IsNull("ipp_endpoint") ? null : Endpoint(e.Property("ipp_endpoint")),
        e.Flag("is_default"), Enum.Parse<PrinterState>(e.Text("state")),
        e.List("problems", Problem),
        e.List("supplies", s => new Supply(s.Text("name"), s.TextOrNull("color"), s.IsNull("level") ? null : s.Number("level"), s.Flag("is_low"))),
        e.IsNull("queue") ? null : new QueueStatus(Enum.Parse<PrinterState>(e.Property("queue").Text("state")), e.Property("queue").List("problems", Problem)));

    public static LoadedDocument Document(JsonElement e) => new(
        e.Text("name"),
        e.Property("kind").Variant() switch
        {
            "Pdf" => new DocumentKind.Pdf(e.Property("kind").Property("c").Flag("encrypted")),
            "Photo" => new DocumentKind.Photo(),
            _ => new DocumentKind.Imposed(),
        },
        e.List("pages", p => new LayoutSize(p.Property("width").GetDouble(), p.Property("height").GetDouble())))
    {
        Turns = e.List("turns", t => t.GetInt32()),
    };

    public static PrinterCapabilities Capabilities(JsonElement e)
    {
        var media = e.Property("media");
        var copies = e.Property("copies_supported");
        return new PrinterCapabilities
        {
            Name = e.Text("name"),
            MakeAndModel = e.Text("make_and_model"),
            Uuid = e.TextOrNull("uuid"),
            IppVersionsSupported = e.List("ipp_versions_supported", v => new IppVersion((byte)v.Number("major"), (byte)v.Number("minor"))),
            State = Enum.Parse<IppPrinterState>(e.Text("state")),
            StateReasons = e.TextList("state_reasons"),
            StateMessage = e.Text("state_message"),
            IsAcceptingJobs = e.Flag("is_accepting_jobs"),
            PageRangesSupported = e.Flag("page_ranges_supported"),
            DocumentFormatsSupported = e.TextList("document_formats_supported"),
            SidesSupported = e.TextList("sides_supported"),
            PrintColorModesSupported = e.TextList("print_color_modes_supported"),
            CopiesSupported = (copies[0].GetInt32(), copies[1].GetInt32()),
            MultipleDocumentHandlingSupported = e.TextList("multiple_document_handling_supported"),
            MediaColSupported = e.TextList("media_col_supported"),
            MediaColReady = media.List("media_col_ready", Entry),
            MediaColDatabase = media.List("media_col_database", Entry),
            MediaReady = media.TextList("media_ready"),
            MediaSupported = media.TextList("media_supported"),
            CustomPaper = media.IsNull("custom_paper") ? null : Range(media.Property("custom_paper")),
            MediaTypeSupported = e.TextList("media_type_supported"),
            MediaSourceSupported = e.TextList("media_source_supported"),
            PrintQualitySupported = e.List("print_quality_supported", q => q.GetInt32()),
            PrintScalingSupported = e.TextList("print_scaling_supported"),
            OutputBinDefault = e.TextOrNull("output_bin_default"),
            OutputTrays = e.TextList("output_trays"),
            PwgRasterResolutions = e.List("pwg_raster_resolutions", r => (r[0].GetInt32(), r[1].GetInt32())),
            PwgRasterTypes = e.TextList("pwg_raster_types"),
            PwgRasterSheetBack = e.TextOrNull("pwg_raster_sheet_back"),
            UrfSupported = e.TextList("urf_supported"),
            Supplies = e.List("supplies", s => new MarkerSupply(s.Text("name"), s.Text("color"), s.Text("supply_type"), s.Number("level"),
                s.IsNull("low_level") ? null : s.Number("low_level"), s.IsNull("high_level") ? null : s.Number("high_level"))),
            MoreInfo = e.TextOrNull("more_info"),
            SupplyInfoUri = e.TextOrNull("supply_info_uri"),
        };
    }

    private static PaperRange Range(JsonElement e) => new(e.Number("min_width"), e.Number("max_width"), e.Number("min_height"), e.Number("max_height"));

    private static MediaEntry Entry(JsonElement e) => new(
        e.List("attributes", Member), e.Number("width"), e.Number("height"), e.Flag("is_variable"),
        e.IsNull("margins") ? null : new MediaMargins(e.Property("margins").Number("top"), e.Property("margins").Number("left"),
            e.Property("margins").Number("bottom"), e.Property("margins").Number("right")),
        e.TextOrNull("media_type"), e.TextOrNull("source"));

    private static IppAttribute Member(JsonElement e) => new(e.Text("name"), e.List("values", MemberValue));

    private static IppValue MemberValue(JsonElement e)
    {
        var content = e.TryGetProperty("c", out var c) ? c : default;
        return e.Variant() switch
        {
            "Integer" => new IppValue.Integer(content.GetInt32()),
            "Name" => new IppValue.Name(content.GetString() ?? ""),
            "Text" => new IppValue.Text(content.GetString() ?? ""),
            "Octets" => new IppValue.Octets([.. content.EnumerateArray().Select(b => b.GetByte())]),
            "Collection" => new IppValue.Collection([.. content.EnumerateArray().Select(Member)]),
            _ => new IppValue.Keyword(content.GetString() ?? ""),
        };
    }
}
