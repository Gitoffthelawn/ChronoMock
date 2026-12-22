using ChronoMock.App.Localization;
using ChronoMock.Protocol;

namespace ChronoMock.App.Calc;

/// <summary>A variant option: the choice's own word (<c>before</c>, ...) plus its translation key.</summary>
public sealed record VariantOption(string Token, string LabelKey)
{
    public string DisplayText => TranslationKeyConverter.Resolve(LabelKey);
}

/// <summary>One preset-parameter input in the active-preset panel (7.3, docs/04 4.2). A <c>date</c>
/// parameter is a text box (a bare date is midnight) - a <c>duration</c> is an amount plus a unit - a
/// <c>variant</c> is a choice. Seeded from the default the catalogue gives, and left EMPTY where the preset
/// gives none. The label is the preset's own name for the parameter, or its id where the file names none.
/// Editing raises <see cref="ValueChanged"/> so the parent re-resolves.</summary>
public sealed partial class ParamInputViewModel : ObservableObject
{
    // The shape of a complete date as the engine writes and reads one - a date, optionally with its time,
    // the year written in full (four digits or more, a minus before the common era) - not its validity:
    // the engine judges the calendar, and its sentence shows when a full shape is no date. Generated at
    // build time like the shapes in Session/MomentParse.cs. It is anchored and has no nested repetition,
    // so a match takes time linear in the text and needs no timeout.
    [System.Text.RegularExpressions.GeneratedRegex(
        @"^-?\d{4,}-\d{2}-\d{2}(T\d{2}:\d{2}:\d{2})?$", System.Text.RegularExpressions.RegexOptions.CultureInvariant)]
    private static partial System.Text.RegularExpressions.Regex DateShape();

    private string _label;
    private string _dateText = string.Empty;
    private string _amount = string.Empty;
    private UnitOption _unit;
    private VariantOption? _variant;

    public ParamInputViewModel(
        CatalogueParameter param, IReadOnlyList<UnitOption> units, string culture = LocalizationService.DefaultCulture)
    {
        ArgumentNullException.ThrowIfNull(param);
        ArgumentNullException.ThrowIfNull(units);
        Param = param;
        Units = units;
        IsDate = param.Type == "date";
        IsDuration = param.Type == "duration";
        IsVariant = param.Type == "variant";

        _label = LabelIn(culture);
        VariantOptions = [.. (param.Choices ?? []).Select(c => new VariantOption(c.Label, $"calc.variant.{c.Label}"))];

        // 🔴 NOTHING INVENTED (R4-S22). A duration without a default used to show "1 day" and compute with it,
        // and a variant without one showed "day before" - values nobody entered, while the engine said the
        // parameter had no value. Now an input the preset leaves empty IS empty, and the "fill in the
        // parameters" note is true. The unit list still needs a selection, so it starts on days, harmless with
        // no amount beside it.
        var days = units.FirstOrDefault(u => u.Token == "d") ?? units[0];
        _unit = days;
        var given = param.Default;
        if (IsDate && given.ValueKind == System.Text.Json.JsonValueKind.String)
        {
            _dateText = ShownDate(given.GetString()!);
        }
        else if (IsDuration && given.ValueKind == System.Text.Json.JsonValueKind.Object)
        {
            _amount = given.GetProperty("amount").GetInt64().ToString(System.Globalization.CultureInfo.InvariantCulture);
            var token = given.GetProperty("unit").GetString();
            _unit = units.FirstOrDefault(u => u.Token == token) ?? days;
        }
        else if (IsVariant && given.ValueKind == System.Text.Json.JsonValueKind.String)
        {
            var label = given.GetString();
            _variant = VariantOptions.FirstOrDefault(v => v.Token == label);
        }
    }

    public CatalogueParameter Param { get; }
    public IReadOnlyList<UnitOption> Units { get; }

    /// <summary>
    /// The preset's own name for it (R4/19), in the window's language or English. The id is the last resort,
    /// for a file that names none: before labels it was all the window had, and it showed "trial length"
    /// above a field in every language.
    /// </summary>
    public string Label { get => _label; private set => Set(ref _label, value); }

