using System.Text.Json;
using System.Text.Json.Serialization;

namespace ChronoMock.Protocol;

/// <summary>
/// What a <c>chrono run</c> command line comes to, as the engine reads it (<c>chrono run --dry-run --json</c>,
/// schema <c>chronomock.plan/1</c>, docs/08): nothing is started. The window asks this about the words a
/// shortcut holds, so the engine stays the one reader of its own command line. Fields the window does not use
/// are not modelled - unknown fields are ignored (additive evolution).
/// </summary>
public sealed record RunPlan(
    [property: JsonPropertyName("schema")] string Schema,
    [property: JsonPropertyName("target")] PlannedTarget Target,
    [property: JsonPropertyName("mechanism")] string Mechanism,
    [property: JsonPropertyName("time")] PlannedTime Time,
    [property: JsonPropertyName("session")] PlannedSession Session)
{
    /// <summary>The only plan schema this build reads.</summary>
    public const string SupportedSchema = "chronomock.plan/1";

    /// <summary>The mechanism of a Chromium target, for which the plan states the options of an embedded web
    /// engine as they come out there and not as they were asked.</summary>
    public const string Chromium = "chromium-cdp";
}

/// <summary>The application: its path as the command line gives it, its arguments word by word and its working
/// folder. <see cref="Script"/> is there for a PowerShell script only.</summary>
public sealed record PlannedTarget(
    [property: JsonPropertyName("path")] string Path,
    [property: JsonPropertyName("args")] IReadOnlyList<string> Args,
    [property: JsonPropertyName("cwd")] string? Cwd,
    [property: JsonPropertyName("script")] PlannedScript? Script);

/// <summary>How a PowerShell script was asked to run: the version (<c>5</c>, <c>7</c> or <c>auto</c>) and whether
/// it starts when Windows does not let it.</summary>
public sealed record PlannedScript(
    [property: JsonPropertyName("asked")] string Asked,
    [property: JsonPropertyName("allow_script")] bool AllowScript);

/// <summary>The moment in the session zone (null when the session would follow the real clock from now), the
/// zone's bias in minutes (UTC = local + bias), and the rate.</summary>
public sealed record PlannedTime(
    [property: JsonPropertyName("moment")] string? Moment,
    [property: JsonPropertyName("zone_bias_min")] int ZoneBiasMin,
    [property: JsonPropertyName("mode")] string Mode,
    [property: JsonPropertyName("multiplier")] long? Multiplier,
    [property: JsonPropertyName("scale_duration")] bool ScaleDuration,
    [property: JsonPropertyName("scale_qpc")] bool ScaleQpc,
    [property: JsonPropertyName("scale_waits")] bool ScaleWaits);

/// <summary>The options of the session. The first six are ones only the command line has.</summary>
public sealed record PlannedSession(
    [property: JsonPropertyName("ticks")] ulong Ticks,
    [property: JsonPropertyName("timeout_secs")] ulong? TimeoutSecs,
    [property: JsonPropertyName("set_after")] JsonElement? SetAfter,
    [property: JsonPropertyName("jump_after")] JsonElement? JumpAfter,
    [property: JsonPropertyName("commands")] bool Commands,
    [property: JsonPropertyName("report")] string? Report,
    [property: JsonPropertyName("force")] bool Force,
    [property: JsonPropertyName("embedded")] bool Embedded,
    [property: JsonPropertyName("elevated_embedded")] bool ElevatedEmbedded,
    [property: JsonPropertyName("keep_background_timers")] bool KeepBackgroundTimers,
    [property: JsonPropertyName("gecko_sandbox")] bool GeckoSandbox);

/// <summary>Where the window gets a plan from - the engine in every build, an answer chosen by the test in the
/// tests (the pattern of <see cref="ICalcEngine"/>).</summary>
public interface IRunPlanner
{
    /// <summary>What <c>chrono run</c> with these <paramref name="words"/> comes to. Throws
    /// <see cref="CalcException"/> with the engine's sentence when it refuses them, or a keyed one for a launch
    /// that failed or a limit reached.</summary>
    Task<RunPlan> PlanAsync(IReadOnlyList<string> words, CancellationToken ct = default);
}

/// <summary>Asks the engine for a plan. It runs where the calculator's engine does, so <c>--preset</c> finds the
/// same scenarios.</summary>
public sealed class RunPlanClient(Func<string> chronoPath, string workingDirectory) : IRunPlanner
{
    /// <summary>
    /// 🔴 First, before every word that comes from outside. Put after them they would be the VALUE of an
    /// <c>--args</c> that ends the words, and the engine would start a real session (measured).
    /// </summary>
    internal static readonly IReadOnlyList<string> Question = ["run", "--dry-run", "--json"];

    /// <summary>The target is not there or is not a program: the plan is written all the same.</summary>
    private const int TargetRefused = 2;

    public async Task<RunPlan> PlanAsync(IReadOnlyList<string> words, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(words);
        var stdout = await CalcClient
            .RunKeyedAsync(chronoPath(), [.. Question, .. words], workingDirectory, ct, alsoAnswers: TargetRefused)
            .ConfigureAwait(false);
        return Parse(stdout);
    }

    /// <summary>The plan in one answer of the engine's, refused when it is not one.</summary>
    public static RunPlan Parse(string json)
        => EngineAnswer.Read<RunPlan>(json, "the engine's plan", RunPlan.SupportedSchema);
}
