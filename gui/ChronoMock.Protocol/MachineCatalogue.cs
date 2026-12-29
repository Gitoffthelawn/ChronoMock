using System.Globalization;
using System.Text.Json.Serialization;

namespace ChronoMock.Protocol;

/// <summary>
/// The Windows services of this computer a session can take in (<c>chrono services --json</c>, schema
/// <c>chronomock.services/1</c>, docs/08), and the ones it cannot, each with its reason. Fields the window does
/// not use are not modelled - unknown fields are ignored (additive evolution).
/// </summary>
public sealed record ServiceCatalogue(
    [property: JsonPropertyName("schema")] string Schema,
    [property: JsonPropertyName("services")] IReadOnlyList<CatalogueService> Services)
{
    /// <summary>The only schema of this list this build reads.</summary>
    public const string SupportedSchema = "chronomock.services/1";
}

/// <summary>One service: the name commands take, the title people see, its state (<c>stopped</c>,
/// <c>running</c>, <c>paused</c> or <c>changing</c>), its program, and the translation key of why no session can
/// take it, or null when one can.</summary>
public sealed record CatalogueService(
    [property: JsonPropertyName("name")] string Name,
    [property: JsonPropertyName("title")] string Title,
    [property: JsonPropertyName("state")] string State,
    [property: JsonPropertyName("program")] string? Program,
    [property: JsonPropertyName("refusal_key")] string? RefusalKey);

/// <summary>
/// The programs running on this computer that a session can join (<c>chrono running --json</c>, schema
/// <c>chronomock.running/1</c>, docs/08), and the ones it cannot, each with its reason.
/// </summary>
public sealed record RunningCatalogue(
    [property: JsonPropertyName("schema")] string Schema,
    [property: JsonPropertyName("programs")] IReadOnlyList<RunningProgram> Programs)
{
    /// <summary>The only schema of this list this build reads.</summary>
    public const string SupportedSchema = "chronomock.running/1";
}

/// <summary>One running program. <see cref="Created"/> is the start of its process as Windows counts it, in
/// digits, because the number is longer than a JSON reader has to take exactly. <see cref="Bitness"/> is
/// <c>x64</c> or <c>x86</c>, and null with the other parts Windows did not tell.</summary>
public sealed record RunningProgram(
    [property: JsonPropertyName("pid")] uint Pid,
    [property: JsonPropertyName("created")] string? Created,
    [property: JsonPropertyName("started")] string? Started,
    [property: JsonPropertyName("name")] string Name,
    [property: JsonPropertyName("window")] string? Window,
    [property: JsonPropertyName("path")] string? Path,
    [property: JsonPropertyName("bitness")] string? Bitness,
    [property: JsonPropertyName("refusal_key")] string? RefusalKey)
{
    /// <summary>The program as a session is told to join it. The start of the process goes with the number, so
    /// a number Windows gave to another program meanwhile is noticed.</summary>
    public RunningTarget Target() => new()
    {
        Pid = Pid,
        Created = ulong.TryParse(Created, NumberStyles.None, CultureInfo.InvariantCulture, out var created) ? created : null,
    };
}

/// <summary>Where the window gets the two lists from - the engine in every build, an answer chosen by the test
/// in the tests (the pattern of <see cref="ICalcEngine"/>). Both throw <see cref="CalcException"/> when the
/// engine could not answer.</summary>
public interface IMachineCatalogue
{
    Task<ServiceCatalogue> ServicesAsync(CancellationToken ct = default);

    Task<RunningCatalogue> RunningAsync(CancellationToken ct = default);
}

/// <summary>Asks the engine for the two lists.</summary>
public sealed class MachineCatalogueClient(Func<string> chronoPath) : IMachineCatalogue
{
    public async Task<ServiceCatalogue> ServicesAsync(CancellationToken ct = default)
        => ParseServices(await AskAsync("services", ct).ConfigureAwait(false));

    public async Task<RunningCatalogue> RunningAsync(CancellationToken ct = default)
        => ParseRunning(await AskAsync("running", ct).ConfigureAwait(false));

    private Task<string> AskAsync(string command, CancellationToken ct)
        => CalcClient.RunKeyedAsync(chronoPath(), [command, "--json"], null, ct);

    /// <summary>The services in one answer of the engine's, refused when it is not one.</summary>
    public static ServiceCatalogue ParseServices(string json)
        => EngineAnswer.Read<ServiceCatalogue>(json, "the list of services", ServiceCatalogue.SupportedSchema);

    /// <summary>The running programs in one answer of the engine's, refused when it is not one.</summary>
    public static RunningCatalogue ParseRunning(string json)
        => EngineAnswer.Read<RunningCatalogue>(json, "the list of running programs", RunningCatalogue.SupportedSchema);
}
