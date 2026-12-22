using ChronoMock.App.Localization;
using ChronoMock.Protocol;

namespace ChronoMock.App.Calc;

/// <summary>
/// A calendar option: the id passed to <c>--calendar</c> (null = omit it) plus its label. The label is a
/// translation key for a calendar this window ships a text for, and for any other the calendar file's own
/// English name, or its id when the file names none (R5-D66) - shown as written, because a key the window
/// does not know is shown as itself (<see cref="TranslationKeyConverter.Resolve"/>).
/// </summary>
public sealed record CalendarOption(string? Id, string LabelKey)
{
    // The calendars this window has a text of its own for - the ones it ships. Texts, not a list of what
    // exists: what exists is the engine's answer (chrono calendars, R5-P12).
    private static readonly (string Id, string LabelKey)[] ShippedLabels =
    [
        ("us-banking", "calc.cal.us_banking"),
        ("us-federal", "calc.cal.us_federal"),
        ("pl", "calc.cal.pl"),
    ];

    public string DisplayText => TranslationKeyConverter.Resolve(LabelKey);

    /// <summary>No calendar - the option every list starts with.</summary>
    public static CalendarOption None { get; } = new(null, "calc.cal.none");

    /// <summary>The list before the engine has answered, and with no engine to ask (a test): no calendar,
    /// then the calendars this window ships.</summary>
    public static IReadOnlyList<CalendarOption> Shipped { get; } =
        [None, .. ShippedLabels.Select(s => new CalendarOption(s.Id, s.LabelKey))];

    /// <summary>The option for a calendar the engine listed.</summary>
    public static CalendarOption From(CatalogueCalendar calendar)
    {
        ArgumentNullException.ThrowIfNull(calendar);
        var label = ShippedLabels.Where(s => SameId(s.Id, calendar.Id)).Select(s => s.LabelKey).FirstOrDefault()
            ?? (string.IsNullOrWhiteSpace(calendar.Name?.En) ? calendar.Id : calendar.Name.En);
        return new CalendarOption(calendar.Id, label);
    }

    /// <summary>Whether two calendar ids name the same calendar - without case, the way the engine finds its
    /// file on Windows (<c>--calendar PL</c> counts in <c>pl.json</c>).</summary>
    public static bool SameId(string? a, string? b) => string.Equals(a, b, StringComparison.OrdinalIgnoreCase);
}