    /// <summary>The name again in the window's new language. What was typed into the input stays.</summary>
    internal void Reword(string culture) => Label = LabelIn(culture);

    private string LabelIn(string culture)
    {
        var named = PresetInfo.Localized(Param.Label, culture);
        return string.IsNullOrWhiteSpace(named) ? Param.Id.Replace('_', ' ') : named;
    }

    public bool IsDate { get; }
    public bool IsDuration { get; }
    public bool IsVariant { get; }

    /// <summary>The choices of a variant parameter, as the catalogue lists them.</summary>
    public IReadOnlyList<VariantOption> VariantOptions { get; }

    /// <summary>Raised once for each change of the value - the date, the amount, the unit or the choice - and
    /// for nothing else (R5-WY5). The builder resolved the preset again on EVERY property this raised, and a
    /// date raises two (its text and the calendar's day), so each keystroke in a date resolved twice. A list
    /// of property names kept by the builder instead would miss the next value property in silence.</summary>
    public event EventHandler? ValueChanged;

    public string DateText
    {
        get => _dateText;
        set
        {
            if (Set(ref _dateText, value))
            {
                RaisePropertyChanged(nameof(SelectedDate));
                ValueChanged?.Invoke(this, EventArgs.Empty);
            }
        }
    }

    /// <summary>The calendar popup of the shared date input binds here, the way it does on a MomentField:
    /// a picked day writes the ISO date text, a typed valid ISO date moves the calendar. Culture-invariant
    /// either way (rule 2). Null while the text is not a date - the calendar then shows no selection
    /// rather than a guess.</summary>
    public DateTime? SelectedDate
    {
        get => DateTime.TryParseExact(
            _dateText, "yyyy-MM-dd", System.Globalization.CultureInfo.InvariantCulture,
            System.Globalization.DateTimeStyles.None, out var d)
            ? d
            : null;
        set
        {
            if (value is { } picked)
            {
                DateText = picked.ToString("yyyy-MM-dd", System.Globalization.CultureInfo.InvariantCulture);
            }
        }
    }

    public string Amount { get => _amount; set => SetValue(ref _amount, value); }
    public UnitOption Unit { get => _unit; set => SetValue(ref _unit, value); }
    public VariantOption? Variant { get => _variant; set => SetValue(ref _variant, value); }

    private void SetValue<T>(ref T field, T value, [System.Runtime.CompilerServices.CallerMemberName] string? name = null)
    {
        if (Set(ref field, value, name))
        {
            ValueChanged?.Invoke(this, EventArgs.Empty);
        }
    }

    /// <summary>The parameter id, used to build the value map.</summary>
    public string Id => Param.Id;

    /// <summary>The resolved value, or null while it is not there yet: a date not entered, an amount left
    /// blank, a variant not chosen, or a parameter type this build does not resolve (the catalogue lists only
    /// the types the engine builds, so that last one is a defence).</summary>
    public ParamValue? ToValue()
    {
        if (IsVariant)
        {
            return _variant is { } chosen ? new VariantValue(chosen.Token) : null;
        }

        if (IsDuration)
        {
            // Blank is "not entered yet", like a half-typed date. Anything else goes to the engine as typed,
            // so its own reason shows for an amount it cannot read.
            var amount = _amount.Trim();
            return amount.Length > 0 ? new DurationValue(amount, _unit.Token) : null;
        }

        if (IsDate)
        {
            // Only a date-shaped text is a value. The field updates on every keystroke now that it is the
            // shared date input (the calendar needs the live text), so "2026-0" on the way to a date must
            // count as not entered yet rather than reach the engine and flash an error mid-word. A full
            // shape that is no date (2026-02-31) still goes through, so the engine's own reason shows.
            var text = _dateText.Trim();
            return DateShape().IsMatch(text) ? new DateValue(text) : null;
        }

        return null;
    }

    // A default at midnight is shown as the bare date the field is made for - the same moment, the form a
    // person types. One with a time keeps it: cutting it off would move the moment without a word.
    private static string ShownDate(string iso)
        => iso.EndsWith("T00:00:00", StringComparison.Ordinal) ? iso[..^"T00:00:00".Length] : iso;
}
