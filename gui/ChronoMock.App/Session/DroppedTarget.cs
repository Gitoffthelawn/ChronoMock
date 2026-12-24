using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).

namespace ChronoMock.App;

/// <summary>
/// What a drop on the window offers as a target, judged by its SHAPE alone: exactly one file, a program or a
/// script by its name (<see cref="ScriptTarget.IsStartable"/>), or a shortcut, <c>.lnk</c>, whose program is
/// read when it is dropped (R5-D80). Several files, a folder or another format is not a target.
/// <para>
/// 🔴 By the name only, never by asking the disk (R4-N48). The window asks this on every mouse move of a
/// drag, and asking whether the file exists blocked for as long as an unreachable share takes to fail -
/// measured 21 s. Whether the file is really there is asked once, off the UI thread, when it is dropped
/// (<see cref="TargetIntake"/>).
/// </para>
/// </summary>
internal static class DroppedTarget
{
    /// <summary>The single program, script or shortcut a drop names, or null when it names anything else.</summary>
    internal static string? Candidate(object? dropped)
        => dropped is string[] { Length: 1 } paths
           && (ScriptTarget.IsStartable(paths[0]) || TargetIntake.IsShortcut(paths[0]))
            ? paths[0]
            : null;

    /// <summary>How many files a drop holds: the length of its file list, one for data that is there in
    /// another shape, none for no data.</summary>
    internal static int FileCount(object? dropped) => dropped switch
    {
        null => 0,
        string[] paths => paths.Length,
        _ => 1,
    };

    /// <summary>
    /// The translation key that says why an offer of <paramref name="files"/> files named no target: more than
    /// one is refused for the count, which is what is wrong with two programs, and one is refused for what it
    /// is. None is nothing to say.
    /// </summary>
    internal static string RefusalFor(int files) => files switch
    {
        <= 0 => string.Empty,
        1 => "target.drop_rejected",
        _ => "target.one_at_a_time",
    };

    /// <summary>The heading over a refusal: "one at a time" for the count, the session's for a shortcut that holds
    /// one, the file's own heading for the rest.</summary>
    internal static string TitleFor(string refusal) => refusal switch
    {
        "target.one_at_a_time" => "target.one_at_a_time_title",
        _ when refusal.StartsWith("launch.", StringComparison.Ordinal) => "launch.title",
        _ => "target.drop_rejected_title",
    };

    /// <summary>
    /// The file the window was started with - <c>ChronoMock.exe &lt;file&gt;</c>, which is what "Open with" and
    /// a file dropped on the program's icon hand it - by the rule a drop is judged by: exactly one program,
    /// script or shortcut. A relative name is read from the folder the window was
    /// started in, as a command line means it, and a name no full path can be made of is not a target.
    /// </summary>
    internal static string? FromCommandLine(IReadOnlyList<string> args, string startFolder)
    {
        if (args.Count != 1)
        {
            return null;
        }

        try
        {
            return Candidate(new[] { Path.GetFullPath(args[0], startFolder) });
        }
        catch (Exception e) when (e is ArgumentException or PathTooLongException)
        {
            return null;
        }
    }
}
