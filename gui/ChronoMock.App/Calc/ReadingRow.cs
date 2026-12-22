using System.Collections.ObjectModel;
using ChronoMock.Protocol;

namespace ChronoMock.App.Calc;

/// <summary>One reading of an analyzed date (7.3): its interpretation label (a key), the resolved date with
/// its weekday, and any significance markers. Built from the engine's <see cref="CalcReading"/>.</summary>
public sealed class ReadingRow
{
    public ReadingRow(CalcReading reading)
    {
        ReadingLabelKey = $"calc.reading.{reading.Reading}";
        var t = reading.Iso.IndexOf('T', StringComparison.Ordinal);
        Date = t >= 0 ? reading.Iso[..t] : reading.Iso;
        // The time the engine says this reading has to show - always for an epoch reading, for an ISO one
        // only when the pasted text wrote it. It used to be cut off with the rest of `iso` (R4-S23).
        Time = reading.Time ?? string.Empty;
        // The engine sends the weekday name in English - map it to a key so the view renders it in the
        // current language (rule 15), rather than baking an English literal into a bound string. Kept as a
        // key (not resolved here) so this row stays language-neutral and unit-testable without a WPF host.
        WeekdayKey = ResultProjection.WeekdayKey(reading.Metadata.Weekday);
        Significance = new ObservableCollection<string>(reading.Significance.Select(key => $"calc.sig.{key}"));
    }

    public string ReadingLabelKey { get; }

    /// <summary>Translation key for the weekday name, rendered via KeyToText. Paired with <see cref="Date"/>.</summary>
    public string WeekdayKey { get; }

    /// <summary>The resolved date (no time), shown next to the weekday.</summary>
    public string Date { get; }

    /// <summary>The time of day after the date, or empty when the reading has none to show.</summary>
    public string Time { get; }

    public ObservableCollection<string> Significance { get; }
}
