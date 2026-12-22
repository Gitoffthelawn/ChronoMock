using System.Windows;
using ChronoMock.App.Settings;

namespace ChronoMock.App.Views;

/// <summary>
/// The settings window. Opened through <see cref="Show"/>, which gives it its owner, for the reason
/// <see cref="AboutDialog"/> is: a dialog with no owner opens wherever Windows likes and does not stay above
/// the application.
/// </summary>
public partial class SettingsDialog
{
    internal SettingsDialog(SettingsViewModel model)
    {
        InitializeComponent();
        DataContext = model;

        // Read when the window is shown, not when it is built: reading runs the engine, and a window built in a
        // test must start nothing.
        Loaded += (_, _) => _ = model.LoadCalendarsAsync();
        Closed += (_, _) => model.Abandon();
    }

    /// <summary>Show the settings over their owner.</summary>
    internal static void Show(Window owner, SettingsViewModel model)
        => new SettingsDialog(model) { Owner = owner }.ShowDialog();

    private void OnCloseClick(object sender, RoutedEventArgs e) => Close();
}
