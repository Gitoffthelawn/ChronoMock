using System.Windows.Controls;
using ChronoMock.App;
using ChronoMock.App.Views;
using ChronoMock.Protocol;
using static ChronoMock.App.Tests.PhaseViews;

namespace ChronoMock.App.Tests;

/// <summary>
/// What the audit section really shows, on a real arrange pass: every list it promises, its rows on the
/// card, and a sentence in place of a report that never came.
/// </summary>
public class AuditLayoutTests
{
    /// <summary>
    /// A session that ended before any report says so, instead of promising one that will not come.
    /// </summary>
    /// <remarks>
    /// 🔴 THIS GUARD EXISTS BECAUSE THE FAULT WAS MADE. The place for the audit kept saying the clocks would be
    /// listed once the tool had checked, under a session whose application had already vanished.
    ///
    /// Reversal probe: make IsPending in AuditViewModel ignore whether the session is over, which is what the
    /// sentence used to be bound to, and this reddens.
    /// </remarks>
    [Fact]
    public void A_session_that_ended_without_a_report_says_so_instead_of_promising_one()
    {
        var (pendingWhenOver, neverWhenOver, pendingWhenLive) = WpfTestHost.InvokeSettled(() =>
        {
            var gone = new SessionPhaseView { DataContext = PhaseStates.WithTarget(SessionStates.TargetVanished()) };
            LayoutProbe.Settle(gone);
            var over = LayoutProbe.Walk(gone);

            var running = new SessionPhaseView { DataContext = PhaseStates.WithTarget(SessionStates.Running()) };
            LayoutProbe.Settle(running);
            var live = LayoutProbe.Walk(running);

            return (
                over.Single(e => e.Name == "AuditPending").IsVisible,
                over.Single(e => e.Name == "AuditNeverArrived").IsVisible,
                live.Single(e => e.Name == "AuditPending").IsVisible);
        });

        Assert.False(pendingWhenOver, "a session that is over still promises a report");
        Assert.True(neverWhenOver, "a session that ended without a report does not say it will not come");
        Assert.True(pendingWhenLive, "a running session no longer says its report is on the way");
    }

    /// <summary>
    /// A folded audit still states every count that can change what the reader concludes, each read off
    /// its own list.
    /// </summary>
    /// <remarks>
    /// 🔴 THIS GUARD EXISTS BECAUSE THE FAULT WAS MADE. The folded header carried the covered, uncovered and
    /// warning counts and nothing for the channels the session could not watch, so a session with an
    /// unwatched channel said nothing about it until the section was opened (untouchable rule 4).
    ///
    /// The five counts differ on purpose. With two lists of the same length, a chip bound to the wrong
    /// list would show the right number and pass.
    ///
    /// Reversal probes: delete UnobservedChip from AuditSummary in SessionPhaseView.xaml and this reddens on
    /// the chip count. Bind that chip to Uncovered.Count instead and it reddens on the number.
    /// </remarks>
    [Fact]
    public void A_folded_audit_counts_every_list_that_can_change_what_the_reader_concludes()
    {
        var chips = WpfTestHost.InvokeSettled(() =>
        {
            var model = SessionStates.Running();
            model.Apply(new CoverageEvent
            {
                V = ProtocolJson.ProtocolVersion,
                Pid = 4242,
                Covered =
                [
                    new CoveredChannel { Channel = "GetSystemTimeAsFileTime", Calls = 10 },
                    new CoveredChannel { Channel = "GetLocalTime", Calls = 20 },
                    new CoveredChannel { Channel = "GetTickCount64", Calls = 30 },
                ],
                Uncovered = ["QueryPerformanceCounter"],
                Unobserved = ["NtQuerySystemTime", "timeGetTime"],
                WarningKeys =
                [
                    "wait.timeout_collapsed",
                    "coverage.channel_installed_late",
                    "coverage.pid_registry_full",
                    "source.network_at_start",
                ],
            });
            // The fifth count: processes the hook never got into, on the family verdict - which also raises
            // a warning of its own, so the warnings go to five and the processes to six. That verdict opens
            // the section by itself, so the reader who folds it is the one this guard stands for.
            PhaseStates.WithUncoveredProcesses(model, total: 6);

            var view = new SessionPhaseView { DataContext = model };
            LayoutProbe.Settle(view);
            ((Expander)LayoutProbe.FindNamed(view, "AuditSection")!).IsExpanded = false;
            LayoutProbe.Settle(view);
            var elements = LayoutProbe.Walk(view);

            return elements
                .Where(e => e.IsVisible && e.Name.EndsWith("Chip", StringComparison.Ordinal))
                .ToDictionary(
                    chip => chip.Name,
                    chip => elements.Single(e => e.Kind == nameof(TextBlock) && chip.Bounds.Contains(e.Bounds)).Text);
        });

        Assert.Equal(AuditChips, chips.Count);
        Assert.EndsWith(" 3", chips["CoveredChip"], StringComparison.Ordinal);
        Assert.EndsWith(" 1", chips["UncoveredChip"], StringComparison.Ordinal);
        Assert.EndsWith(" 2", chips["UnobservedChip"], StringComparison.Ordinal);
        Assert.EndsWith(" 5", chips["WarningsChip"], StringComparison.Ordinal);
        Assert.EndsWith(" 6", chips["ProcessesChip"], StringComparison.Ordinal);
    }

