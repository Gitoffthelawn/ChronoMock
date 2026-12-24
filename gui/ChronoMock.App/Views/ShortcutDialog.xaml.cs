using System.Windows;

namespace ChronoMock.App.Views;

/// <summary>
/// The window that makes a session shortcut. Opened through <see cref="Show"/>, which gives it its owner, for the
/// reason <see cref="SettingsDialog"/> is.
/// </summary>
public partial class ShortcutDialog
{
    internal ShortcutDialog(ShortcutViewModel model)
    {
        InitializeComponent();
        DataContext = model;

        // The question and the folder picker stand over this window, not over the one under it.
        model.AttachShell(new WindowShellInteraction(this));

        // Asked when the window is shown, not when it is built: asking runs the engine, and a window built in a
        // test must start nothing.
        Loaded += (_, _) => _ = model.CheckAsync();
        Closing += (_, e) => e.Cancel = !model.CanClose; // by the title bar as well, which has no button to dim
        Closed += (_, _) => model.Abandon();
    }

    /// <summary>Show the dialog over its owner.</summary>
    internal static void Show(Window owner, ShortcutViewModel model)
        => new ShortcutDialog(model) { Owner = owner }.ShowDialog();

    private void OnCloseClick(object sender, RoutedEventArgs e) => Close();
}
