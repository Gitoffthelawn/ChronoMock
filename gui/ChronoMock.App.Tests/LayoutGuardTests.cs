using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using ChronoMock.App;
using ChronoMock.App.Views;
using static ChronoMock.App.Tests.PhaseViews;

namespace ChronoMock.App.Tests;

/// <summary>
/// Holds both screens to the layout facts that are wrong under any taste, on a real arrange pass.
/// </summary>
/// <remarks>
/// Everything else the suite knows about the interface is a DECLARATION - that a margin comes from the
/// closed scale, that a brush comes from the palette, that a binding is spelled right. None of that is a
/// result. This is the first guard that reads where things actually ended up.
///
/// Each rule carries a probe that builds a deliberately broken tree and watches the rule fire. Without
/// them a rule that reports nothing is indistinguishable from a rule that cannot report.
/// </remarks>
public class LayoutGuardTests
{
    /// <summary>
    /// Floors, as LITERALS rather than counts taken from the same walk. A guard that measures its own
    /// input agrees with itself perfectly over an empty tree.
    ///
    /// Set well under what the screens measure today (557 and 281) on purpose: this catches the failure
    /// that matters, which is a walk coming back with nothing because the layout pass did not happen. A
    /// floor pinned to today's exact shape would go red on every honest redesign and teach the reader to
    /// raise it without looking.
    /// </summary>
    private const int PanelElementsAtLeast = 200;

    /// <summary>See <see cref="PanelElementsAtLeast"/>.</summary>
    private const int CalculatorElementsAtLeast = 100;

    [Fact]
    public void The_substitution_panel_places_every_visible_element_somewhere_reachable()
    {
        var found = WpfTestHost.InvokeSettled(() => Inspect((FrameworkElement)new MainWindow().Content));

        Assert.True(
            found.Elements.Count >= PanelElementsAtLeast,
            $"the walk found only {found.Elements.Count} elements, so the layout pass did not happen and "
                + "every rule below was about to pass over nothing");
        Assert.Empty(found.Complaints);
    }

    [Fact]
    public void The_calculator_places_every_visible_element_somewhere_reachable()
    {
        var found = WpfTestHost.InvokeSettled(() => Inspect(new CalculatorView()));

        Assert.True(
            found.Elements.Count >= CalculatorElementsAtLeast,
            $"the walk found only {found.Elements.Count} elements, so the layout pass did not happen and "
                + "every rule below was about to pass over nothing");
        Assert.Empty(found.Complaints);
    }

    [Fact]
    public void The_off_surface_rule_fires_on_content_placed_off_the_surface()
    {
        var complaints = WpfTestHost.InvokeSettled(() =>
        {
            var canvas = new Canvas();
            var stray = new TextBlock { Text = "off the edge", Width = 80, Height = 20 };
            Canvas.SetLeft(stray, 2000);
            canvas.Children.Add(stray);
            LayoutProbe.Settle(canvas, 200, 200);
            return LayoutRules.OutsideTheSurface(LayoutProbe.Walk(canvas), new Size(200, 200));
        });

        Assert.NotEmpty(complaints);
    }

    [Fact]
    public void The_off_surface_rule_stays_quiet_when_an_ancestor_scrolls_to_it()
    {
        // The exemption that keeps the rule usable, asserted rather than trusted: the same stray content
        // inside a scroll viewer is content below the fold, and the panel has 27 such elements.
        var complaints = WpfTestHost.InvokeSettled(() =>
        {
            var tall = new StackPanel();
            tall.Children.Add(new TextBlock { Text = "below the fold", Width = 80, Height = 900 });
            var viewer = new ScrollViewer { Content = tall };
            LayoutProbe.Settle(viewer, 200, 200);
            return LayoutRules.OutsideTheSurface(LayoutProbe.Walk(viewer), new Size(200, 200));
        });

        Assert.Empty(complaints);
    }

    [Fact]
    public void The_arranged_to_nothing_rule_fires_on_visible_text_squeezed_to_zero()
    {
        var (complaints, dump) = WpfTestHost.InvokeSettled(() =>
        {
            // 🔴 What this probe had to be told by measurement, twice. Neither Width = 0 nor
            // MaxWidth = 0 on the TextBlock produces the condition: WPF arranged it 91 wide in both
            // cases, and a zero-width PARENT did not shrink it either - the text simply overflowed the
            // container and went on painting. So the reach of this rule is narrower than it first
            // looks, and saying so is the point: it catches an element whose TRANSFORM takes it to
            // nothing, not one squeezed by its container.
            var grid = new Grid();
            grid.Children.Add(new TextBlock
            {
                Text = "invisible words",
                LayoutTransform = new ScaleTransform(0, 1),
            });
            LayoutProbe.Settle(grid, 200, 200);
            var walk = LayoutProbe.Walk(grid);
            return (LayoutRules.ArrangedToNothing(walk), LayoutReport.Describe(walk));
        });

        Assert.True(complaints.Count > 0, "the rule saw nothing wrong in:\n" + dump);
    }

