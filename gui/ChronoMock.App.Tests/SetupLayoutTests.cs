using System.Windows;
using System.Windows.Controls;
using ChronoMock.App;
using ChronoMock.App.Views;

namespace ChronoMock.App.Tests;

/// <summary>
/// Where the setup form's lines ended up, on a real arrange pass.
/// </summary>
public class SetupLayoutTests
{
    /// <summary>
    /// The form "Set up again" lands on says which field it could not fill. The note used to live on the
    /// result screen only, and Set up again now leaves that screen for the form - so the sentence has to be
    /// on the form, visible, in the reader's words.
    /// </summary>
    /// <remarks>
    /// Measured on the render, because a count of rendered elements stays positive with the note removed or
    /// either of its bindings broken (a review of the sheet test said as much). Reversal probe: drop
    /// HistoryLoadNote from the setup footer, or bind its Text to a key that does not exist, and this reddens.
    /// </remarks>
    [Fact]
    public void The_form_set_up_again_lands_on_names_the_field_it_could_not_fill()
    {
        var (visible, text) = WpfTestHost.InvokeSettled(() =>
        {
            var view = new SetupPhaseView { DataContext = PhaseStates.SetupAfterRepeatWithMissingZone() };
            LayoutProbe.Settle(view);
            var note = LayoutProbe.Walk(view).Single(e => e.Name == "HistoryLoadNote");
            return (note.IsVisible, note.Text);
        });

        Assert.True(visible, "the note about the zone the load could not fill is not on the form");
        Assert.Equal(TranslationKeyConverter.Resolve("history.load_zone_missing"), text);
    }

    /// <summary>
    /// One section, one label column - measured on the arrange pass rather than declared.
    /// </summary>
    /// <remarks>
    /// 🔴 THIS GUARD EXISTS BECAUSE THE FAULT WAS MADE. When the launch fields were merged into the speed
    /// section they were given an IsSharedSizeScope of their own, so they agreed with each other and not
    /// with the row above: the mode list started at x=96 and both launch fields at x=150. Two label
    /// columns inside one section is the exact thing PartFormRow exists to remove, and nothing in the
    /// suite noticed - the sheet that would have shown it is Category=Integration, which the gate skips.
    ///
    /// Reversal probe: put Grid.IsSharedSizeScope="True" back on the inner StackPanel in
    /// SetupPhaseView.xaml and this reddens with two columns instead of one.
    ///
    /// The count is asserted as a literal beside the agreement, because "all the x values agree" is true
    /// of an empty set, and a filter that matched nothing would pass silently.
    /// </remarks>
    [Fact]
    public void Every_field_in_the_options_section_starts_at_one_x()
    {
        var columns = WpfTestHost.InvokeSettled(() =>
        {
            var view = new SetupPhaseView { DataContext = new SessionViewModel() };
            if (view.FindName("SpeedSection") is Expander section)
            {
                section.IsExpanded = true;
            }

            LayoutProbe.Settle(view);
            var elements = LayoutProbe.Walk(view);
            var band = elements.Single(e => e.Name == "SpeedSection").Bounds;

            return elements
                .Where(e => e.IsVisible
                    && (e.Kind == nameof(ComboBox) || e.Kind == nameof(TextBox))
                    && e.Bounds.Top >= band.Top
                    && e.Bounds.Bottom <= band.Bottom)
                .Select(e => (int)Math.Round(e.Bounds.X))
                .ToList();
        });

        Assert.Equal(OptionsSectionFields, columns.Count);
        Assert.Single(columns.Distinct());
    }

    /// <summary>The speed list, the arguments box and the working-folder box. A literal, so the agreement
    /// assertion above cannot be satisfied by a filter that matched nothing.</summary>
    private const int OptionsSectionFields = 3;

    /// <summary>
    /// The options section starts folded, and its header says the option that writes the machine registry
    /// is on.
    /// </summary>
    /// <remarks>
    /// 🔴 THIS GUARD EXISTS BECAUSE THE FAULT WAS MADE. The header carried a chip for every other option that
    /// is on, and none for this one, which is the option that writes HKLM and opens a debugging port in an
    /// application running as administrator. A repeated session ticks it again, so a tester could press Start
    /// with the registry write on and nothing on the setup screen saying so (found by review).
    ///
    /// The chip text is read from the resource the view uses and asserted to resolve, so a key that was
    /// never found cannot pass by comparing nothing with nothing. There are two controls, because one is
    /// not enough: a window as it opens (channel on, option not ticked) and one with the channel off. A
    /// chip bound to the channel instead of the option shows in the first and hides in the second, so only
    /// the pair tells it from the right binding.
    ///
    /// Reversal probes: delete the chip from SpeedSummary in SetupPhaseView.xaml and this reddens on the
    /// first assertion. Bind it to ReachEmbedded and it reddens on the second.
    /// </remarks>
    [Fact]
    public void A_folded_options_header_says_the_registry_option_is_on()
    {
        var (chip, ticked, opensUnticked, channelOff) = WpfTestHost.InvokeSettled(() =>
        {
            var text = Application.Current.TryFindResource("setup.chip_elevated_embedded") as string ?? "";

            static bool Shows(SessionViewModel model, string chipText)
            {
                var view = new SetupPhaseView { DataContext = model };
                LayoutProbe.Settle(view);
                return LayoutProbe.Walk(view).Any(e => e.IsVisible && e.Kind == nameof(TextBlock) && e.Text == chipText);
            }

            return (
                text,
                Shows(PhaseStates.SetupWithElevatedOption(), text),
                Shows(PhaseStates.SetupElevatedOptionOff(), text),
                Shows(PhaseStates.SetupElevatedWithoutChannel(), text));
        });

        Assert.NotEmpty(chip);
        Assert.True(ticked, "the option is ticked and the folded header does not say so");
        Assert.False(opensUnticked, "the option is not ticked, and a chip for it would say a session does what it does not");
        Assert.False(channelOff, "the channel is off and unticks the option, and the header must follow it");
    }
}
