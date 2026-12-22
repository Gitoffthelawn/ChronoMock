using System.Text.Json;
using System.Text.Json.Serialization;

namespace ChronoMock.App.Settings;

/// <summary>
/// What the user chose for the window itself, as <c>settings/settings.json</c> keeps it (docs/04). A choice
/// nobody made is absent from the file, so a default can change in a later version without a file somewhere
/// still holding the old one.
/// <para>
/// Local-only and marked unstable, like the session history: it is not an exchange format.
/// </para>
/// </summary>
public sealed record AppSettings
{
    /// <summary>The shape this build reads and writes.</summary>
    internal const int CurrentSchema = 1;

    public static AppSettings Default { get; } = new();

    /// <summary>
    /// What stands in for settings that are there and cannot be read: the defaults, except that no session is
    /// saved. The file may say not to save any, and its silence is no permission - so the first choice made
    /// over it keeps the history off as well, until somebody turns it on.
    /// </summary>
    internal static AppSettings Unread { get; } = new() { KeepHistory = false };

    [JsonPropertyName("schema")] public int Schema { get; init; } = CurrentSchema;

    [JsonPropertyName("stability")] public string Stability { get; init; } = "unstable";

    /// <summary>The language of the window as the tag of its strings file (<c>en</c>, <c>pl</c>), or null to
    /// follow the language Windows is shown in.</summary>
    [JsonPropertyName("language")] public string? Language { get; init; }

    /// <summary>The zone the session form opens with, as a Windows bias in minutes like the history keeps it,
    /// or null for UTC.</summary>
    [JsonPropertyName("start_zone_bias_min")] public int? StartZoneBiasMin { get; init; }

    /// <summary>The holiday calendar the calculator opens with, by the id the engine lists it under, or null
    /// for none.</summary>
    [JsonPropertyName("start_calendar")] public string? StartCalendar { get; init; }

    /// <summary>Whether finished sessions go to the history, or null for the default, which is yes.</summary>
    [JsonPropertyName("keep_history")] public bool? KeepHistory { get; init; }

    /// <summary>Where the main window was when it was last closed, or null before the first close.</summary>
    [JsonPropertyName("window")] public WindowPlacement? Window { get; init; }

    /// <summary>What a later version wrote that this one does not know, carried through a change so that going
    /// back a version and forward again loses no choice.</summary>
    [JsonExtensionData] public IDictionary<string, JsonElement>? FromLaterVersions { get; init; }

    /// <summary>
    /// These settings with every choice the settings window offers back at its default. The window's place is
    /// not one of them - nobody chose it there - and neither is what a later version added.
    /// </summary>
    internal AppSettings WithDefaultChoices()
        => this with { Language = null, StartZoneBiasMin = null, StartCalendar = null, KeepHistory = null };

    /// <summary>These settings with the place the window was closed at, keeping what a later version said about
    /// the one before it.</summary>
    internal AppSettings ClosedAt(WindowPlacement placement)
        => this with { Window = placement with { FromLaterVersions = Window?.FromLaterVersions } };

    /// <summary>Whether every choice the settings window offers is at its default.</summary>
    [JsonIgnore]
    internal bool HasDefaultChoices
        => Language is null && StartZoneBiasMin is null && StartCalendar is null && KeepHistory is null;
}

/// <summary>A window's place on the desktop in WPF units, for the size it has when it is not maximized.</summary>
public sealed record WindowPlacement
{
    [JsonPropertyName("left")] public double Left { get; init; }

    [JsonPropertyName("top")] public double Top { get; init; }

    [JsonPropertyName("width")] public double Width { get; init; }

    [JsonPropertyName("height")] public double Height { get; init; }

    [JsonPropertyName("maximized")] public bool Maximized { get; init; }

    /// <summary>What a later version wrote about the place, carried as <see cref="AppSettings.FromLaterVersions"/>
    /// is.</summary>
    [JsonExtensionData] public IDictionary<string, JsonElement>? FromLaterVersions { get; init; }
}