    [Fact]
    public void The_arranged_to_nothing_rule_stays_quiet_on_text_that_is_merely_collapsed()
    {
        // 217 of the panel's elements are in exactly this state at startup. Without the visibility
        // filter this rule would report a working interface, which is how a guard becomes noise and then
        // gets switched off.
        var complaints = WpfTestHost.InvokeSettled(() =>
        {
            var grid = new Grid();
            grid.Children.Add(new TextBlock { Text = "switched off", Visibility = Visibility.Collapsed });
            LayoutProbe.Settle(grid, 200, 200);
            return LayoutRules.ArrangedToNothing(LayoutProbe.Walk(grid));
        });

        Assert.Empty(complaints);
    }

    [Fact]
    public void The_hard_clip_rule_fires_on_content_pushed_past_a_clipping_ancestor()
    {
        var complaints = WpfTestHost.InvokeSettled(() =>
        {
            var canvas = new Canvas { Width = 100, Height = 100, ClipToBounds = true };
            var stray = new TextBlock { Text = "clipped away", Width = 40, Height = 20 };
            Canvas.SetLeft(stray, 300);
            canvas.Children.Add(stray);
            var host = new Grid { Width = 400, Height = 400 };
            host.Children.Add(canvas);
            LayoutProbe.Settle(host, 400, 400);
            return LayoutRules.PastAHardClip(LayoutProbe.Walk(host));
        });

        Assert.NotEmpty(complaints);
    }

    [Fact]
    public void Neither_screen_gives_way_at_any_window_size_the_user_can_drag_it_to()
    {
        var report = WpfTestHost.InvokeSettled(() =>
        {
            var complaints = new List<string>();
            foreach (var size in SizeSweep.Sizes)
            {
                complaints.AddRange(SizeSweep.Inspect((FrameworkElement)new MainWindow().Content, size)
                    .Select(c => $"panel at {SizeSweep.Describe(size)}: {c}"));
                complaints.AddRange(SizeSweep.Inspect(new CalculatorView(), size)
                    .Select(c => $"calculator at {SizeSweep.Describe(size)}: {c}"));
            }

            return complaints;
        });

        // The canary: a sweep that stopped sweeping reports nothing, exactly like a clean one.
        Assert.True(SizeSweep.Sizes.Count >= SizesAtLeast, $"only {SizeSweep.Sizes.Count} sizes swept");
        Assert.Empty(report);
    }

    /// <summary>Five today: the window floor, its declared size, two wider, one tall and narrow.</summary>
    private const int SizesAtLeast = 4;

