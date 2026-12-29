using System.Text.Json.Serialization;

namespace ChronoMock.App;

/// <summary>A Windows service chosen for a session (ADR-40): the name Windows knows it by, and the name people
/// see in the list of services. The history keeps both, so an old session is still readable after the service was
/// uninstalled.</summary>
public sealed record ChosenService(
    [property: JsonPropertyName("name")] string Name,
    [property: JsonPropertyName("title")] string Title)
{
    /// <summary>The service in one word or few: the name people see, or the one Windows uses when that is not
    /// known.</summary>
    [JsonIgnore] public string Label => Title.Length > 0 ? Title : Name;

    /// <summary>The service with both names, for a line that has to say exactly which one is meant.</summary>
    [JsonIgnore] public string FullName => Named(Title, Name);

    /// <summary>A service by the name people see, with the one Windows uses beside it when it is another one, as
    /// the command line writes it.</summary>
    internal static string Named(string title, string name)
        => title.Length == 0 || title == name ? name : $"{title} ({name})";

    /// <summary>Whether two names mean one service. Windows does not tell capitals apart in them.</summary>
    internal static bool SameName(string a, string b) => string.Equals(a, b, StringComparison.OrdinalIgnoreCase);
}
