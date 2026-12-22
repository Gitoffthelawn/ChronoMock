namespace ChronoMock.App.Calc;

/// <summary>A preset as the left-column list shows it (7.3): the localized name and "what this date tests"
/// subtitle, whether it needs parameters (marked - its unpack is a later slice), and the underlying
/// <see cref="PresetInfo"/> for unpacking into the builder.</summary>
public sealed class PresetItemViewModel(PresetInfo info, string culture)
{
    public PresetInfo Info { get; } = info;
    public string DisplayName { get; } = info.LocalizedName(culture);
    public string DisplayExplains { get; } = info.LocalizedExplains(culture);
    public bool IsParametric => Info.IsParametric;
}
