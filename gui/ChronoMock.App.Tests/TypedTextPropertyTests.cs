using System.Globalization;
using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using System.Text.RegularExpressions;
using ChronoMock.Tests;
using CsCheck;

namespace ChronoMock.App.Tests;

/// <summary>
/// What a tester types or drops into the window, in the culture of any machine. Nothing typed throws, what is
/// taken is what was typed, and the language of Windows never changes what a date or a number means (rule 35).
/// </summary>
public class TypedTextPropertyTests
{
    /// <summary>Cultures whose calendar, digits, separators or letter case are not the invariant ones.</summary>
    private static readonly Gen<string> Culture = Gen.OneOf("", "en-US", "pl-PL", "ar-SA", "th-TH", "fa-IR", "tr-TR", "hi-IN");

    private static T In<T>(string culture, Func<T> asked)
    {
        var before = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo(culture);
        try
        {
            return asked();
        }
        finally
        {
            CultureInfo.CurrentCulture = before;
        }
    }

    private static readonly Gen<string> Blank = Gen.OneOf("", "", " ", "\t", "\u00a0");

    /// <summary>Text that is nearly a date, a time or a number: their digits and marks, digits of another
    /// script, and letters.</summary>
    private static readonly Gen<string> Nearly =
        Gen.OneOf("0", "1", "2", "9", "30", "2026", "-", ":", "/", ".", ",", "+", " ", "T", "a", "\u0663", "\u0968", "\0")
            .Array[0, 8].Select(string.Concat);

    private static readonly Gen<string> DateText = Gen.Frequency(
        (3, Gen.Select(Gen.Int[0, 10_000], Gen.Int[0, 13], Gen.Int[0, 32],
            (y, m, d) => string.Create(CultureInfo.InvariantCulture, $"{y:0000}-{m:00}-{d:00}"))),
        (1, Nearly));

    private static readonly Gen<string> TimeText = Gen.Frequency(
        (3, Gen.Select(Gen.Int[0, 24], Gen.Int[0, 60], Gen.Int[-1, 60],
            (h, m, s) => string.Create(CultureInfo.InvariantCulture, $"{h:00}:{m:00}") + (s < 0 ? "" : $":{s:00}"))),
        (1, Nearly));

    /// <summary>The moment two fields name, read by hand from the shape the window asks for: digits 0 to 9
    /// only, a day its month has, a time of the day. Null when they name none.</summary>
    private static string? Named(string date, string time)
    {
        var d = Regex.Match(date.Trim(), @"\A([0-9]{4})-([0-9]{2})-([0-9]{2})\z");
        var t = Regex.Match(time.Trim(), @"\A([0-9]{2}):([0-9]{2})(?::([0-9]{2}))?\z");
        if (!d.Success || (!t.Success && time.Trim().Length > 0))
        {
            return null;
        }

        int Part(Match match, int group) => match.Groups[group].Success ? int.Parse(match.Groups[group].Value, CultureInfo.InvariantCulture) : 0;
        var (year, month, day) = (Part(d, 1), Part(d, 2), Part(d, 3));
        var (hour, minute, second) = (Part(t, 1), Part(t, 2), Part(t, 3));
        var there = year >= 1 && month is >= 1 and <= 12 && day >= 1 && day <= DateTime.DaysInMonth(year, month)
            && hour <= 23 && minute <= 59 && second <= 59;
        return there ? $"{date.Trim()}T{hour:00}:{minute:00}:{second:00}" : null;
    }

    /// <summary>The two moment fields are taken exactly when they name a moment, as that moment, and one that is
    /// taken comes back into the fields as the same one. Fields that name none say which of them is wrong.</summary>
    [Fact]
    [Trait(Searching.Trait, Searching.Weekly)]
    public void A_typed_moment_is_the_one_it_names_or_a_refusal_on_every_machine()
        => (from culture in Culture
            from date in Gen.Select(Blank, DateText, Blank, (a, d, b) => a + d + b)
            from time in Gen.Frequency((4, TimeText), (1, Blank))
            select (culture, date, time)).MustHold(typed => In(typed.culture, () =>
        {
            var read = MomentParse.Compose(typed.date, typed.time);
            if (Named(typed.date, typed.time) is not { } owed)
            {
                return !read.Ok && read.ErrorPart != MomentPart.None && read.ErrorKey.Length > 0;
            }

            var (date, time) = MomentParse.Split(read.Canonical);
            return read.Ok && read.Canonical == owed && MomentParse.Compose(date, time) == read;
        }));

