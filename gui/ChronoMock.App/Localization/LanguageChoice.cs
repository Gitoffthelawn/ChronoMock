using System.Globalization;

namespace ChronoMock.App.Localization;

/// <summary>Which of the languages beside the program the window speaks.</summary>
internal static class LanguageChoice
{
    /// <summary>
    /// The language chosen in the settings, or the one Windows is shown in, or English - the first of them
    /// there is a strings file for.
    /// </summary>
    /// <param name="chosen">The tag from the settings, or null when nobody chose one.</param>
    /// <param name="windows">The language Windows shows itself in.</param>
    /// <param name="available">The languages with a strings file (<see cref="LocalizationService.AvailableCultures"/>).</param>
    /// <remarks>
    /// Windows names its language with a region (<c>pl-PL</c>) and a strings file usually does not, so the
    /// search goes from the full tag to its parents. A chosen language whose file is gone falls through to
    /// Windows' own, which is what the window would show had nobody chosen.
    /// </remarks>
    internal static string Resolve(string? chosen, CultureInfo windows, IReadOnlyList<string> available)
    {
        if (chosen is not null && Listed(chosen) is { } picked)
        {
            return picked;
        }

        for (var culture = windows; culture.Name.Length > 0; culture = culture.Parent)
        {
            if (Listed(culture.Name) is { } found)
            {
                return found;
            }
        }

        return LocalizationService.DefaultCulture;

        // The file's own spelling, because the tag becomes a file name again and a marker in the resources.
        string? Listed(string tag) => available.FirstOrDefault(a => string.Equals(a, tag, StringComparison.OrdinalIgnoreCase));
    }

    /// <summary>A language as its own speakers write it (<c>English</c>, <c>Polski</c>), so a reader who does
    /// not know the language on the screen still finds theirs. The tag itself for one Windows does not know.</summary>
    internal static string NativeName(string tag)
    {
        try
        {
            var culture = CultureInfo.GetCultureInfo(tag);
            var name = culture.NativeName;
            return name.Length == 0 ? tag : char.ToUpper(name[0], culture) + name[1..];
        }
        catch (CultureNotFoundException)
        {
            return tag;
        }
    }
}
