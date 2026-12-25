using ChronoMock.App.Localization;
using ChronoMock.Protocol;

namespace ChronoMock.App.Calc;

/// <summary>
/// What stands under a calendar picker about the calendar chosen in it, in the window's language: the years it
/// covers and the day it was last checked against the law, a caution once that check is over a year old, and
/// what the file itself says a person should know first, such as days off it leaves out.
/// </summary>
/// <remarks>
/// Said before anything is counted. The result has a mark for the same thing (<c>calendar_outdated</c>), but it
/// comes only with a date past the check, so somebody opening a copy years old would first see a working day
/// counted and nothing about how old the holidays behind it are.
/// </remarks>
public sealed record CalendarAbout(string Checked, string Warning, string Note)
{
    public bool HasWarning => Warning.Length > 0;

    public bool HasNote => Note.Length > 0;

    /// <summary>What to say about <paramref name="calendar"/> on the day <paramref name="today"/>. The last
    /// day its check counts as fresh is the engine's to say, so the window only compares.</summary>
    public static CalendarAbout Of(CatalogueCalendar calendar, DateOnly today)
    {
        ArgumentNullException.ThrowIfNull(calendar);
        return new CalendarAbout(
            TextFormat.Translate("calc.cal.checked", calendar.ValidFrom, calendar.LawAsOf.ToString("O")),
            today > calendar.FreshUntil ? TranslationKeyConverter.Resolve("calc.cal.outdated") : string.Empty,
            calendar.Note?.In(LocalizationService.CurrentCulture) ?? string.Empty);
    }
}
