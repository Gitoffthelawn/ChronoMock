using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).

namespace ChronoMock.App;

/// <summary>What became of a file offered as the target.</summary>
internal enum TargetTaken
{
    /// <summary>It is the target now - or a newer offer made this one moot, or a session started meanwhile.</summary>
    Taken,

    /// <summary>Nothing behind the name: the program, or the program a shortcut leads to, is not there.</summary>
    Missing,

    /// <summary>A shortcut that leads to no program or script a session could start.</summary>
    NotAProgram,
}

/// <summary>
/// A file offered as the target - dropped on the window, or a shortcut picked in the dialog - looked at off
/// the window's thread and then taken (R4-N48, R5-D80). A program is taken when it is there. A shortcut is
/// read, and its program is taken with the arguments and working folder it starts it with.
/// </summary>
/// <remarks>
/// 🔴 THE LOOK RUNS OFF THE WINDOW'S THREAD. Asking whether a file exists on a share that has gone blocks for
/// as long as the share takes to fail - measured 21 s on an unreachable address - and a shortcut is a file
/// the shell opens. Two offers in that time are answered in the order they were MADE, not in the order their
/// looks return, the rule R4/17 gave every answer that arrives late.
///
/// Beside <see cref="SetupViewModel"/> rather than in it: the form is handed strings and never learns what a
/// shortcut is.
/// </remarks>
internal sealed class TargetIntake
{
    private readonly SetupViewModel _setup;
    private readonly Func<string, ShortcutTarget?> _readShortcut;
    private readonly Action? _leaveResult;

    /// <summary>Counts offers, so only the newest one decides the target.</summary>
    private int _offers;

    /// <param name="setup">The form the target is filled in.</param>
    /// <param name="leaveResult">Leaves the result of a session that has ended, which stands over the form.</param>
    public TargetIntake(SetupViewModel setup, Action? leaveResult = null)
        : this(setup, ShellShortcut.Read)
        => _leaveResult = leaveResult;

    /// <summary>For a test, which decides what a shortcut says without making one.</summary>
    internal TargetIntake(SetupViewModel setup, Func<string, ShortcutTarget?> readShortcut)
    {
        _setup = setup;
        _readShortcut = readShortcut;
    }

    /// <summary>Take a program a dialog has already found. It is an offer like any other: one made before it and
    /// still being looked at no longer decides.</summary>
    public void Take(string program) => Decide(() => _setup.SetTarget(program));

    /// <summary>Say what the session is about in another way than by a file. It is newer than every offer made so
    /// far, so one still being looked at no longer decides.</summary>
    internal void Decide(Action fill)
    {
        _offers++;
        fill();
    }

    /// <summary>Whether a file is a shortcut, by its name alone - the drag asks on every mouse move.</summary>
    public static bool IsShortcut(string path) => path.EndsWith(".lnk", StringComparison.OrdinalIgnoreCase);

    /// <summary>The translation key that says why an offer was not taken, or empty when it was.</summary>
    public static string RefusalKey(TargetTaken taken) => taken switch
    {
        TargetTaken.Missing => "target.program_missing",
        TargetTaken.NotAProgram => "target.shortcut_rejected",
        _ => string.Empty,
    };

    /// <summary>Offer a program or a shortcut as the target. A shortcut that starts a session with this program
    /// is handed to <paramref name="takeSession"/>, which fills more than the target - with a question it asks
    /// before it does: whether this is still the newest offer.</summary>
    public Task<TargetTaken> TakeAsync(string path, Func<LaunchRequest, Func<bool>, Task>? takeSession = null)
        => TakeAsync(Task.Run(() => Look(path)), takeSession);

    /// <summary>The same, with the look handed in - so a test decides the ORDER in which two looks return,
    /// which a real check on two local files cannot promise.</summary>
    internal async Task<TargetTaken> TakeAsync(Task<Offer> look, Func<LaunchRequest, Func<bool>, Task>? takeSession = null)
    {
        var mine = ++_offers;
        var offer = await look.ConfigureAwait(true);
        if (mine != _offers)
        {
            return TargetTaken.Taken;
        }

        if (offer.Answer != TargetTaken.Taken)
        {
            return offer.Answer;
        }

        // A session started while the look ran keeps the target it started with - the target is start-only.
        if (_setup.IsIdle && offer.Session is { } request && takeSession is not null)
        {
            await takeSession(request, () => mine == _offers).ConfigureAwait(true);
        }
        else if (_setup.IsIdle)
        {
            Fill(offer);
        }

        return TargetTaken.Taken;
    }

    private void Fill(Offer offer)
    {
        _leaveResult?.Invoke();
        if (offer.Shortcut is { } link)
        {
            _setup.SetTargetFromShortcut(link.Program, link.Arguments, link.WorkingFolder);
        }
        else
        {
            _setup.SetTarget(offer.Program);
        }
    }

    /// <summary>What the file is: a program that is there, a shortcut to one, or a refusal.</summary>
    internal Offer Look(string path)
    {
        if (!IsShortcut(path))
        {
            return File.Exists(path) ? Offer.OfProgram(path) : Offer.Refused(TargetTaken.Missing);
        }

        if (_readShortcut(path) is not { } link || !ScriptTarget.IsStartable(link.Program))
        {
            return Offer.Refused(TargetTaken.NotAProgram);
        }

        // Before asking whether the program is there: the session is read by this window, and the copy of
        // Chrono Mock the shortcut was made with may be gone.
        if (SessionIn(link) is { } session)
        {
            return Offer.OfShortcut(link) with { Session = session };
        }

        return File.Exists(link.Program) ? Offer.OfShortcut(link) : Offer.Refused(TargetTaken.Missing);
    }

    /// <summary>This program's file, by which a shortcut to it is known, whichever copy it starts.</summary>
    private static readonly string OwnFile = typeof(TargetIntake).Assembly.GetName().Name + ".exe";

    /// <summary>The session a shortcut starts with this program, or null for a shortcut to anything else.</summary>
    private static LaunchRequest? SessionIn(ShortcutTarget link)
        => string.Equals(Path.GetFileName(link.Program), OwnFile, StringComparison.OrdinalIgnoreCase)
            ? LaunchRequest.Parse(WindowsCommandLine.Split(link.Arguments), link.WorkingFolder)
            : null;

    /// <summary>The answer to one look.</summary>
    internal sealed record Offer(TargetTaken Answer, string Program, ShortcutTarget? Shortcut)
    {
        /// <summary>The session a shortcut of this program's own starts.</summary>
        public LaunchRequest? Session { get; init; }

        public static Offer OfProgram(string program) => new(TargetTaken.Taken, program, null);

        public static Offer OfShortcut(ShortcutTarget link) => new(TargetTaken.Taken, link.Program, link);

        public static Offer Refused(TargetTaken why) => new(why, string.Empty, null);
    }
}
