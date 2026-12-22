namespace ChronoMock.App.Calc;

/// <summary>
/// One output-format row: its translated label and the value the engine produced, or the out-of-range
/// marker when the moment falls outside what that format can hold.
/// <para>
/// Updated in place when a new result lands, not rebuilt (R4-Z4). A rebuilt row is a new control, so a
/// refresh took keyboard focus off the Copy button it was on, and a press that waited for the fresh result
/// had no button left to answer on. <see cref="HasValue"/> is false while the row shows the marker, which
/// is a sentence about the value rather than the value, so it is not something to copy (R4-Z3).
/// </para>
/// </summary>
public sealed class FormatRow : ObservableObject
{
    private string _label;
    private string _value;
    private bool _hasValue;

    /// <param name="copy">What the row's Copy says it did. A sibling of the screen's other copy outcomes, so a
    /// copy from one row silences another's. A row made alone gets one of its own.</param>
    public FormatRow(string label, string value, bool hasValue, CopyOutcome? copy = null)
    {
        _label = label;
        _value = value;
        _hasValue = hasValue;
        Copy = copy ?? new CopyOutcome();
    }

    /// <summary>The format this row shows, as the translation key of its label. Empty for the custom format,
    /// which has a mask for a name.</summary>
    internal string LabelKey { get; init; } = string.Empty;

    public string Label { get => _label; private set => Set(ref _label, value); }

    /// <summary>What the row's last copy did, shown on its Copy button (R5-D81).</summary>
    public CopyOutcome Copy { get; }

    public string Value { get => _value; private set => Set(ref _value, value); }

    /// <summary>Whether <see cref="Value"/> is a value of this format, as opposed to the marker saying there
    /// is none. Gates the row's Copy.</summary>
    public bool HasValue { get => _hasValue; private set => Set(ref _hasValue, value); }

    /// <summary>Name the row anew: a format's in another language, the custom format's after the mask that made
    /// its value.</summary>
    internal void Rename(string label) => Label = label;

    /// <summary>Show a new value in this row, or the marker when there is none.</summary>
    internal void Show(string value, bool hasValue)
    {
        Value = value;
        HasValue = hasValue;
    }
}
