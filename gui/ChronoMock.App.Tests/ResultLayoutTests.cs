using System.Windows.Controls;
using ChronoMock.App;
using ChronoMock.App.Views;
using static ChronoMock.App.Tests.PhaseViews;

namespace ChronoMock.App.Tests;

/// <summary>
/// The order the result screen says things in, on a real arrange pass - a line that explains another stands
/// under it, not merely somewhere on the screen.
/// </summary>
public class ResultLayoutTests
{
    /// <summary>
    /// The copies a single-instance application most likely passed its work to stand on the result, under the
    /// line that says the application closed and above the actions on the answer (ADR-4, 2026-11-11), with the
    /// copy's row inside the list - measured on the arrange pass, as for the programs a session went on for.
    /// They are why the verdict is not Works, and folded in the audit alone they would be found by nobody.
    /// </summary>
    [Fact]
    public void The_copies_outside_the_session_stand_under_the_exit_code()
    {
        var (exit, list, copy, rowInside) = WpfTestHost.InvokeSettled(() =>
        {
            var view = new ResultPhaseView { DataContext = PhaseStates.ResultPartialHandedToCopy() };
            LayoutProbe.Settle(view);
            var elements = LayoutProbe.Walk(view);
            var copies = elements.Single(e => e.Name == "CopiesOutsideList");
            var row = elements.Any(e => e.IsVisible
                && e.Text == "app.exe (pid 4600)"
                && e.Bounds.Top >= copies.Bounds.Top
                && e.Bounds.Bottom <= copies.Bounds.Bottom);
            return (elements.Single(e => e.Name == "ExitCode"), copies, elements.Single(e => e.Name == "CopyRow"), row);
        });

        Assert.True(exit.IsVisible, "the exit code line the list explains is not on the result");
        Assert.True(list.IsVisible, "the copies outside the session are not on the result");
        Assert.True(exit.Bounds.Bottom <= list.Bounds.Top, $"the list starts at {list.Bounds.Top:F0}, above the exit code's end at {exit.Bounds.Bottom:F0}");
        Assert.True(list.Bounds.Bottom <= copy.Bounds.Top, $"the list ends at {list.Bounds.Bottom:F0}, below the copy row's top at {copy.Bounds.Top:F0}");
        Assert.True(rowInside, "the list is on the result without the copy it names");
    }

    /// <summary>
    /// A copy whose program file has a name longer than the result is wide keeps its pid in view: the pid
    /// closes the row, and it is the one part of it the tester needs to find the process and close it. The
    /// row may take a second line, never an ellipsis - measured on the arrange pass, with the trimming rule
    /// every screen sweep uses and the row's own bounds against the list's.
    /// </summary>
    [Fact]
    public void A_long_program_name_does_not_hide_the_pid_of_its_copy()
    {
        var image = string.Concat(Enumerable.Repeat("a-program-with-a-long-file-name-", 8)) + "app.exe";
        var (list, row, trimmed) = WpfTestHost.InvokeSettled(() =>
        {
            var view = new ResultPhaseView { DataContext = PhaseStates.ResultPartialHandedToCopy(image) };
            LayoutProbe.Settle(view);
            var elements = LayoutProbe.Walk(view);
            var copies = elements.Single(e => e.Name == "CopiesOutsideList");
            var inside = elements
                .Where(e => e.Bounds.Top >= copies.Bounds.Top && e.Bounds.Bottom <= copies.Bounds.Bottom + 1)
                .ToList();
            return (copies, inside.SingleOrDefault(e => e.Text == $"{image} (pid 4600)"), LayoutRules.TrimmedAway(inside));
        });

        Assert.True(row is { IsVisible: true }, "the copy's row is not inside the list");
        Assert.True(trimmed.Count == 0, "a row of the copies lost its end:\n" + string.Join("\n", trimmed));
        Assert.True(
            row.Bounds.Right <= list.Bounds.Right + 1,
            $"the row runs to {row.Bounds.Right:F0}, past the list's edge at {list.Bounds.Right:F0}");
    }

    /// <summary>
    /// The programs a session went on for stand on the result, under the line that says the application closed
    /// and above the actions on the answer (R4-N53) - measured on the arrange pass, not read off the markup.
    /// </summary>
    /// <remarks>
    /// "The application exited on its own with exit code 0" on its own reads as the end of the session, and for
    /// a launcher it was not: the session went on for the program it started. The sentence that said so was a
    /// warning in the folded audit. The row is looked for by its text inside the list's bounds, because a list
    /// that is visible and empty would pass a check on the list alone.
    /// </remarks>
    [Fact]
    public void The_programs_the_session_went_on_for_stand_under_the_exit_code()
    {
        var (exit, list, copy, rowInside) = WpfTestHost.InvokeSettled(() =>
        {
            var view = new ResultPhaseView { DataContext = PhaseStates.ResultWorksAfterHandOff() };
            LayoutProbe.Settle(view);
            var elements = LayoutProbe.Walk(view);
            var followed = elements.Single(e => e.Name == "FollowedList");
            var row = elements.Any(e => e.IsVisible
                && e.Text == "app.exe (pid 5150)"
                && e.Bounds.Top >= followed.Bounds.Top
                && e.Bounds.Bottom <= followed.Bounds.Bottom);
            return (elements.Single(e => e.Name == "ExitCode"), followed, elements.Single(e => e.Name == "CopyRow"), row);
        });

        Assert.True(exit.IsVisible, "the exit code line the list explains is not on the result");
        Assert.True(list.IsVisible, "the programs the session went on for are not on the result");
        Assert.True(exit.Bounds.Bottom <= list.Bounds.Top, $"the list starts at {list.Bounds.Top:F0}, above the exit code's end at {exit.Bounds.Bottom:F0}");
        Assert.True(list.Bounds.Bottom <= copy.Bounds.Top, $"the list ends at {list.Bounds.Bottom:F0}, below the copy row's top at {copy.Bounds.Top:F0}");
        Assert.True(rowInside, "the list is on the result without the program it names");
    }

