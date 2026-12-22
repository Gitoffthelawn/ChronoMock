using System.Windows;
using System.Windows.Controls;
using ChronoMock.App;
using ChronoMock.App.Views;

namespace ChronoMock.App.Tests;

/// <summary>
/// The three phases as a layout test needs them: the real view over a state, with the section that holds
/// what the test is about opened.
/// </summary>
internal static class PhaseViews
{
    internal static FrameworkElement SetupView(SessionViewModel model, string? openSection = null)
        => Opened(new SetupPhaseView { DataContext = model }, openSection);

    internal static FrameworkElement SessionView(SessionViewModel model, string? openSection = null)
        => Opened(new SessionPhaseView { DataContext = PhaseStates.WithTarget(model) }, openSection);

    internal static FrameworkElement ResultView(SessionViewModel model, string? openSection = null)
        => Opened(new ResultPhaseView { DataContext = model }, openSection);

    /// <summary>Opens the named section, and fails loudly when it is not there - a state that silently stayed
    /// folded would be read as the startup state under another name.</summary>
    internal static FrameworkElement Opened(FrameworkElement view, string? openSection)
    {
        if (openSection is not null)
        {
            // Through the logical tree, not FindName: the audit block is a control of its own now, and
            // FindName on the phase does not see into it.
            var section = LayoutProbe.FindNamed(view, openSection) as Expander
                ?? throw new InvalidOperationException($"{view.GetType().Name} has no section called {openSection}");
            section.IsExpanded = true;
        }

        return view;
    }
}
