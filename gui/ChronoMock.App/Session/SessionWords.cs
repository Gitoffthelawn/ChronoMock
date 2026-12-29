using System.Globalization;
using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using ChronoMock.Protocol;

namespace ChronoMock.App;

/// <summary>How a session started again names its date: the flag of <c>chrono run</c> and its value.</summary>
internal sealed record StartMoment(string Flag, string Value)
{
    /// <summary>The same date at every start.</summary>
    internal static StartMoment Fixed(string canonical) => new("--at", canonical);

    /// <summary>Counted from the moment of each start, by a shift as the relative line spells it
    /// (<c>+30d</c>).</summary>
    internal static StartMoment FromNow(string shift) => new("--at", shift);

    /// <summary>A scenario worked out anew at each start.</summary>
    internal static StartMoment Scenario(string id) => new("--preset", id);
}

/// <summary>
/// A setup written as the words of <c>chrono run</c>: what the session is about first, then every choice that is not
/// <c>chrono</c>'s own default. The zone and the speed are always there, because their defaults are not this
/// window's - without <c>--zone</c> the engine takes the computer's zone (rule 2), and without <c>--mode</c> a
/// scenario brings its own speed, while in this window the speed is chosen apart from it.
/// </summary>
internal static class SessionWords
{
    internal static IReadOnlyList<string> For(SessionSetup setup, StartMoment moment)
    {
        ArgumentNullException.ThrowIfNull(setup);
        ArgumentNullException.ThrowIfNull(moment);
        List<string> words =
        [
            .. Subject(setup),
            moment.Flag, moment.Value,
            "--zone", ZoneLabel.OffsetFromBiasMinutes(setup.Zone.BiasMinutes),
            "--mode", Speed(setup.Mode),
        ];
        words.AddRange(Switches(setup).Where(option => option.On).Select(option => option.Flag));
        if (setup.Script.PowerShell != TargetSpec.PowerShellAuto)
        {
            words.AddRange(["--powershell", setup.Script.PowerShell]);
        }

        if (setup.WorkingFolder.Length > 0)
        {
            words.AddRange(["--cwd", Absolute(setup.WorkingFolder)]);
        }

        // Spaces alone are no argument, and the engine wants a value it can use.
        if (TargetArguments.Split(setup.TargetArgs).Count > 0)
        {
            words.AddRange(["--args", setup.TargetArgs]);
        }

        return words;
    }

    private static IEnumerable<string> Subject(SessionSetup setup)
        => Program(setup).Concat(setup.Services.SelectMany(service => new[] { "--service", service.Name }));

    /// <summary>The program: a new start of it, or the process that runs. A session of services alone names
    /// none.</summary>
    private static string[] Program(SessionSetup setup) => setup switch
    {
        { Joined: { } joined } => ["--attach", joined.Pid.ToString(CultureInfo.InvariantCulture)],
        { TargetPath.Length: > 0 } => [Absolute(setup.TargetPath)],
        _ => [],
    };

    private static IEnumerable<(bool On, string Flag)> Switches(SessionSetup setup) =>
    [
        (setup.ScaleDuration, "--scale-duration"),
        (setup.ScaleQpc, "--scale-qpc"),
        (setup.ScaleWaits, "--scale-waits"),
        (setup.KeepBackgroundTimers, "--keep-background-timers"),
        (setup.GeckoSandboxOff, "--no-gecko-sandbox"),
        (setup.Force, "--force"),
        (!setup.ReachEmbedded, "--no-embedded"),
        (setup.ReachElevated, "--elevated-embedded"),
        (setup.Script.Allow, "--allow-script"),
    ];

    private static string Speed(ModeOption mode) => mode.Mode is "flow" or "frozen" ? mode.Mode : $"x{mode.Rate}";

    /// <summary>A path that means the same file from any folder. One no full path can be made of is left as it
    /// is, for the engine to refuse by name.</summary>
    private static string Absolute(string path)
    {
        try
        {
            return Path.GetFullPath(path);
        }
        catch (Exception e) when (e is ArgumentException or PathTooLongException or NotSupportedException)
        {
            return path;
        }
    }
}
