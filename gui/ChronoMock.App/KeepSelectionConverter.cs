using System.Globalization;
using System.Windows.Data;

namespace ChronoMock.App;

/// <summary>
/// The selection of a picker whose rows are replaced under it. WPF empties the selection first and writes
/// that back, which says nothing about the choice, so nothing is written: the model says what is chosen once
/// the new rows are there.
/// </summary>
/// <remarks>
/// A setter that ignores the empty value is not enough. WPF then reads the model back while it is still
/// emptying the selection, takes the answer for a selection it already has, and draws the closed picker blank
/// (measured in a shown window, 2026-12-24).
/// </remarks>
public sealed class KeepSelectionConverter : IValueConverter
{
    public object? Convert(object? value, Type targetType, object? parameter, CultureInfo culture) => value;

    public object ConvertBack(object? value, Type targetType, object? parameter, CultureInfo culture)
        => value ?? Binding.DoNothing;
}