    /// <summary>Covered, uncovered, could not be watched, warnings, processes on the real clock. A literal,
    /// so a walk that found no chips cannot pass by never reaching the number checks.</summary>
    private const int AuditChips = 5;

    /// <summary>
    /// A session whose family spawned processes the hook never got into names them under the audit
    /// table: one row per executable and role, the true total in the heading, and the count the report
    /// could not name said in words.
    /// </summary>
    /// <remarks>
    /// 🔴 THIS GUARD EXISTS BECAUSE THE FAULT WAS MADE. The verdict's reason said "the ones this application
    /// started without it ran on the real clock", the warning said "this application started processes that
    /// never got the fake clock", and the screen never said which - the model dropped the list the family
    /// verdict carried (untouchable rule 4, and the CLI report had named them all along).
    ///
    /// The fixture is the shape two applications with an embedded web engine produced: one runtime in
    /// four roles, a second with a renderer, two children gone before they could be named, a total above
    /// the list. The numbers differ from each other on purpose, so a heading bound to the row count (8) or
    /// the list length (8) instead of the total (11) reddens on the number.
    ///
    /// Reversal probes: delete ProcessBlock from AuditSectionView.xaml and this reddens on visibility. Bind
    /// ProcessHeading to UncoveredChildren.Count and it reddens on "(11)". Drop the DataTrigger on IsUnnamed
    /// from ProcessRowTemplate and it reddens on the unnamed sentence.
    /// </remarks>
    [Fact]
    public void A_session_that_spawned_processes_without_the_hook_names_them_under_the_audit_table()
    {
        var (block, heading, rows, more) = WpfTestHost.InvokeSettled(() =>
        {
            var view = ResultView(PhaseStates.ResultPartialWithUncoveredProcesses());
            LayoutProbe.Settle(view);
            var elements = LayoutProbe.Walk(view);
            var table = elements.Single(e => e.Name == "ProcessTable");
            var cells = elements
                .Where(e => e.Kind == nameof(TextBlock) && e.IsVisible && table.Bounds.Contains(e.Bounds))
                .Select(e => e.Text)
                .ToList();
            return (
                elements.Single(e => e.Name == "ProcessBlock").IsVisible,
                elements.Single(e => e.Name == "ProcessHeading").Text,
                cells,
                elements.Single(e => e.Name == "ProcessesMore"));
        });

        Assert.True(block, "the processes the hook never got into are not on the result screen");
        Assert.EndsWith("(11)", heading, StringComparison.Ordinal);
        Assert.Equal(4, rows.Count(t => t == "msedgewebview2.exe"));
        Assert.Equal(1, rows.Count(t => t == "QtWebEngineProcess.exe"));
        Assert.Equal(2, rows.Count(t => t == "renderer"));
        Assert.Equal(1, rows.Count(t => t == TranslationKeyConverter.Resolve("audit.process_unnamed")));
        Assert.True(more.IsVisible, "the count the report could not name is not said under the table");
        Assert.Contains(" 3 ", more.Text, StringComparison.Ordinal);
    }

