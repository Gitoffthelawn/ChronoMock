using System.Globalization;
using System.Windows;
using ChronoMock.App.Calc;
using ChronoMock.App.Localization;

namespace ChronoMock.App.Settings;

/// <summary>
/// What the settings do to the main window: the form, the calculator and the place it opens with, the history
/// it keeps, and the language it speaks. The one type that knows both sides, so the window does not have to
/// know the settings and the settings do not know there is a window.
/// </summary>
internal sealed class WindowSettings
{
    private readonly SettingsKeeper _keeper;

    /// <summary>The state the window was last open in. A minimized window says nothing about it, and closing one
    /// used to forget that it was maximized before.</summary>
    private WindowState _openState;

    internal WindowSettings(SettingsKeeper keeper) => _keeper = keeper;

    /// <summary>Every setting at its default and nowhere to keep another - for a window built in a test.</summary>
    internal static WindowSettings Unsaved() => new(new SettingsKeeper(new InMemorySettingsStore()));

    /// <summary>The calendars to offer, beginning with the one from the settings. A list of its own for each
    /// caller, because each reads it when it is first looked at.</summary>
    internal CalendarChoices OfferedCalendars() => new(AppPaths.CalendarCatalogue, _keeper.Current.StartCalendar);

    /// <summary>Put into a window nobody has touched yet what the settings say about it, and keep its history on
    /// or off as they change.</summary>
    internal void OpenWith(Window window, SessionViewModel session)
    {
        OpenWhereItWasClosed(window, _keeper.Current.Window);
        _openState = window.WindowState;
        window.StateChanged += (_, _) =>
        {
            if (window.WindowState != WindowState.Minimized)
            {
                _openState = window.WindowState;
            }
        };
        session.Setup.OpenInZone(_keeper.Current.StartZoneBiasMin);
        session.History.OffKey = _keeper.HistoryOffKey;
        _keeper.Changed += (_, _) => session.History.OffKey = _keeper.HistoryOffKey;
    }

    /// <summary>
    /// The size and the place the last window was closed at, or the middle of the primary screen when that place
    /// is on none any more. The place is the one a window has when it is not maximized, so a window that opens
    /// maximized still has somewhere to go back to.
    /// </summary>
    private static void OpenWhereItWasClosed(Window window, WindowPlacement? last)
    {
        if (last is null
            || WindowPlaces.Fit(last, new Size(window.MinWidth, window.MinHeight), WindowPlaces.WorkAreas()) is not { } spot)
        {
            return;
        }

        window.Width = spot.Size.Width;
        window.Height = spot.Size.Height;
        window.WindowStartupLocation = WindowStartupLocation.Manual;
        window.Left = spot.Corner.X;
        window.Top = spot.Corner.Y;
        if (last.Maximized)
        {
            window.WindowState = WindowState.Maximized;
        }
    }

    /// <summary>Remember where a closing window stands: read here, written in the background. A window that was
    /// never shown stands nowhere.</summary>
    internal Task RememberAsync(Window window)
    {
        var place = window.RestoreBounds;
        return place.IsEmpty
            ? Task.CompletedTask
            : _keeper.RememberAsync(new WindowPlacement
            {
                Left = place.Left,
                Top = place.Top,
                Width = place.Width,
                Height = place.Height,
                Maximized = _openState == WindowState.Maximized,
            });
    }

    /// <summary>Show the settings window over its owner.</summary>
    internal void Show(Window owner, SessionViewModel session, CalculatorViewModel calculator)
        => Views.SettingsDialog.Show(owner, new SettingsViewModel(_keeper, OfferedCalendars(), chosen => Speak(chosen, session, calculator)));

    /// <summary>Every open window in the chosen language, or in Windows' own for null. Answers why it could not,
    /// or null when it did.</summary>
    private static string? Speak(string? chosen, SessionViewModel session, CalculatorViewModel calculator) => LanguageSwitch.To(
        Application.Current,
        LanguageChoice.Resolve(chosen, CultureInfo.CurrentUICulture, LocalizationService.AvailableCultures()),
        () =>
        {
            session.Setup.Reword();
            session.ServiceNews.Reword();
            calculator.Reword();
        });
}
