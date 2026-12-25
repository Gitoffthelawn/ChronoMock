using ChronoMock.App.Localization;
using ChronoMock.Protocol;

namespace ChronoMock.App.Calc;

/// <summary>
/// A calendar option: the id passed to <c>--calendar</c> (null = omit it) plus its label. The label is a
/// translation key for "no calendar", and for a calendar the name its own file gives it in the window's
/// language, or its id when the file names none (R5-D66) - shown as written, because a key the window does not
/// know is shown as itself (<see cref="TranslationKeyConverter.Resolve"/>).
/// </summary>
public sealed record CalendarOption(string? Id, string LabelKey)
{
    public string DisplayText => TranslationKeyConverter.Resolve(LabelKey);

    /// <summary>What the window says about this calendar under the picker - nothing for "no calendar" and for
    /// one the engine has not listed yet.</summary>
    public CalendarAbout? About { get; init; }

    /// <summary>No calendar - the option every list starts with.</summary>
    public static CalendarOption None { get; } = new(null, "calc.cal.none");

    /// <summary>The option for a calendar the engine listed, in the window's language, as it stands on the day
    /// <paramref name="today"/>.</summary>
    public static CalendarOption From(CatalogueCalendar calendar, DateOnly today)
    {
        ArgumentNullException.ThrowIfNull(calendar);
        var name = calendar.Name?.In(LocalizationService.CurrentCulture);
        return new CalendarOption(calendar.Id, string.IsNullOrWhiteSpace(name) ? calendar.Id : name)
        {
            About = CalendarAbout.Of(calendar, today),
        };
    }

    /// <summary>Whether two calendar ids name the same calendar - without case, the way the engine finds its
    /// file on Windows (<c>--calendar PL</c> counts in <c>pl.json</c>).</summary>
    public static bool SameId(string? a, string? b) => string.Equals(a, b, StringComparison.OrdinalIgnoreCase);
}
