using System.Windows;

namespace ChronoMock.App.Views;

/// <summary>
/// The window that chooses from a list the engine reads - Windows services, or programs that run now. Opened
/// through <see cref="Choose"/>, which gives it its owner, for the reason <see cref="SettingsDialog"/> is.
/// </summary>
public partial class ChoiceDialog
{
    private bool _taken;

    internal ChoiceDialog(ChoiceListViewModel model)
    {
        InitializeComponent();
        DataContext = model;

        // Read when the window is shown, not when it is built: reading runs the engine, and a window built in a
        // test must start nothing.
        Loaded += (_, _) => _ = model.LoadAsync();
        Closed += (_, _) => model.Abandon();
    }

    /// <summary>Show the dialog over its owner. True when the choice was taken, and false for every other way
    /// out, which leaves the form as it was.</summary>
    internal static bool Choose(Window owner, ChoiceListViewModel model)
    {
        var dialog = new ChoiceDialog(model) { Owner = owner };
        dialog.ShowDialog();
        return dialog._taken;
    }

    private void OnTakeClick(object sender, RoutedEventArgs e)
    {
        _taken = true;
        Close();
    }

    private void OnCancelClick(object sender, RoutedEventArgs e) => Close();
}
