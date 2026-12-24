using System.Windows;
using System.Windows.Controls;
using ChronoMock.App;
using ChronoMock.App.Views;

namespace ChronoMock.App.Tests;

/// <summary>
/// Where the running session's clocks, controls and errors ended up, on a real arrange pass.
/// </summary>
public class SessionLayoutTests
{
    /// <summary>
    /// The two clocks share the outer edges of the card under them, and the channel between them is wider
    /// than the padding inside either.
    /// </summary>
    /// <remarks>
    /// 🔴 THIS GUARD EXISTS BECAUSE THE FAULT WAS MADE. The first pair gave each clock a 4 px margin all
    /// round: 8 px between the clocks against 16 px of padding inside each, so the channel between two
    /// groups was narrower than the space inside one, and both outer edges stood 4 px inside the card below.
    ///
    /// Reversal probe: put back UniformGrid Columns="2" with a SpaceXs margin on each clock in
    /// SessionPhaseView.xaml and this reddens on the left edge.
    /// </remarks>
    [Fact]
    public void The_two_clocks_share_the_edges_of_the_card_under_them_and_stand_further_apart_than_its_padding()
    {
        var (fake, real, card, padding) = WpfTestHost.InvokeSettled(() =>
        {
            var view = new SessionPhaseView { DataContext = SessionStates.Running() };
            LayoutProbe.Settle(view);
            var elements = LayoutProbe.Walk(view);

            return (
                elements.Single(e => e.Name == "FakeClock").Bounds,
                elements.Single(e => e.Name == "RealClock").Bounds,
                elements.Single(e => e.Name == "ControlsCard").Bounds,
                ((Thickness)view.FindResource("CardPadding")).Left);
        });

        Assert.Equal(Math.Round(card.Left), Math.Round(fake.Left));
        Assert.Equal(Math.Round(card.Right), Math.Round(real.Right));
        Assert.Equal(Math.Round(fake.Width), Math.Round(real.Width));
        Assert.True(
            real.Left - fake.Right > padding,
            $"the clocks stand {real.Left - fake.Right} px apart, which is not wider than the {padding} px inside each");
    }

    /// <summary>
    /// Both control rows start at the x the line under them starts at.
    /// </summary>
    /// <remarks>
    /// 🔴 THIS GUARD EXISTS BECAUSE THE FAULT WAS MADE. Every button carried a uniform 4 px margin, the first
    /// one included, so both rows began 4 px inside their column while the reported speed and the jump note
    /// began on it.
    ///
    /// Reversal probe: set the ControlButton margin in SessionPhaseView.xaml back to SpaceXs and this reddens
    /// with two x values instead of one.
    ///
    /// The card's left edge is asserted too, because four readings agree perfectly over a tree the layout
    /// pass never reached - every one of them zero.
    /// </remarks>
    [Fact]
    public void Both_control_rows_start_where_the_line_under_them_starts()
    {
        var (starts, cardLeft) = WpfTestHost.InvokeSettled(() =>
        {
            var view = new SessionPhaseView { DataContext = SessionStates.Running() };
            LayoutProbe.Settle(view);
            var elements = LayoutProbe.Walk(view);

            int FirstButton(string row)
            {
                var band = elements.Single(e => e.Name == row).Bounds;
                return elements
                    .Where(e => e.IsVisible && e.Kind == nameof(Button) && band.Contains(e.Bounds))
                    .Min(e => (int)Math.Round(e.Bounds.X));
            }

            int Start(string name) => (int)Math.Round(elements.Single(e => e.Name == name).Bounds.X);

            int[] readings = [FirstButton("SpeedPresets"), Start("SpeedFact"), FirstButton("JumpButtons"), Start("JumpNote")];
            return (readings, elements.Single(e => e.Name == "ControlsCard").Bounds.Left);
        });

        Assert.Single(starts.Distinct());
        Assert.True(starts[0] > cardLeft, $"the rows start at {starts[0]}, which is not inside the card at {cardLeft}");
    }

    /// <summary>
    /// A command that fails while a session runs is explained at the size of the prose beside it, in the
    /// error ink.
    /// </summary>
    /// <remarks>
    /// 🔴 THIS GUARD EXISTS BECAUSE THE FAULT WAS MADE. The line took PartFieldMessage, a caption in the error
    /// colour, and set a sentence of more than a hundred characters at 12 px - the two reductions at once
    /// that PartNote was made to undo. It is compared with the note under Stop rather than with a number,
    /// so the rule is "as large as the prose beside it" and survives a change to the type scale.
    ///
    /// Reversal probe: give InFlightError the PartFieldMessage style again in SessionPhaseView.xaml and this
    /// reddens on the size.
    /// </remarks>
    [Fact]
    public void A_command_that_fails_mid_session_is_explained_at_the_size_of_the_prose_beside_it()
    {
        var (error, note) = WpfTestHost.InvokeSettled(() =>
        {
            var view = new SessionPhaseView { DataContext = SessionStates.InFlightError() };
            LayoutProbe.Settle(view);
            var elements = LayoutProbe.Walk(view);

            return (elements.Single(e => e.Name == "InFlightError"), elements.Single(e => e.Name == "StopNote"));
        });

        Assert.True(error.IsVisible && note.IsVisible, "the fixture no longer shows both lines, so nothing was compared");
        Assert.Equal(note.FontSize, error.FontSize);
        Assert.NotEqual(note.Foreground, error.Foreground);
    }

    /// <summary>
    /// What the speed buttons do not reach stands right under them, whole, and only in a session where it is
    /// true (ADR-36). Reversal probe: take the Visibility binding off TimersNote and the second session shows it.
    /// </summary>
    [Fact]
    public void The_note_about_timers_stands_under_the_speed_only_when_they_keep_their_pace()
    {
        var (with, without) = WpfTestHost.InvokeSettled(() => (Speed(true), Speed(false)));

        Assert.True(with.Note.IsVisible && with.Note.Bounds.Height > 0, "the session does not say that timers keep their pace");
        Assert.True(with.Note.Bounds.Top >= with.Speed.Bounds.Bottom, "the note is not under the speed the core reports");
        Assert.False(without.Note.IsVisible, "the note stands in a session whose timers follow the speed");

        static (LaidOutElement Speed, LaidOutElement Note) Speed(bool timersKeepTheirPace)
        {
            var model = timersKeepTheirPace ? SessionStates.RunningWithTimersAtTheirOwnPace() : SessionStates.Running();
            var view = new SessionPhaseView { DataContext = model };
            LayoutProbe.Settle(view);
            var elements = LayoutProbe.Walk(view);
            return (elements.Single(e => e.Name == "SpeedFact"), elements.Single(e => e.Name == "TimersNote"));
        }
    }
}