    /// <summary>The amount of "from now" is taken exactly when it is a whole number above zero, and goes to the
    /// engine as that number whatever stood around it.</summary>
    [Fact]
    [Trait(Searching.Trait, Searching.Weekly)]
    public void A_typed_amount_is_a_whole_number_above_zero_or_a_refusal_on_every_machine()
        => (from culture in Culture
            from amount in Gen.Select(Blank, Gen.Frequency((3, Gen.ULong[0, 1UL << 33].Select(n => n.ToString("0000", CultureInfo.InvariantCulture))), (2, Nearly)), Blank,
                (a, n, b) => a + n + b)
            from sign in Gen.OneOf("+", "-")
            select (culture, amount, sign)).MustHold(typed => In(typed.culture, () =>
        {
            var digits = typed.amount.Trim().TrimEnd('\0'); // .NET reads a number past these and drops them
            var number = Regex.IsMatch(digits, @"\A[0-9]+\z") && ulong.TryParse(digits, NumberStyles.None, CultureInfo.InvariantCulture, out var n) ? n : 0;
            var owed = number is >= 1 and <= uint.MaxValue
                ? typed.sign + number.ToString(CultureInfo.InvariantCulture) + "d"
                : null;
            return RelativeMoment.ShiftToken(typed.sign, typed.amount, "d") == owed;
        }));

    private static readonly Gen<string> Argument = Gen.OneOf(
        "a", "--x=1", " ", "\t", "\u00a0", "\u3000", "\\", @"C:\zq zq\", "&", "%OS%", "ż", "\U0001F600", "'").Array[0, 5].Select(string.Concat);

    /// <summary>The arguments typed for an application are the ones it is given: one that is empty or holds a
    /// blank is typed inside double quotes, and blanks of any width stand between two of them. The same rule and
    /// the same check the command line has (<c>run/args.rs</c>).</summary>
    [Fact]
    [Trait(Searching.Trait, Searching.Weekly)]
    public void Typed_arguments_are_split_into_the_ones_they_were_written_from()
        => Gen.Select(Argument.Array[0, 6], Gen.OneOf(" ", "  ", "\t", " \t ")).MustHold(typed =>
            TargetArguments.Split(string.Join(typed.Item2, typed.Item1.Select(a => a.Length == 0 || a.Any(char.IsWhiteSpace) ? $"\"{a}\"" : a)))
                .SequenceEqual(typed.Item1));

    private static readonly Gen<string> Name = Gen.OneOf(
        "zq", ".exe", ".EXE", ".bat", ".cmd", ".ps1", ".Ps1", ".lnk", ".txt", ".", "..", "\\", "/", ":", "C:", @"C:\", @"\\", @"\\?\", "|", "\"", "<", "*", "?",
        " ", "\0", "\n", "ı", "\U0001F600", new string('x', 40_000)).Array[0, 6].Select(string.Concat);

    /// <summary>Any name dropped on the window or handed to it at its start is a target or none, by its ending
    /// alone, and never an error: the name comes from a drag or a command line, not from a file that exists.</summary>
    [Fact]
    [Trait(Searching.Trait, Searching.Weekly)]
    public void Any_name_is_a_target_by_its_ending_or_none_on_every_machine()
        => (from culture in Culture
            from name in Name
            select (culture, name)).MustHold(given => In(given.culture, () =>
        {
            string[] targets = [".exe", ".bat", ".cmd", ".ps1", ".lnk"];
            var file = given.name[(given.name.LastIndexOfAny(['\\', '/', ':']) + 1)..];
            var owed = targets.Any(ending => file.EndsWith(ending, StringComparison.OrdinalIgnoreCase));
            var dropped = DroppedTarget.Candidate(new[] { given.name });
            var started = DroppedTarget.FromCommandLine([given.name], @"C:\zq");
            return dropped == (owed ? given.name : null) && (started is null || Path.IsPathFullyQualified(started));
        }), given => $"'{given.culture}', {given.name.Length} characters: {given.name[..Math.Min(given.name.Length, 100)]}");
}