    [Fact]
    public void The_truncation_rule_fires_on_a_label_given_less_room_than_its_words_need()
    {
        var (complaints, dump) = WpfTestHost.InvokeSettled(() =>
        {
            const string Long = "a sentence far longer than sixty pixels of room";
            var host = new StackPanel();

            var byColumn = new Grid();
            byColumn.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(60) });
            byColumn.Children.Add(new TextBlock { Text = Long, TextTrimming = TextTrimming.CharacterEllipsis });
            host.Children.Add(byColumn);

            LayoutProbe.Settle(host, 400, 200);
            var walk = LayoutProbe.Walk(host);
            return (LayoutRules.TrimmedAway(walk), LayoutReport.Describe(walk));
        });

        Assert.True(complaints.Count > 0, "the rule saw nothing trimmed in:\n" + dump);
    }

    [Fact]
    public void The_spill_rule_fires_on_text_wider_than_the_box_it_was_put_in()
    {
        // The exact shape measured while the truncation probe refused to fire: a Grid declared 60 wide
        // came back holding a TextBlock 285 wide. WPF let it overflow rather than squeezing it, which
        // is how text ends up painted over its neighbour. The complaint names the words the block shows:
        // an unnamed TextBlock is found by them, not by where it sits.
        var complaints = WpfTestHost.InvokeSettled(() =>
        {
            var narrow = new Grid { Width = 60 };
            narrow.Children.Add(new TextBlock
            {
                Text = "a sentence far longer than sixty pixels of room",
                TextWrapping = TextWrapping.NoWrap,
            });
            var host = new Grid();
            host.Children.Add(narrow);
            LayoutProbe.Settle(host, 400, 200);
            return LayoutRules.SpillsOutOfItsParent(LayoutProbe.Walk(host));
        });

        Assert.Contains(
            complaints,
            c => c.StartsWith("TextBlock \"a sentence far longer than sixty pixels of room\" at [", StringComparison.Ordinal));
    }

    [Fact]
    public void The_truncation_rule_stays_quiet_on_text_that_is_allowed_to_wrap()
    {
        // Wrapping text is WIDER than its box by design, and reporting it would bury the real findings.
        var complaints = WpfTestHost.InvokeSettled(() =>
        {
            var narrow = new Grid { Width = 60 };
            narrow.Children.Add(new TextBlock
            {
                Text = "a sentence far longer than sixty pixels of room",
                TextWrapping = TextWrapping.Wrap,
            });
            var host = new Grid();
            host.Children.Add(narrow);
            LayoutProbe.Settle(host, 400, 200);
            return LayoutRules.TrimmedAway(LayoutProbe.Walk(host));
        });

        Assert.Empty(complaints);
    }

    [Fact]
    public void Every_gap_we_laid_out_ourselves_comes_from_the_closed_spacing_scale()
    {
        var (offScale, measured) = WpfTestHost.InvokeSettled(() =>
        {
            var gaps = Gaps((FrameworkElement)new MainWindow().Content)
                .Concat(Gaps(new CalculatorView()))
                .ToList();

            return (gaps.Where(g => g.OffScale && g.Ours)
                .Select(g => $"{g.Size}px under {g.Where} between {g.Before} and {g.After}")
                .ToList(), gaps.Count);
        });

        // Measured today: 52 gaps on the panel and 42 on the calculator, none of ours off the scale.
        Assert.True(measured >= GapsAtLeast, $"only {measured} gaps were measured across both screens");
        Assert.Empty(offScale);
    }

    /// <summary>Well under the 94 measured today, because the floor is here to catch a walk that stopped.</summary>
    private const int GapsAtLeast = 40;

    [Fact]
    public void The_spacing_rule_fires_on_a_gap_that_is_not_on_the_scale()
    {
        var gaps = WpfTestHost.InvokeSettled(() =>
        {
            var panel = new StackPanel();
            panel.Children.Add(new Border { Height = 20, Width = 40, Background = Brushes.Gray });
            panel.Children.Add(new Border
            {
                Height = 20,
                Width = 40,
                Margin = new Thickness(0, 7, 0, 0),
                Background = Brushes.Gray,
            });
            LayoutProbe.Settle(panel, 200, 200);
            return SpacingReport.Measure(LayoutProbe.Walk(panel));
        });

        Assert.Contains(gaps, g => g.OffScale && Math.Abs(g.Size - 7) < 0.5);
    }

    [Fact]
    public void The_ownership_split_answers_both_ways()
    {
        // A canary in BOTH directions. A classifier that answers "not ours" to everything would make the
        // gate above pass over every gap on the screen, and look exactly like a clean interface.
        var (ours, theirs) = WpfTestHost.InvokeSettled(() =>
        {
            static IReadOnlyList<SpacingReport.Gap> Two(string name)
            {
                var panel = new StackPanel { Name = name };
                panel.Children.Add(new Border { Height = 20, Width = 40 });
                panel.Children.Add(new Border { Height = 20, Width = 40, Margin = new Thickness(0, 7, 0, 0) });
                LayoutProbe.Settle(panel, 200, 200);
                return SpacingReport.Measure(LayoutProbe.Walk(panel));
            }

            // SubstitutionContainer is declared in MainWindow.xaml. ThisNameIsNowhere is not.
            return (Two("SubstitutionContainer"), Two("ThisNameIsNowhere"));
        });

        Assert.Contains(ours, g => g.Ours);
        Assert.DoesNotContain(theirs, g => g.Ours);
    }

    [Fact]
    public void Every_line_of_text_reaches_its_contrast_floor_on_the_surface_it_is_painted_on()
    {
        var faint = WpfTestHost.InvokeSettled(() =>
            ReadText((FrameworkElement)new MainWindow().Content)
                .Concat(ReadText(new CalculatorView()))
                .Where(r => r.TooFaint)
                .Select(r => $"{r.Label} at {r.FontSize}px reads {r.Ratio} against {r.Paper}, needs {r.Required}")
                .ToList());

        Assert.Empty(faint);
    }

    [Fact]
    public void Every_type_size_in_our_own_text_comes_from_the_declared_scale()
    {
        var off = WpfTestHost.InvokeSettled(() =>
            ReadText((FrameworkElement)new MainWindow().Content)
                .Concat(ReadText(new CalculatorView()))
                .Where(r => r.OffScale)
                .Select(r => $"{r.Label} uses {r.FontSize}px, which is not on the scale")
                .ToList());

        Assert.Empty(off);
    }

    [Fact]
    public void The_contrast_rule_fires_on_text_too_faint_to_read()
    {
        var readings = WpfTestHost.InvokeSettled(() =>
        {
            var grid = new Grid { Background = new SolidColorBrush(Color.FromRgb(0x1B, 0x1B, 0x1F)) };
            grid.Children.Add(new TextBlock
            {
                Text = "barely there",
                FontSize = 14,
                Foreground = new SolidColorBrush(Color.FromRgb(0x2A, 0x2A, 0x2E)),
            });
            LayoutProbe.Settle(grid, 200, 200);
            return ContrastReport.Measure(grid, LayoutProbe.Walk(grid), 200, 200);
        });

        Assert.Contains(readings, r => r.TooFaint);
    }

    /// <summary>
    /// Text in a faded block is read as drawn, not as its brush says.
    /// </summary>
    /// <remarks>
    /// 🔴 THIS WAS A HOLE (R4/17). The ink came from the text's own Foreground, so white text in a block
    /// faded to a quarter read about 16 to 1 while it was drawn near 2 to 1. Found on the first render of
    /// the calculator's result while a newer one is computed, whose report claimed the faded lines at
    /// their full-strength ratio.
    ///
    /// Reversal probe: drop the composite in ContrastReport.Measure (use the brush ink as it was) and this
    /// reddens.
    /// </remarks>
    [Fact]
    public void The_contrast_rule_reads_text_through_the_opacity_it_is_drawn_with()
    {
        var readings = WpfTestHost.InvokeSettled(() =>
        {
            var grid = new Grid { Background = new SolidColorBrush(Color.FromRgb(0x1B, 0x1B, 0x1F)) };
            var faded = new StackPanel { Opacity = 0.25 };
            faded.Children.Add(new TextBlock
            {
                Text = "faded white",
                FontSize = 14,
                Foreground = new SolidColorBrush(Colors.White),
            });
            grid.Children.Add(faded);
            LayoutProbe.Settle(grid, 200, 200);
            return ContrastReport.Measure(grid, LayoutProbe.Walk(grid), 200, 200);
        });

        var line = Assert.Single(readings);
        Assert.True(line.TooFaint, $"read at {line.Ratio} with ink {line.Ink}");
    }

    /// <summary>
    /// A switched-off control is measured as drawn and reported, but not held to the floor.
    /// </summary>
    /// <remarks>
    /// WCAG 2.1 (1.4.3) exempts an inactive control, and the shared templates fade a disabled one on purpose
    /// - so once the reading saw opacity at all, every greyed-out button would have reddened the gate.
    /// </remarks>
    [Fact]
    public void The_contrast_rule_reports_a_switched_off_control_without_failing_it()
    {
        var readings = WpfTestHost.InvokeSettled(() =>
        {
            var grid = new Grid { Background = new SolidColorBrush(Color.FromRgb(0x1B, 0x1B, 0x1F)) };
            grid.Children.Add(new TextBlock
            {
                Text = "switched off",
                FontSize = 14,
                Foreground = new SolidColorBrush(Color.FromRgb(0x2A, 0x2A, 0x2E)),
                IsEnabled = false,
            });
            LayoutProbe.Settle(grid, 200, 200);
            return ContrastReport.Measure(grid, LayoutProbe.Walk(grid), 200, 200);
        });

        var line = Assert.Single(readings);
        Assert.True(line.Inactive);
        Assert.True(line.Ratio < line.Required); // measured as it is - just not failed for it
        Assert.False(line.TooFaint);
    }

    [Fact]
    public void The_type_scale_rule_fires_on_a_size_nobody_declared()
    {
        var readings = WpfTestHost.InvokeSettled(() =>
        {
            var grid = new Grid { Background = new SolidColorBrush(Color.FromRgb(0x1B, 0x1B, 0x1F)) };
            grid.Children.Add(new TextBlock
            {
                Text = "thirteen",
                FontSize = 13,
                Foreground = new SolidColorBrush(Colors.White),
            });
            LayoutProbe.Settle(grid, 200, 200);
            return ContrastReport.Measure(grid, LayoutProbe.Walk(grid), 200, 200);
        });

        Assert.Contains(readings, r => r.OffScale);
    }

    /// <summary>
    /// Text painted in its own surface's colour is too faint, not unknown.
    /// </summary>
    /// <remarks>
    /// 🔴 THIS WAS A HOLE. A line whose ink sat within 32 of the sampled surface was reported as having no
    /// readable background, so invisible text - the worst contrast there is - never reddened. Found when a
    /// probe painted the notes of both rebuilt phases in the card's colour and every guard stayed green.
    ///
    /// Reversal probe: make PaperBehind return null whenever its most common colour sits within
    /// InkConfusionDistance of the ink, which is what the rule used to do, and this reddens.
    /// </remarks>
    [Fact]
    public void The_contrast_rule_fires_on_text_painted_in_its_own_surface_colour()
    {
        var readings = WpfTestHost.InvokeSettled(() =>
        {
            var surface = Color.FromRgb(0x1B, 0x1B, 0x1F);
            var grid = new Grid { Background = new SolidColorBrush(surface) };
            grid.Children.Add(new TextBlock
            {
                Text = "nobody can read this",
                FontSize = 14,
                Foreground = new SolidColorBrush(surface),
            });
            LayoutProbe.Settle(grid, 200, 200);
            return ContrastReport.Measure(grid, LayoutProbe.Walk(grid), 200, 200);
        });

        Assert.Contains(readings, r => r.TooFaint);
    }

    /// <summary>
    /// A line whose rectangle is mostly ink is read against the surface showing through it, not failed.
    /// </summary>
    /// <remarks>
    /// The case the old exemption existed for. Closing the hole above must not turn every heavy glyph into a
    /// finding, so a box whose most common colour is the ink looks for the next colour that is not.
    /// </remarks>
    [Fact]
    public void The_contrast_rule_reads_a_box_of_mostly_ink_against_the_surface_showing_through_it()
    {
        var readings = WpfTestHost.InvokeSettled(() =>
        {
            var grid = new Grid { Background = new SolidColorBrush(Color.FromRgb(0x1B, 0x1B, 0x1F)) };
            grid.Children.Add(new TextBlock
            {
                Text = "███",
                FontSize = 24,
                LineHeight = 24,
                LineStackingStrategy = LineStackingStrategy.BlockLineHeight,
                // A quarter of the box below the glyphs is surface whatever the font draws the blocks with.
                // Without it the blocks filled nearly the whole box, and a box with no surface in it is
                // rightly read as text nobody can see - which is not the case this canary is for.
                Padding = new Thickness(0, 0, 0, 8),
                Foreground = new SolidColorBrush(Colors.White),
                HorizontalAlignment = HorizontalAlignment.Left,
                VerticalAlignment = VerticalAlignment.Top,
            });
            LayoutProbe.Settle(grid, 200, 200);
            return ContrastReport.Measure(grid, LayoutProbe.Walk(grid), 200, 200);
        });

        var block = Assert.Single(readings);
        Assert.True(block.BackgroundKnown, "the box was read as having no surface at all");
        Assert.False(block.TooFaint, $"white on near black read {block.Ratio} against {block.Paper}");
    }

    /// <summary>
    /// What an alignment leaves over in a grid cell is not a gap anybody laid out.
    /// </summary>
    /// <remarks>
    /// 🔴 THIS WAS THE NOISE. The rule measured between the bounds of neighbours, so a shorter label in a
    /// shared column read as its margin plus the difference in width, and a right-aligned summary read as
    /// hundreds of pixels.
    ///
    /// Built the way PartFormRow is: one grid per row, sharing a label column. A single grid of two rows was
    /// the first attempt and measured nothing at all - see the note on SpacingReport.Along - so the gap the
    /// rule must still read is asserted as well as the leftover it must not.
    ///
    /// Reversal probe: make LaidOutGap measure between Bounds instead of between slots and this reddens.
    /// </remarks>
    [Fact]
    public void The_spacing_rule_ignores_what_an_alignment_leaves_over_in_a_grid_cell()
    {
        var gaps = WpfTestHost.InvokeSettled(() =>
        {
            var form = new StackPanel();
            Grid.SetIsSharedSizeScope(form, true);
            form.Children.Add(Row("Speed"));
            form.Children.Add(Row("A much longer label than the first"));

            LayoutProbe.Settle(form, 400, 200);
            return SpacingReport.Measure(LayoutProbe.Walk(form));

            static Grid Row(string label)
            {
                var row = new Grid();
                row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto, SharedSizeGroup = "Label" });
                row.ColumnDefinitions.Add(new ColumnDefinition());
                AddCell(row, new TextBlock
                {
                    Text = label,
                    Margin = new Thickness(0, 0, 16, 0),
                    HorizontalAlignment = HorizontalAlignment.Left,
                    VerticalAlignment = VerticalAlignment.Center,
                }, 0, 0);
                AddCell(row, new Border { Width = 40, Height = 32, HorizontalAlignment = HorizontalAlignment.Left }, 0, 1);
                return row;
            }
        });

        Assert.Contains(gaps, g => !g.Vertical && Math.Abs(g.Size - 16) < 0.5);
        Assert.DoesNotContain(gaps, g => g.OffScale);
    }

    /// <summary>
    /// A fixed track between two peers is a gap somebody laid out, and it is still read.
    /// </summary>
    /// <remarks>
    /// The other side of the rule above: measuring only margins would pass a spacer column of any width, and
    /// the channel between the two clocks is exactly such a column.
    /// </remarks>
    [Fact]
    public void The_spacing_rule_reads_a_fixed_track_between_two_peers()
    {
        var gaps = WpfTestHost.InvokeSettled(() =>
        {
            var grid = new Grid();
            grid.ColumnDefinitions.Add(new ColumnDefinition());
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(7) });
            grid.ColumnDefinitions.Add(new ColumnDefinition());
            AddCell(grid, new Border { Height = 20 }, 0, 0);
            AddCell(grid, new Border { Height = 20 }, 0, 2);
            LayoutProbe.Settle(grid, 200, 100);
            return SpacingReport.Measure(LayoutProbe.Walk(grid));
        });

        Assert.Contains(gaps, g => g.OffScale && Math.Abs(g.Size - 7) < 0.5);
    }

    private static void AddCell(Grid grid, UIElement child, int row, int column)
    {
        Grid.SetRow(child, row);
        Grid.SetColumn(child, column);
        grid.Children.Add(child);
    }

    /// <summary>
    /// Every line of text on a screen, measured against the pixels it was painted on.
    /// </summary>
    /// <remarks>
    /// The floor is a LITERAL for the same reason every other canary here carries one: a screen that
    /// suddenly yields three readings has stopped being measured, and a rule over three readings is
    /// green for a reason that has nothing to do with the interface being right.
    /// </remarks>
    private static IReadOnlyList<SpacingReport.Gap> Gaps(FrameworkElement root, int height = LayoutProbe.WindowHeight)
    {
        LayoutProbe.Settle(root, LayoutProbe.WindowWidth, height);
        return SpacingReport.Measure(LayoutProbe.Walk(root));
    }

    private static IReadOnlyList<ContrastReport.Reading> ReadText(
        FrameworkElement root, int height = LayoutProbe.WindowHeight, int textAtLeast = TextReadingsAtLeast)
    {
        LayoutProbe.Settle(root, LayoutProbe.WindowWidth, height);
        var readings = ContrastReport.Measure(root, LayoutProbe.Walk(root), LayoutProbe.WindowWidth, height);

        Assert.True(
            readings.Count >= textAtLeast,
            $"only {readings.Count} pieces of text were measured, so this screen was not really read");
        return readings;
    }

    /// <summary>Measured today: 49 on the panel and 29 on the calculator. The floor is well under both.</summary>
    private const int TextReadingsAtLeast = 20;

    /// <summary>Measured today: 16 in the sparsest state of the rebuilt phases - a session that did not take
    /// effect, with no controls and no audit left to read - and more than twice that in the others. Its own
    /// floor, because the panel's would call that honest state unread.</summary>
    private const int PhaseTextReadingsAtLeast = 8;

    /// <summary>
    /// Every line of text in the rebuilt phases reaches its contrast floor, in every state the sheet draws.
    /// </summary>
    /// <remarks>
    /// 🔴 THE PHASES WERE NEVER READ. The rule above walks the shipped panel and the calculator, and the
    /// setup and session phases were built, reviewed and accepted without passing through it once.
    ///
    /// Reversal probe: give PartNote the card surface as its ink in Themes/Parts.xaml and this reddens on
    /// the notes, while the rule above stays green because the shipped screens do not load the parts library.
    /// </remarks>
    [Fact]
    public void Every_line_of_text_in_the_phases_reaches_its_contrast_floor_in_every_state()
    {
        var faint = WpfTestHost.InvokeSettled(() =>
        {
            var found = new List<string>();
            foreach (var (name, view) in PhaseStatesOnCanvas())
            {
                var readings = ReadText(view, PhaseCanvasHeight, PhaseTextReadingsAtLeast);
                AssertNothingLeftToScroll(name, view);
                found.AddRange(readings
                    .Where(r => r.TooFaint)
                    .Select(r => $"{name}: {r.Label} \"{r.Text}\" at {r.FontSize}px reads {r.Ratio} against {r.Paper}, needs {r.Required}"));
            }

            return found;
        });

        AssertNoFindings(faint);
    }

    /// <summary>
    /// Every type size in the rebuilt phases comes from the declared scale, in every state the sheet draws.
    /// </summary>
    /// <remarks>
    /// Reversal probe: set PartNote's FontSize to 13 in Themes/Parts.xaml and this reddens on the notes.
    /// </remarks>
    [Fact]
    public void Every_type_size_in_the_phases_comes_from_the_declared_scale_in_every_state()
    {
        var off = WpfTestHost.InvokeSettled(() =>
        {
            var found = new List<string>();
            foreach (var (name, view) in PhaseStatesOnCanvas())
            {
                var readings = ReadText(view, PhaseCanvasHeight, PhaseTextReadingsAtLeast);
                AssertNothingLeftToScroll(name, view);
                found.AddRange(readings
                    .Where(r => r.OffScale)
                    .Select(r => $"{name}: {r.Label} \"{r.Text}\" uses {r.FontSize}px, which is not on the scale"));
            }

            return found;
        });

        AssertNoFindings(off);
    }

    /// <summary>
    /// Fails with every finding written out.
    /// </summary>
    /// <remarks>
    /// 🔴 NOT Assert.Empty, which prints the first five items and an ellipsis. Across ten states the items it
    /// hides are whole states, so its first run here showed the counts of five and said nothing about the
    /// other five.
    /// </remarks>
    private static void AssertNoFindings(IReadOnlyCollection<string> findings)
    {
        if (findings.Count > 0)
        {
            Assert.Fail(string.Join(Environment.NewLine, findings));
        }
    }

    /// <summary>
    /// Every gap laid out in the rebuilt phases comes from the closed spacing scale, in every state the
    /// sheet draws.
    /// </summary>
    /// <remarks>
    /// The floor of OUR gaps is asserted per state, as a literal. Summed across ten states, one state whose
    /// walk found nothing would hide behind the other nine - which is exactly the shape of the combined
    /// floor on the rule above.
    ///
    /// Reversal probe: make SectionBodyGap 0,11,0,0 in Themes/Values.xaml and this reddens on the sections.
    /// </remarks>
    [Fact]
    public void Every_gap_we_laid_out_in_the_phases_comes_from_the_closed_spacing_scale_in_every_state()
    {
        var (offScale, thin) = WpfTestHost.InvokeSettled(() =>
        {
            var off = new List<string>();
            var few = new List<string>();
            foreach (var (name, view) in PhaseStatesOnCanvas())
            {
                var gaps = Gaps(view, PhaseCanvasHeight);
                AssertNothingLeftToScroll(name, view);

                var ours = gaps.Count(g => g.Ours);
                if (ours < OurGapsPerPhaseStateAtLeast)
                {
                    few.Add($"{name}: {ours} of our gaps among {gaps.Count}");
                }

                off.AddRange(gaps
                    .Where(g => g.OffScale && g.Ours)
                    .Select(g => $"{name}: {g.Size}px under {g.Where} between {g.Before} and {g.After}"));
            }

            return (off, few);
        });

        AssertNoFindings([.. thin, .. offScale]);
    }

    /// <summary>Measured today: 10 of our gaps in the smallest state (a result that did not start - one card,
    /// one sentence, one folded section), 11 in the next (a result that did not take effect), 26 in the
    /// smallest session state and 43 in the largest setup state. The floor sits at the sparsest honest state
    /// rather than under half of it: the two result states are that sparse because they have that little to
    /// say, and a floor above them would call an honest screen unread.</summary>
    private const int OurGapsPerPhaseStateAtLeast = 10;

    /// <summary>
    /// The canvas both phases are read on: the window's width, and one step of the 1 024 grid the catalogue
    /// uses for height.
    /// </summary>
    /// <remarks>
    /// 🔴 TALL, BECAUSE A READING NEEDS PIXELS. The contrast rule samples the surface behind each line from
    /// the render, and a line below the canvas has no surface to sample - it is skipped as unknown rather
    /// than failed. At the window's 800 px a phase with a section open keeps much of itself under the fold,
    /// so a guard run at the window's size would read the top of each state and pass over the rest. Every
    /// state asserts that its scroll area has nothing left to scroll, so a state that outgrows this reddens
    /// instead of going unread.
    /// </remarks>
    private const int PhaseCanvasHeight = 2048;

    /// <summary>
    /// A session that is over offers no control the reader cannot use, and a live one still has its controls.
    /// </summary>
    /// <remarks>
    /// 🔴 THIS GUARD EXISTS BECAUSE THE FAULT WAS MADE. An ended session kept the whole control card on screen,
    /// disabled, with a Stop that could stop nothing.
    ///
    /// The running state is asserted as well, because "no disabled control is visible" is also true of a
    /// screen that hides its controls in every state.
    ///
    /// Reversal probe: take the Visibility binding off ControlsCard and StopButton in SessionPhaseView.xaml and
    /// this reddens on both ended states.
    /// </remarks>
    [Fact]
    public void A_session_that_is_over_offers_no_control_it_cannot_use()
    {
        var (dead, live) = WpfTestHost.InvokeSettled(() =>
        {
            var found = new List<string>();
            foreach (var (name, model) in new[]
            {
                ("session ended", SessionStates.Ended()),
                ("session that did not take effect", SessionStates.TargetVanished()),
            })
            {
                var view = new SessionPhaseView { DataContext = PhaseStates.WithTarget(model) };
                LayoutProbe.Settle(view);
                found.AddRange(LayoutProbe.Walk(view)
                    .Where(e => e.IsVisible && !e.IsEnabled && e.Kind is nameof(Button) or nameof(TextBox))
                    .Select(e => $"{name}: {e.Kind} \"{e.Text}\" is shown and cannot be used"));
            }

            var running = new SessionPhaseView { DataContext = PhaseStates.WithTarget(SessionStates.Running()) };
            LayoutProbe.Settle(running);
            var pressable = LayoutProbe.Walk(running).Count(e => e.IsVisible && e.IsEnabled && e.Kind == nameof(Button));
            return (found, pressable);
        });

        AssertNoFindings(dead);
        Assert.True(live >= LiveSessionButtonsAtLeast, $"a running session shows only {live} buttons it can press");
    }

    /// <summary>Speed presets, Set, the jumps and Stop come to eleven on a running session. A literal under that,
    /// so a view hiding its controls in every state cannot pass the half above by showing none.</summary>
    private const int LiveSessionButtonsAtLeast = 8;

    /// <summary>The rebuilt phases in every state the sheet draws, with the section that holds the state opened.</summary>
    /// <remarks>Lazy on purpose: every view is created inside the caller's dispatcher call.</remarks>
    private static IEnumerable<(string Name, FrameworkElement View)> PhaseStatesOnCanvas()
    {
        yield return ("setup at startup", SetupView(PhaseStates.SetupStartup()));
        yield return ("setup with the scenarios open", SetupView(PhaseStates.SetupStartup(), "ScenarioSection"));
        yield return ("setup searching for nothing", SetupView(PhaseStates.SetupSearchingForNothing(), "ScenarioSection"));
        yield return ("setup with every option", SetupView(PhaseStates.SetupWithEveryOption(), "SpeedSection"));
        yield return ("setup with a script", SetupView(PhaseStates.SetupWithScript(), "SpeedSection"));
        yield return ("setup with a bad date", SetupView(PhaseStates.SetupWithBadDate()));
        yield return ("setup configured", SetupView(PhaseStates.SetupConfigured()));
        yield return ("setup without the timers", SetupView(PhaseStates.SetupWithoutTimers()));
        yield return ("setup without the timers, open", SetupView(PhaseStates.SetupWithoutTimers(), "SpeedSection"));
        yield return ("session running", SessionView(SessionStates.Running()));
        yield return ("session whose timers keep their pace", SessionView(SessionStates.RunningWithTimersAtTheirOwnPace()));
        yield return ("session with the audit open", SessionView(SessionStates.RunningWithCoverageWarnings(), "AuditSection"));
        yield return ("session with a failed command", SessionView(SessionStates.InFlightError()));
        yield return ("session ended", SessionView(SessionStates.Ended()));
        yield return ("session that did not take effect", SessionView(SessionStates.TargetVanished()));
        yield return ("result that worked", ResultView(PhaseStates.ResultWorks()));
        yield return ("result that worked and proves nothing about time", ResultView(PhaseStates.ResultWorksButNotEvidence()));
        yield return ("result that partly worked", ResultView(PhaseStates.ResultPartial()));
        yield return ("result refused", ResultView(PhaseStates.ResultRefused()));
        yield return ("result refused, processes left running", ResultView(PhaseStates.ResultRefusedLeftRunning()));
        yield return ("result refused, search incomplete", ResultView(PhaseStates.ResultRefusedIncomplete()));
        yield return ("result that did not take effect", ResultView(PhaseStates.ResultVanished()));
        yield return ("result that did not start", ResultView(PhaseStates.ResultNotStarted()));
        yield return ("result whose application could not load", ResultView(PhaseStates.ResultLoaderFailed()));
        yield return ("result that went on for the programs the application started", ResultView(PhaseStates.ResultWorksAfterHandOff()));
        yield return ("result whose application passed its work to a copy outside the session", ResultView(PhaseStates.ResultPartialHandedToCopy()));
        yield return ("result with the history open", ResultView(PhaseStates.ResultWithHistoryChosen(), "HistorySection"));
        yield return ("setup with services", SetupView(ServiceStates.SetupWithServices()));
        yield return ("setup joining a program", SetupView(ServiceStates.SetupJoining(), "SpeedSection"));
        yield return ("setup with services alone", SetupView(ServiceStates.SetupServicesAlone(), "SpeedSection"));
        yield return ("session giving services back", SessionView(ServiceStates.SessionGivingServicesBack()));
        yield return ("result with services", ResultView(ServiceStates.ResultWithServices()));
    }

    private static void AssertNothingLeftToScroll(string name, FrameworkElement view)
    {
        var scroll = (ScrollViewer)view.FindName("FormScroll");
        Assert.True(
            scroll.ExtentHeight <= scroll.ViewportHeight + 0.5,
            $"{name} needs {scroll.ExtentHeight:F0} px of scroll area and the canvas gives it {scroll.ViewportHeight:F0} - "
                + "raise PhaseCanvasHeight so the rest of it is read");
    }

    private static (IReadOnlyList<LaidOutElement> Elements, IReadOnlyList<string> Complaints) Inspect(
        FrameworkElement root)
    {
        LayoutProbe.Settle(root);
        var elements = LayoutProbe.Walk(root);
        var surface = new Size(LayoutProbe.WindowWidth, LayoutProbe.WindowHeight);

        var complaints = LayoutRules.OutsideTheSurface(elements, surface)
            .Concat(LayoutRules.ArrangedToNothing(elements))
            .Concat(LayoutRules.PastAHardClip(elements))
            .Concat(LayoutRules.PartlyPastAHardClip(elements))
            .ToList();

        return (elements, complaints);
    }
}
