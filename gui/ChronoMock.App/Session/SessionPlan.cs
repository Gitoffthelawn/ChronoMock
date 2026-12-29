using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using ChronoMock.Protocol;

namespace ChronoMock.App;

/// <summary>
/// Resolves the core (by the target's PE bitness) and wraps a chosen target and time into a start command.
/// Both the target and the time now come from the user, so nothing here is hard-coded - only the default
/// target lookup below is dev scaffolding (a pre-selected sample so the panel is usable at once).
/// </summary>
internal sealed record SessionPlan(string CorePath, PeReader.Machine Machine, StartCommand Start, bool IsCdp)
{
    /// <summary>
    /// Whether the speed of this session leaves the timers of the application alone. The timers of a page in a
    /// Chromium application always follow it (ADR-9), the ones of any other program only when the option was on.
    /// </summary>
    public bool TimersKeepTheirPace => !IsCdp && !Start.Time.ScaleDuration;

    /// <summary>
    /// Build the plan for a target and a time. Throws when a program's bitness cannot be read - a loud,
    /// honest error, never a guessed default. A script has none and is started by the core of the system's own
    /// bitness (<see cref="ScriptTarget.Machine"/>). The core validates the moment semantically (docs/08 section 5).
    /// <para>
    /// A Chromium/Electron target is driven by the core over CDP (ADR-8/ADR-9), where bitness is irrelevant
    /// (we do not inject). We still pick the matching-bitness core - it exists and drives CDP either way -
    /// but flag the plan so the handshake gate skips the bitness check.
    /// </para>
    /// </summary>
    public static SessionPlan Build(
        string targetPath,
        TimeSpec time,
        bool force = false,
        IReadOnlyList<string>? args = null,
        string? workingFolder = null,
        bool embedded = true,
        bool elevatedEmbedded = false,
        bool keepBackgroundTimers = false,
        bool geckoSandboxOff = false,
        ScriptStart? script = null)
    {
        ArgumentException.ThrowIfNullOrEmpty(targetPath);
        ArgumentNullException.ThrowIfNull(time);

        // The core starts the program behind an installer's starter in the starter's place (SquirrelStarter),
        // so the core is picked by that program's bitness and the mechanism is that program's. The target
        // goes on the wire as the tester chose it, and the core finds the same program.
        var program = SquirrelStarter.SessionProgram(targetPath);
        var machine = ScriptTarget.IsScript(program) ? ScriptTarget.Machine : PeReader.ReadMachine(program);
        if (machine is PeReader.Machine.Unknown)
        {
            throw new InvalidOperationException($"cannot determine the bitness of '{program}'");
        }

        var corePath = AppPaths.SubstitutionCores.CoreFor(machine);
        var asked = script ?? ScriptStart.None;
        var start = new StartCommand
        {
            Id = 1,
            Target = new TargetSpec
            {
                Path = targetPath,
                Args = args ?? [],
                // Blank means "do not ask", which is not the same as an empty string: the core passes a
                // present-but-empty cwd straight to CreateProcessW, where it is not a valid directory.
                Cwd = string.IsNullOrWhiteSpace(workingFolder) ? null : workingFolder,
                Embedded = embedded,
                // The registry option rides on the channel, so it is never on without it: the core would
                // ignore it, and a start command that says both says something the session will not do.
                ElevatedEmbedded = elevatedEmbedded && embedded,
                // For the browser of a Chromium target and the engine inside an application alike, so it
                // does not ride on the channel the way the registry option does (R4-N28).
                KeepBackgroundTimers = keepBackgroundTimers,
                // Any program may get it: a Gecko application started through a launcher in another folder
                // is not recognised beforehand, and the variables reach it all the same (ADR-28).
                GeckoSandbox = !geckoSandboxOff,
                // A console program shows up the way it does when the tester starts it, in a console
                // window of its own (R4-D16, ADR-17). The core runs with no window, so the console it
                // could share is one nobody sees: no input, and the program's output in the diagnostics
                // block. A program with a window gets nothing from this either way.
                Console = TargetSpec.NewConsole,
                PowerShell = asked.PowerShell,
                AllowScript = asked.Allow,
                KeepWindow = asked.KeepWindow,
            },
            Time = time,
            Force = force,
        };
        return new SessionPlan(corePath, machine, start, ChromiumTarget.IsChromium(program));
    }

    /// <summary>
    /// The plan for a session that joins a program which runs already (ADR-40). The core asks the process for its
    /// file and does not start it, so nothing about how a program is started goes with it. A Chromium application
    /// is refused by the core, which names the reason, so it is never a CDP session here.
    /// </summary>
    public static SessionPlan Joining(
        JoinedProgram program, TimeSpec time, bool force = false, bool embedded = true, bool keepBackgroundTimers = false)
    {
        ArgumentNullException.ThrowIfNull(program);
        ArgumentNullException.ThrowIfNull(time);
        if (program.Machine is PeReader.Machine.Unknown)
        {
            throw new InvalidOperationException($"cannot determine the bitness of process {program.Pid}");
        }

        var target = new TargetSpec
        {
            Path = program.Path,
            Embedded = embedded,
            KeepBackgroundTimers = keepBackgroundTimers,
            Running = program.Process,
        };
        return Native(program.Machine, target, time, force);
    }

    /// <summary>The plan for a session of Windows services with no program beside them, before
    /// <see cref="With"/> says which. The choices about web pages count for a service that shows some.</summary>
    public static SessionPlan OfServicesAlone(TimeSpec time, bool force, bool embedded, bool keepBackgroundTimers)
        => Native(
            PeReader.Machine.X64,
            new TargetSpec { Path = string.Empty, Embedded = embedded, KeepBackgroundTimers = keepBackgroundTimers },
            time,
            force);

    /// <summary>The same session with these services on its clock. The engine that worked the restart out also
    /// said which core can lead it: a hook cannot cross bitness, and one core leads the whole session.</summary>
    public SessionPlan With(IReadOnlyList<ChosenService> services, AgreedRestart agreed)
    {
        ArgumentNullException.ThrowIfNull(services);
        ArgumentNullException.ThrowIfNull(agreed);
        return this with
        {
            CorePath = AppPaths.SubstitutionCores.CoreFor(agreed.Core),
            Machine = agreed.Core,
            Start = Start with
            {
                Services = new ServicesSpec { Chosen = [.. services.Select(service => service.Name)], Agreed = agreed.Names },
            },
        };
    }

    private static SessionPlan Native(PeReader.Machine machine, TargetSpec target, TimeSpec time, bool force) => new(
        AppPaths.SubstitutionCores.CoreFor(machine),
        machine,
        new StartCommand { Id = 1, Target = target, Time = time, Force = force },
        IsCdp: false);

    /// <summary>
    /// The bundled sample target, pre-selected so the panel is usable at once in a dev checkout, or null
    /// when the solution has not been built (then the user must pick a target). Dev scaffolding: a shipped
    /// portable install has no sample and no repo root, so it returns null at once without touching DevPaths.
    /// </summary>
    public static string? DefaultTargetPath()
    {
        if (AppPaths.IsPortable)
        {
            return null;
        }

        try
        {
            return DevPaths.TestTargetExe(DevPaths.RepoRoot());
        }
        catch (Exception ex) when (ex is IOException or InvalidOperationException)
        {
            return null;
        }
    }
}
