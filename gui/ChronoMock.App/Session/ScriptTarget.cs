using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using ChronoMock.Protocol;

namespace ChronoMock.App;

/// <summary>
/// Which files a session can start, judged by the name alone: a program, or a script the core starts in its
/// interpreter (ADR-15 for a batch script, ADR-32 for a PowerShell one). Mirrors <c>is_batch_script</c> and
/// <c>is_powershell_script</c> in the core, which decides what really starts.
/// </summary>
internal static class ScriptTarget
{
    /// <summary>Whether a file is a PowerShell script.</summary>
    internal static bool IsPowerShell(string? path) => HasExtension(path, ".ps1");

    /// <summary>Whether a file is a script of either kind, so it has a window of its interpreter to leave open.</summary>
    internal static bool IsScript(string? path)
        => IsPowerShell(path) || HasExtension(path, ".bat") || HasExtension(path, ".cmd");

    /// <summary>Whether a session can be asked to start this file: a program or a script.</summary>
    internal static bool IsStartable(string? path) => HasExtension(path, ".exe") || IsScript(path);

    /// <summary>
    /// The bitness of the core that starts a script. A script has none of its own, and its interpreter starts
    /// at the bitness of the core that starts it, so this is the one the interpreter has when a person starts
    /// the script: the system's own.
    /// <para>
    /// The exception is a PowerShell 7 installed on a 64-bit Windows only as the 32-bit one. Where it is found
    /// is the core's rule and is not repeated here, so such a session is refused before the script runs
    /// (<c>target.bitness_mismatch</c>), and the text says what to choose.
    /// </para>
    /// </summary>
    internal static PeReader.Machine Machine
        => Environment.Is64BitOperatingSystem ? PeReader.Machine.X64 : PeReader.Machine.X86;

    private static bool HasExtension(string? path, string extension)
        => string.Equals(Path.GetExtension(path), extension, StringComparison.OrdinalIgnoreCase);
}
