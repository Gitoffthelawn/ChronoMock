using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).

namespace ChronoMock.App;

/// <summary>
/// A session asked for on the window's own command line, which is what a session shortcut holds:
/// <c>ChronoMock.exe [--background] [--keep-script-window] run &lt;words of chrono run&gt;</c>. One type writes that
/// line and reads it, so the two cannot disagree. The words after <c>run</c> are the engine's and are read by
/// nobody here (<see cref="SessionRequests"/> asks it) - except the two that would make them a question
/// instead of a session.
/// </summary>
/// <param name="Background">Start with the window minimized, and close it once the application has ended and
/// there is nothing to say about the session.</param>
/// <param name="KeepScriptWindow">Leave a script's window open when the script has ended - an option this window
/// has and the command line does not.</param>
/// <param name="Words">What follows <c>run</c>.</param>
internal sealed record LaunchRequest(bool Background, bool KeepScriptWindow, IReadOnlyList<string> Words)
{
    internal const string BackgroundSwitch = "--background";
    internal const string KeepScriptWindowSwitch = "--keep-script-window";
    private const string Command = "run";

    /// <summary>The one option of <c>chrono run</c> whose value may look like an option.</summary>
    private const string Arguments = "--args";

    /// <summary>The first word this window does not take, or null. It is refused rather than left out: a
    /// session started without something that was asked for is not the session that was asked for.</summary>
    internal string? Unknown { get; private init; }

    /// <summary>The words this window is started with to carry the request out.</summary>
    internal IReadOnlyList<string> ToWords() =>
    [
        .. Background ? [BackgroundSwitch] : Array.Empty<string>(),
        .. KeepScriptWindow ? [KeepScriptWindowSwitch] : Array.Empty<string>(),
        Command,
        .. Words,
    ];

    /// <summary>
    /// The request in a command line, or null when it holds none: no <c>run</c> after the options of this
    /// window. A single file is none, which is how "Open with" and a drop on the program's icon start it.
    /// </summary>
    /// <param name="args">The command line, word by word.</param>
    /// <param name="startFolder">What a relative path in it is read from, as a command line means it. The
    /// engine runs in a folder of its own, so the path is made whole here.</param>
    internal static LaunchRequest? Parse(IReadOnlyList<string> args, string startFolder)
    {
        ArgumentNullException.ThrowIfNull(args);
        var options = args.TakeWhile(word => word.StartsWith("--", StringComparison.Ordinal)).ToArray();
        if (options.Length == args.Count || args[options.Length] != Command)
        {
            return null;
        }

        string[] words = [.. args.Skip(options.Length + 1)];
        MakeWhole(words, startFolder);
        return new LaunchRequest(options.Contains(BackgroundSwitch), options.Contains(KeepScriptWindowSwitch), words)
        {
            Unknown = options.FirstOrDefault(option => option is not (BackgroundSwitch or KeepScriptWindowSwitch))
                ?? OptionsIn(words).FirstOrDefault(word => word is "--dry-run" or "--json"),
        };
    }

    /// <summary>The words that are options of <c>chrono run</c>, not the value of <see cref="Arguments"/>, which
    /// takes the next word whatever it looks like.</summary>
    private static IEnumerable<string> OptionsIn(string[] words)
        => words.Where((word, i) => word.StartsWith("--", StringComparison.Ordinal) && !IsValueOfArguments(words, i));

    /// <summary>Whether the word at <paramref name="at"/> is what an <see cref="Arguments"/> before it took. Counted
    /// back over the run of them, because one of them can be the value of another.</summary>
    private static bool IsValueOfArguments(string[] words, int at)
        => words.Take(at).Reverse().TakeWhile(word => word == Arguments).Count() % 2 == 1;

    private static void MakeWhole(string[] words, string startFolder)
    {
        for (var i = 0; i < words.Length; i++)
        {
            var names = i == 0 ? !words[0].StartsWith("--", StringComparison.Ordinal)
                : words[i - 1] == "--cwd" && !IsValueOfArguments(words, i - 1);
            if (names)
            {
                words[i] = Whole(words[i], startFolder);
            }
        }
    }

    private static string Whole(string path, string startFolder)
    {
        try
        {
            return Path.GetFullPath(path, startFolder);
        }
        catch (Exception e) when (e is ArgumentException or PathTooLongException or NotSupportedException)
        {
            return path; // the engine refuses it by name
        }
    }
}
