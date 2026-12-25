using System.Text.Json.Serialization;

namespace ChronoMock.Protocol;

/// <summary>
/// The calendar catalogue as the engine reads it (<c>chrono calendars --json</c>, schema
/// <c>chronomock.calendars/1</c>, docs/08 section 9c-quater). The window used to offer three calendars written
/// into its own code, so a calendar added as a data file could not be picked, and a preset whose market named
/// one the window did not know left the previous calendar in place without a word (R5-P12). Now the engine is
/// the one reader, and a calendar is listed here exactly when <c>calc --calendar</c> counts in it. Fields the
/// window does not use are not modelled - unknown fields are ignored (additive evolution).
/// </summary>
public sealed record CalendarCatalogue(
    [property: JsonPropertyName("schema")] string Schema,
    [property: JsonPropertyName("calendars")] IReadOnlyList<CatalogueCalendar> Calendars,
    [property: JsonPropertyName("refused")] IReadOnlyList<RefusedCalendarFile> Refused)
{
    /// <summary>The only catalogue schema this build reads.</summary>
    public const string SupportedSchema = "chronomock.calendars/1";
}

/// <summary>One listed calendar: the id <c>--calendar</c> takes, the country it is for, the file's own name for
/// it (absent when the file gives none), the first year it covers, the day its holidays were last checked
/// against the law, the last day that check counts as fresh, and what to know before counting in it.</summary>
public sealed record CatalogueCalendar(
    [property: JsonPropertyName("id")] string Id,
    [property: JsonPropertyName("country")] string Country,
    [property: JsonPropertyName("name")] CalendarName? Name,
    [property: JsonPropertyName("valid_from")] long ValidFrom,
    [property: JsonPropertyName("law_as_of")] DateOnly LawAsOf,
    [property: JsonPropertyName("fresh_until")] DateOnly FreshUntil,
    [property: JsonPropertyName("note")] CalendarText? Note = null);

/// <summary>A name a calendar file gives, to the calendar or to one of its holidays: in English, in the
/// language of the country it is for, and in Polish when the file has it.</summary>
public sealed record CalendarName(
    [property: JsonPropertyName("en")] string En,
    [property: JsonPropertyName("local")] string Local,
    [property: JsonPropertyName("pl")] string? Pl = null)
{
    /// <summary>The name for an interface in the language <paramref name="culture"/>.</summary>
    public string In(string culture) => CalendarText.In(culture, En, Pl);
}

/// <summary>A sentence of a calendar file: in English, and in Polish when the file has it.</summary>
public sealed record CalendarText(
    [property: JsonPropertyName("en")] string En,
    [property: JsonPropertyName("pl")] string? Pl = null)
{
    /// <summary>The sentence for an interface in the language <paramref name="culture"/>.</summary>
    public string In(string culture) => In(culture, En, Pl);

    /// <summary>The Polish text for a Polish interface when there is one, and the English one otherwise.</summary>
    internal static string In(string culture, string en, string? pl)
        => string.Equals(culture, "pl", StringComparison.OrdinalIgnoreCase) && !string.IsNullOrWhiteSpace(pl) ? pl : en;
}

/// <summary>A file the engine left out of the catalogue, with the sentence <c>--calendar</c> gives for it.</summary>
public sealed record RefusedCalendarFile(
    [property: JsonPropertyName("file")] string File,
    [property: JsonPropertyName("reason")] string Reason);

/// <summary>Where the window gets the calendar catalogue from - the engine in every build, an answer chosen by
/// the test in the tests (the pattern of <see cref="IPresetSource"/>).</summary>
public interface ICalendarSource
{
    /// <summary>Read the catalogue. Throws <see cref="CalcException"/> when the engine could not answer (its
    /// sentence, or a keyed one for a launch that failed or a limit reached), and
    /// <see cref="OperationCanceledException"/> when <paramref name="ct"/> is cancelled first.</summary>
    Task<CalendarCatalogue> ReadAsync(CancellationToken ct = default);
}

/// <summary>
/// Reads the catalogue by running <c>chrono calendars --dir &lt;folder&gt; --json</c>. The folder is always
/// passed, so the answer does not depend on where the engine happens to run from.
/// </summary>
public sealed class CalendarCatalogueClient(Func<string> chronoPath, string calendarsDir) : ICalendarSource
{
    public async Task<CalendarCatalogue> ReadAsync(CancellationToken ct = default)
    {
        var stdout = await CalcClient
            .RunKeyedAsync(chronoPath(), ["calendars", "--dir", calendarsDir, "--json"], null, ct)
            .ConfigureAwait(false);
        return Parse(stdout);
    }

    /// <summary>The catalogue in one answer of the engine's, refused when it is not one - a schema this build
    /// does not read is said as such rather than read as an empty list.</summary>
    public static CalendarCatalogue Parse(string json)
    {
        const string What = "the calendar catalogue";
        var catalogue = EngineAnswer.Read<CalendarCatalogue>(json, What, CalendarCatalogue.SupportedSchema);

        // An empty id is a part that is there and still names nothing, so no calendar could be picked by it.
        return catalogue.Calendars.All(c => c.Id.Length > 0)
            ? catalogue
            : throw EngineAnswer.Incomplete(What, "a calendar has no id");
    }
}
