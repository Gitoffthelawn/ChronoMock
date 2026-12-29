using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).

namespace ChronoMock.App;

/// <summary>What a session is about in a few words, one spelling for the history, a shortcut's name and the
/// session's screens: the program's file name, the Windows services by the names people see, or both.</summary>
internal static class SessionSubject
{
    internal static string Of(string targetPath, IReadOnlyList<ChosenService> services)
        => string.Join(" + ", Program(targetPath).Concat(services.Select(service => service.Label)));

    private static IEnumerable<string> Program(string targetPath)
        => Path.GetFileName(targetPath) is { Length: > 0 } name ? [name] : [];
}