    /// <summary>
    /// A session that reached the pages inside its application shows those pages' reads as rows of the
    /// audit table, under the parent's rows, on the fake clock - beside the process table that still
    /// names the engine's helper processes on the real clock (docs/09 section 12.11). Measured on the
    /// render: the page rows have to survive the parent's final snapshot, which arrives before them.
    /// </summary>
    /// <remarks>
    /// Reversal probe: fold context rows into the parent's snapshot in AuditViewModel (assign
    /// Covered from the parent event alone) and this reddens on the page row.
    /// </remarks>
    [Fact]
    public void A_session_that_reached_the_pages_inside_the_app_lists_their_reads_under_the_parent()
    {
        var (cells, processBlock) = WpfTestHost.InvokeSettled(() =>
        {
            var view = ResultView(PhaseStates.ResultPartialWithEmbeddedPages());
            LayoutProbe.Settle(view);
            var elements = LayoutProbe.Walk(view);
            var table = elements.Single(e => e.Name == "AuditTable");
            var texts = elements
                .Where(e => e.Kind == nameof(TextBlock) && e.IsVisible && table.Bounds.Contains(e.Bounds))
                .Select(e => e.Text)
                .ToList();
            return (texts, elements.Single(e => e.Name == "ProcessBlock").IsVisible);
        });

        Assert.Contains("page Date.now", cells);
        Assert.Contains("worker Date.now", cells);
        Assert.Contains("GetSystemTimeAsFileTime", cells);
        Assert.True(
            cells.IndexOf("GetSystemTimeAsFileTime") < cells.IndexOf("page Date.now"),
            "the parent's rows lead, the pages' rows follow");
        Assert.True(processBlock, "the engine's helper processes still ran on the real clock and stay in their table");
    }

    /// <summary>
    /// An executable name longer than the name column trims to the column's ceiling, and the count beside
    /// it stays on the card.
    /// </summary>
    /// <remarks>
    /// The table's well does not scroll sideways and the core lets two hundred characters of a name
    /// through, so an uncapped shared column would grow to the name and carry the role and the count off
    /// the card with no ellipsis anywhere. Measured on the render, not read off the attribute: a MaxWidth on
    /// a shared-size column is the kind of property a toolkit can ignore quietly (GUI rule 10).
    ///
    /// The first build of the fix put the ceiling on the shared-size COLUMN, and this guard read the name
    /// cell at 1 346 px under a 268 px ceiling: WPF ignores MaxWidth there. The ceiling lives on the cell.
    ///
    /// Reversal probe: drop MaxWidth from the name cell in ProcessRowTemplate and this reddens on the name
    /// cell's width, and again on the count cell's right edge.
    /// </remarks>
    [Fact]
    public void A_process_name_longer_than_its_column_trims_and_keeps_the_count_on_the_card()
    {
        var (ceiling, nameWidth, countRight, tableRight) = WpfTestHost.InvokeSettled(() =>
        {
            // A finished session given the verdict again, now naming one process with a two-hundred
            // character name - the longest the core lets through.
            var model = PhaseStates.WithUncoveredProcesses(PhaseStates.ResultPartial(), total: 1, image: new string('x', 200) + ".exe");
            var view = ResultView(model);
            LayoutProbe.Settle(view);
            var elements = LayoutProbe.Walk(view);
            var table = elements.Single(e => e.Name == "ProcessTable");
            // Found by their text and their row, NOT by lying inside the table: a cell that overflowed the
            // table is exactly the failure this guard reads for, and a filter on containment would turn
            // that failure into "no such element".
            var cells = elements
                .Where(e => e.Kind == nameof(TextBlock) && e.IsVisible
                    && e.Bounds.Top >= table.Bounds.Top && e.Bounds.Bottom <= table.Bounds.Bottom)
                .ToList();
            var name = cells.Single(e => e.Text.StartsWith("xxxx", StringComparison.Ordinal));
            var count = cells.Single(e => e.Text == "1");
            return (
                (double)view.FindResource("ProcessImageColumnMaxWidth"),
                name.Bounds.Width,
                count.Bounds.Right,
                table.Bounds.Right);
        });

        Assert.True(nameWidth <= ceiling, $"the name cell is {nameWidth:F0} px wide against a ceiling of {ceiling:F0}");
        Assert.True(countRight <= tableRight + 0.5, $"the count ends at {countRight:F0}, past the table's edge at {tableRight:F0}");
    }

    /// <summary>A session whose family spawned nothing the hook missed shows no process table at all - an
    /// empty table under a heading with a zero would be a question nobody asked.</summary>
    [Fact]
    public void A_session_with_every_process_covered_shows_no_process_table()
    {
        var visible = WpfTestHost.InvokeSettled(() =>
        {
            var view = ResultView(PhaseStates.ResultPartial());
            LayoutProbe.Settle(view);
            return LayoutProbe.Walk(view).Single(e => e.Name == "ProcessBlock").IsVisible;
        });

        Assert.False(visible, "the process table is on screen for a session that had nothing to put in it");
    }