    /// <summary>
    /// What a refusal could not end stands on the result, under the status that says the application was ended
    /// and above the actions on the answer (R4-S5) - and a refusal that ended everything shows no list at all.
    /// Measured on the arrange pass, with the row looked for inside the list's bounds, as for the programs a
    /// session went on for.
    /// </summary>
    [Fact]
    public void What_a_refusal_could_not_end_stands_under_the_refused_status()
    {
        var (status, list, copy, rowInside, emptyShown) = WpfTestHost.InvokeSettled(() =>
        {
            var view = new ResultPhaseView { DataContext = PhaseStates.ResultRefusedLeftRunning() };
            LayoutProbe.Settle(view);
            var elements = LayoutProbe.Walk(view);
            var left = elements.Single(e => e.Name == "LeftRunningList");
            var row = elements.Any(e => e.IsVisible
                && e.Text == "helper.exe (pid 5150)"
                && e.Bounds.Top >= left.Bounds.Top
                && e.Bounds.Bottom <= left.Bounds.Bottom);
            var ended = new ResultPhaseView { DataContext = PhaseStates.ResultRefused() };
            LayoutProbe.Settle(ended);
            var endedElements = LayoutProbe.Walk(ended);
            var none = endedElements.Single(e => e.Name == "LeftRunningList").IsVisible
                || endedElements.Single(e => e.Name == "RefusalIncompleteNote").IsVisible;
            return (elements.Single(e => e.Name == "ResultStatus"), left, elements.Single(e => e.Name == "CopyRow"), row, none);
        });

        Assert.True(status.IsVisible, "the refused status the list follows from is not on the result");
        Assert.True(list.IsVisible, "what the refusal could not end is not on the result");
        Assert.True(status.Bounds.Bottom <= list.Bounds.Top, $"the list starts at {list.Bounds.Top:F0}, above the status's end at {status.Bounds.Bottom:F0}");
        Assert.True(list.Bounds.Bottom <= copy.Bounds.Top, $"the list ends at {list.Bounds.Bottom:F0}, below the copy row's top at {copy.Bounds.Top:F0}");
        Assert.True(rowInside, "the list is on the result without the process it names");
        Assert.False(emptyShown, "a refusal that ended everything shows an empty list or a caveat");
    }

    /// <summary>
    /// A refusal that could not look for all of the application says so between the status and the list, so the
    /// status is never read alone as a claim that everything was ended (R4-S5). Measured on the arrange pass.
    /// </summary>
    [Fact]
    public void An_incomplete_search_is_said_between_the_refused_status_and_the_list()
    {
        var (status, note, list) = WpfTestHost.InvokeSettled(() =>
        {
            var view = new ResultPhaseView { DataContext = PhaseStates.ResultRefusedIncomplete() };
            LayoutProbe.Settle(view);
            var elements = LayoutProbe.Walk(view);
            return (
                elements.Single(e => e.Name == "ResultStatus"),
                elements.Single(e => e.Name == "RefusalIncompleteNote"),
                elements.Single(e => e.Name == "LeftRunningList"));
        });

        Assert.True(note.IsVisible, "the incomplete search is not on the result");
        Assert.False(string.IsNullOrEmpty(note.Text), "the caveat is on the result without its words");
        Assert.True(status.Bounds.Bottom <= note.Bounds.Top, $"the caveat starts at {note.Bounds.Top:F0}, above the status's end at {status.Bounds.Bottom:F0}");
        Assert.True(note.Bounds.Bottom <= list.Bounds.Top, $"the caveat ends at {note.Bounds.Bottom:F0}, below the list's top at {list.Bounds.Top:F0}");
    }

    /// <summary>
    /// The caveats under a works headline (R5-D3), measured on the render: both sentences visible on the
    /// result card, under the reason and above the status line, in the order the session raised them - and
    /// neither on a clean works. The audit lists the same sentences, folded, so a visible one here can only
    /// be the card's.
    /// </summary>
    [Fact]
    public void A_works_that_proves_nothing_about_time_shows_both_caveats_under_its_reason()
    {
        var (caveats, reasonBottom, statusTop, onCleanWorks) = WpfTestHost.InvokeSettled(() =>
        {
            var expected = new[] { "coverage.session_clock_never_read", "runtime.go_wall_clock_unreachable" }
                .Select(TranslationKeyConverter.Resolve)
                .ToList();

            var view = ResultView(PhaseStates.ResultWorksButNotEvidence());
            LayoutProbe.Settle(view);
            var shown = LayoutProbe.Walk(view).Where(e => e.Kind == nameof(TextBlock) && e.IsVisible).ToList();

            var clean = ResultView(PhaseStates.ResultWorks());
            LayoutProbe.Settle(clean);
            return (
                expected.Select(text => shown.Single(e => e.Text == text).Bounds).ToList(),
                shown.Single(e => e.Name == "ResultReason").Bounds.Bottom,
                shown.Single(e => e.Name == "ResultStatus").Bounds.Top,
                LayoutProbe.Walk(clean).Count(e => e.Kind == nameof(TextBlock) && e.IsVisible && expected.Contains(e.Text)));
        });

        Assert.Equal(2, caveats.Count);
        Assert.All(caveats, bounds => Assert.InRange(bounds.Top, reasonBottom, statusTop));
        Assert.True(caveats[0].Top < caveats[1].Top, "the caveats keep the order the session raised them in");
        Assert.Equal(0, onCleanWorks);
    }
}
