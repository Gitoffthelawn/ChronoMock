using System.Runtime.InteropServices;
using System.Text;

namespace ChronoMock.App;

/// <summary>
/// The arguments of a shortcut as Windows keeps them - one line - and back into words. The rules are the ones a
/// program's own runtime splits a command line by: a word is quoted when it is empty or holds a space, a quote
/// inside is written with a backslash, and backslashes standing before a quote are doubled.
/// </summary>
internal static class WindowsCommandLine
{
    /// <summary>
    /// The line a program reads these words from.
    /// <para>
    /// 🔴 Every percent sign stands OUTSIDE the quotes: <c>a %TEMP% b</c> is written <c>"a "%"TEMP"%" b"</c>.
    /// Windows replaces <c>%NAME%</c> in a shortcut's arguments with that variable before it starts the program
    /// (measured, by a double click and by ShellExecute alike), and there is no escape for it. With the quotes
    /// between the signs the name is no longer a variable's, and the program still reads the word as it was.
    /// </para>
    /// </summary>
    public static string Join(IEnumerable<string> words)
    {
        ArgumentNullException.ThrowIfNull(words);
        return string.Join(' ', words.Select(Quote));
    }

    /// <summary>The words of a line, by Windows' own reading of it (<c>CommandLineToArgvW</c>). Empty for an
    /// empty line - asked about that one, Windows answers with the running program's own name.</summary>
    public static IReadOnlyList<string> Split(string line)
    {
        ArgumentNullException.ThrowIfNull(line);
        if (line.Length == 0)
        {
            return [];
        }

        // The first word of a command line is the program's name and is read by a rule of its own, so one is put
        // in front and left out of the answer.
        var list = CommandLineToArgvW("x " + line, out var count);
        if (list == IntPtr.Zero)
        {
            return [];
        }

        try
        {
            return [.. Enumerable.Range(1, count - 1)
                .Select(i => Marshal.PtrToStringUni(Marshal.ReadIntPtr(list, i * IntPtr.Size)) ?? string.Empty)];
        }
        finally
        {
            _ = LocalFree(list);
        }
    }

    private static string Quote(string word)
    {
        if (word.Length == 0)
        {
            return "\"\"";
        }

        return word.Any(c => c is '"' or '%' || char.IsWhiteSpace(c))
            ? string.Join('%', word.Split('%').Select(QuotePart))
            : word;
    }

    /// <summary>One stretch of a word between two percent signs, in quotes. Nothing for an empty stretch: a pair
    /// of quotes beside another is read differently by different runtimes.</summary>
    private static string QuotePart(string part)
    {
        if (part.Length == 0)
        {
            return string.Empty;
        }

        var quoted = new StringBuilder(part.Length + 2).Append('"');
        var backslashes = 0;
        foreach (var c in part)
        {
            if (c == '"')
            {
                quoted.Append('\\', backslashes + 1); // the run before the quote again, and one for the quote
            }

            backslashes = c == '\\' ? backslashes + 1 : 0;
            quoted.Append(c);
        }

        return quoted.Append('\\', backslashes).Append('"').ToString();
    }

    [DllImport("shell32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern IntPtr CommandLineToArgvW(string line, out int count);

    [DllImport("kernel32.dll")]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern IntPtr LocalFree(IntPtr memory);
}