    /// <summary>
    /// The renderer row of an engine the session reached reads as partial, not as a failure, and says why.
    /// </summary>
    /// <remarks>
    /// 🔴 THIS GUARD EXISTS BECAUSE THE SCREEN CONTRADICTED ITS OWN VERDICT. A renderer row has been
    /// painted in the failure ink since the process table shipped, on the reasoning that a renderer is
    /// the process web pages run in, so an uncovered one means the application's pages read the real
    /// clock. After the session learned to reach those pages that stopped being true: the pages run on
    /// the session clock and only the renderer's own native reads do not, which is partial - the very
    /// word the family verdict uses for this case, three lines further up the same screen.
    ///
    /// The ink is measured, not read off the markup: a DataTrigger that never fires looks identical to
    /// one that does (GUI rule 10).
    ///
    /// Reversal probe: drop the PagesReached trigger from ProcessRowTemplate and the renderer comes back
    /// in the failure ink while the verdict beside it still says partial.
    /// </remarks>
    [Fact]
    public void A_renderer_whose_pages_were_reached_is_not_painted_as_a_failure()
    {
        var (rendererText, rendererInk, helperInk, fails, partial) = WpfTestHost.InvokeSettled(() =>
        {
            var view = ResultView(PhaseStates.ResultPartialWithEmbeddedPages());
            LayoutProbe.Settle(view);
            var cells = LayoutProbe.Walk(view)
                .Where(e => e.Kind == nameof(TextBlock) && e.IsVisible)
                .ToList();
            var renderer = cells.Single(e => e.Text.StartsWith("renderer", StringComparison.Ordinal));
            return (
                renderer.Text,
                renderer.Foreground,
                cells.Single(e => e.Text == "gpu-process").Foreground,
                ((System.Windows.Media.SolidColorBrush)view.FindResource("BrushStatusFails")).Color,
                ((System.Windows.Media.SolidColorBrush)view.FindResource("BrushStatusPartial")).Color);
        });

        Assert.Equal(partial, rendererInk);
        Assert.NotEqual(fails, rendererInk);
        // The helpers of the same engine share its parent pid and were NOT marked - they host no pages.
        Assert.NotEqual(partial, helperInk);
        // The SENTENCE, not just the colour. The cell is found by "renderer", so a note converter that
        // returned nothing would leave this guard passing on the ink alone - the row would have changed
        // colour without ever saying why, which is the half of the fix a reader actually reads.
        Assert.Equal(
            "renderer" + TranslationKeyConverter.Resolve("audit.role_pages_reached"),
            rendererText);
    }

    /// <summary>
    /// The other side of the guard above (R5, P15): an engine reached with none of its pages put on the
    /// session clock leaves its renderer what it is - a process whose pages read the real clock, in the
    /// failure ink and without the sentence. Reaching the engine used to be enough for the row to say its
    /// pages were reached. Measured on the render, like the guard above.
    /// </summary>
    [Fact]
    public void A_renderer_under_an_engine_whose_pages_were_not_put_on_the_clock_stays_a_failure()
    {
        var (rendererText, rendererInk, fails) = WpfTestHost.InvokeSettled(() =>
        {
            var view = ResultView(PhaseStates.ResultPartialWithEngineButNoPages());
            LayoutProbe.Settle(view);
            var renderer = LayoutProbe.Walk(view)
                .Where(e => e.Kind == nameof(TextBlock) && e.IsVisible)
                .Single(e => e.Text.StartsWith("renderer", StringComparison.Ordinal));
            return (
                renderer.Text,
                renderer.Foreground,
                ((System.Windows.Media.SolidColorBrush)view.FindResource("BrushStatusFails")).Color);
        });

        Assert.Equal("renderer", rendererText);
        Assert.Equal(fails, rendererInk);
    }

