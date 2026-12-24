using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using System.Runtime.InteropServices;

namespace ChronoMock.App;

/// <summary>What the window knows of itself when it makes a shortcut to itself.</summary>
/// <param name="Program">This program's file, which the shortcut starts.</param>
/// <param name="StartIn">The folder this window runs in. An application with no working folder of its own starts
/// in its starter's, so a shortcut started elsewhere would start it elsewhere.</param>
/// <param name="Desktop">Where a shortcut goes when nothing else is chosen.</param>
/// <param name="AsAdministrator">Whether this window runs as administrator, as the shortcut then does.</param>
internal sealed record ShortcutPlace(string Program, string StartIn, string Desktop, bool AsAdministrator)
{
    internal static ShortcutPlace Here() => new(
        Environment.ProcessPath ?? string.Empty,
        Environment.CurrentDirectory,
        Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory),
        ProcessElevation.IsElevated);
}

/// <summary>A shortcut that did not come back from the disk as it was written.</summary>
internal sealed class ShortcutNotKeptException() : IOException("Windows did not keep the shortcut as it was written");

/// <summary>One session shortcut on the disk: written whole beside its place, read back and only then moved
/// there, so a shortcut that is already there survives everything that can go wrong with the new one.</summary>
internal static class ShortcutFile
{
    internal const string Extension = ".lnk";

    /// <summary>
    /// The longest arguments a session shortcut is given. Windows keeps and hands over more (30 000 measured,
    /// by a double click and by ShellExecute alike), but the window passes the same words on to the engine in a
    /// command line of its own, which Windows ends at 32 767 characters, with two paths beside them.
    /// </summary>
    internal const int LongestArguments = 30_000;

    /// <summary>The longest path a shortcut is written at: the 259 characters Windows opens a file by, less the
    /// ending <see cref="LocalFile.Replace"/> gives the file it writes first.</summary>
    internal const int LongestPath = 230;

    /// <summary>Write the shortcut, over the one that is there if there is one.</summary>
    /// <exception cref="IOException">It could not be written, or was not kept as written.</exception>
    /// <exception cref="UnauthorizedAccessException">The folder does not let this account write.</exception>
    internal static void Save(string path, ShortcutTarget target, ShortcutLook look)
        => LocalFile.Replace(path, scratch => WriteWhole(scratch, target, look));

    /// <summary>Write the shortcut where there is none. False when one is there by now, which stays as it
    /// was.</summary>
    /// <inheritdoc cref="Save"/>
    internal static bool TryCreate(string path, ShortcutTarget target, ShortcutLook look)
        => LocalFile.TryCreate(path, scratch => WriteWhole(scratch, target, look));

    private static void WriteWhole(string scratch, ShortcutTarget target, ShortcutLook look)
    {
        try
        {
            ShellShortcut.Write(scratch, target, look);
        }
        catch (COMException e)
        {
            throw new IOException(e.Message, e);
        }

        if (!IsKept(ShellShortcut.Read(scratch), target))
        {
            throw new ShortcutNotKeptException();
        }
    }

    /// <summary>Whether what was read back starts the same thing. The program is compared by its name and by
    /// being there: Windows may give the same file back under its long name or in the case the disk has.</summary>
    private static bool IsKept(ShortcutTarget? read, ShortcutTarget written)
        => read is not null
           && read.Arguments == written.Arguments
           && string.Equals(Path.GetFileName(read.Program), Path.GetFileName(written.Program), StringComparison.OrdinalIgnoreCase)
           && File.Exists(read.Program);
}