    /// <summary>
    /// A session that reached a web engine inside the application names it and the port it was reached on,
    /// under the process table and above the warnings.
    /// </summary>
    /// <remarks>
    /// 🔴 THIS GUARD EXISTS BECAUSE THE SCREEN WAS SILENT ABOUT BOTH. The wire has carried
    /// <c>session_verdict.engines</c> since slice C and the CLI report printed "on port N (pid M)" from it,
    /// while the GUI showed the warning that a debugging port stands open to other programs for as long as
    /// the engine runs - and no way to learn which port that was. A warning whose subject cannot be
    /// identified is one nobody can act on.
    ///
    /// The order is part of the claim: the engines sit between the processes that stayed on the real clock
    /// and the warnings, the way the CLI report lays them out, because the warning about the port comes
    /// after the list that names it.
    ///
    /// Reversal probes: delete EngineBlock from AuditSectionView.xaml and this reddens on visibility. Drop
    /// the port cell from EngineRowTemplate and it reddens on the port. Move the block above ProcessBlock
    /// and it reddens on the order.
    /// </remarks>
    [Fact]
    public void A_session_that_reached_a_web_engine_names_it_and_its_port_under_the_process_table()
    {
        var (block, cells, engineTop, processTop, warningsTop) = WpfTestHost.InvokeSettled(() =>
        {
            var view = ResultView(PhaseStates.ResultPartialWithEmbeddedPages());
            LayoutProbe.Settle(view);
            var elements = LayoutProbe.Walk(view);
            var table = elements.Single(e => e.Name == "EngineTable");
            var texts = elements
                .Where(e => e.Kind == nameof(TextBlock) && e.IsVisible && table.Bounds.Contains(e.Bounds))
                .Select(e => e.Text)
                .ToList();
            return (
                elements.Single(e => e.Name == "EngineBlock").IsVisible,
                texts,
                table.Bounds.Top,
                elements.Single(e => e.Name == "ProcessTable").Bounds.Top,
                elements.Single(e => e.Name == "AuditWarnings").Bounds.Top);
        });

        Assert.True(block, "the engine the session reached is not on the result screen");
        Assert.Contains("Engine/153.0", cells);
        Assert.Contains("61868", cells);
        Assert.True(processTop < engineTop, "the engines are not under the processes that stayed on the real clock");
        Assert.True(engineTop < warningsTop, "the warning about the open port comes before the list that names it");
    }

    /// <summary>
    /// An engine name longer than its column trims and leaves the port where the reader can read it.
    /// </summary>
    /// <remarks>
    /// The name comes out of the engine's own version endpoint, so its length is not ours to promise, and
    /// the well does not scroll sideways. Reversal probe: drop MaxWidth from the name cell in
    /// EngineRowTemplate and this reddens on the cell's width, and again on the port's right edge.
    ///
    /// 🔴 The ceiling has to be on the CELL. WPF ignores MaxWidth on a ColumnDefinition in a SharedSizeGroup
    /// - measured on the process table, 1 346 px of cell under a 268 px column ceiling.
    /// </remarks>
    [Fact]
    public void An_engine_name_longer_than_its_column_trims_and_keeps_the_port_on_the_card()
    {
        var (ceiling, nameWidth, portRight, tableRight) = WpfTestHost.InvokeSettled(() =>
        {
            var model = PhaseStates.WithEngine(PhaseStates.ResultPartial(), new string('y', 200) + "/1.0");
            var view = ResultView(model);
            LayoutProbe.Settle(view);
            var elements = LayoutProbe.Walk(view);
            var table = elements.Single(e => e.Name == "EngineTable");
            // Found by their row rather than by lying inside the table: a cell that overflowed the table is
            // the failure this guard reads for, and a containment filter would report it as "no such cell".
            var cells = elements
                .Where(e => e.Kind == nameof(TextBlock) && e.IsVisible
                    && e.Bounds.Top >= table.Bounds.Top && e.Bounds.Bottom <= table.Bounds.Bottom)
                .ToList();
            var name = cells.Single(e => e.Text.StartsWith("yyyy", StringComparison.Ordinal));
            var port = cells.Single(e => e.Text == "61868");
            return (
                (double)view.FindResource("EngineNameColumnMaxWidth"),
                name.Bounds.Width,
                port.Bounds.Right,
                table.Bounds.Right);
        });

        Assert.True(nameWidth <= ceiling, $"the name cell is {nameWidth:F0} px wide against a ceiling of {ceiling:F0}");
        Assert.True(portRight <= tableRight + 0.5, $"the port ends at {portRight:F0}, past the table's edge at {tableRight:F0}");
    }

    /// <summary>A session that reached no web engine shows no engine table - an empty table would be an
    /// answer to a question nobody asked, and worse, would read as "an engine was found and named nothing".</summary>
    [Fact]
    public void A_session_that_reached_no_web_engine_shows_no_engine_table()
    {
        var visible = WpfTestHost.InvokeSettled(() =>
        {
            var view = ResultView(PhaseStates.ResultPartial());
            LayoutProbe.Settle(view);
            return LayoutProbe.Walk(view).Single(e => e.Name == "EngineBlock").IsVisible;
        });

        Assert.False(visible, "the engine table is on screen for a session that reached no engine");
    }
}
