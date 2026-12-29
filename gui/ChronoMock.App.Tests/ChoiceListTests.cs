using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using ChronoMock.App.Localization;
using ChronoMock.App.Views;
using ChronoMock.Protocol;
using ChronoMock.Tests;
using CsCheck;

namespace ChronoMock.App.Tests;

/// <summary>
/// The window that chooses Windows services or a running program from a list (ADR-40): what is on the list, what
/// can be chosen on it, and that what was chosen survives a search. The last is tested on the real list control,
/// because it is the control that forgets.
/// </summary>
public sealed class ChoiceListTests
{
    internal const int Width = 700;
    internal const int Height = 560;

    /// <summary>The sentences are read from the application's texts, and there is an application once the host
    /// runs.</summary>
    public ChoiceListTests() => WpfTestHost.Invoke(() => 0);

    private static CatalogueService Service(string name, string title = "", string state = "running", string? refusal = null)
        => new(name, title, state, $@"C:\services\{name}.exe", refusal);

    private static RunningProgram Program(uint pid, string name, string? window = null, string? refusal = null)
        => new(pid, "133801632000000001", "2026-12-29T14:05:33", name, window, $@"C:\apps\{name}", "x86", refusal);

    /// <summary>A computer with more services than the list shows at once.</summary>
    internal static FakeMachine Machine { get; } = new()
    {
        Services =
        [
            Service("app-db", "Application database"),
            Service("app-server", "Application server"),
            Service("app-web", "Application web part", "stopped"),
            Service("guard", "A service that is protected", refusal: "service.protected"),
            .. Enumerable.Range(1, 60).Select(i => Service($"other-{i}", $"Another service {i}")),
        ],
        Programs =
        [
            Program(16, "editor.exe", "Untitled"),
            Program(12, "store.exe", "From the Store", "attach.packaged"),
            Program(8, "server.exe"),
        ],
    };

    internal static async Task<ChoiceListViewModel> ServicesAsync(params ChosenService[] chosen)
    {
        var model = MachineChoices.Services(Machine, chosen);
        await model.LoadAsync();
        return model;
    }

    internal static async Task<ChoiceListViewModel> RunningAsync()
    {
        var model = MachineChoices.Running(Machine);
        await model.LoadAsync();
        return model;
    }

    private static ChoiceRow Row(ChoiceListViewModel model, string name) => model.Visible.Single(row => row.Name.Contains(name, StringComparison.Ordinal));

    [Fact]
    public async Task What_was_chosen_comes_first_and_what_cannot_be_stays_at_the_end_with_its_reason()
    {
        var model = await ServicesAsync(new ChosenService("APP-SERVER", "Application server"), new ChosenService("gone", "Uninstalled since"));

        Assert.Equal(
            ["Application server (app-server)", "Uninstalled since (gone)", "Application database (app-db)"],
            model.Visible.Take(3).Select(row => row.Name));
        var last = model.Visible[^1];
        Assert.Equal(("A service that is protected (guard)", false), (last.Name, last.CanBeChosen));
        Assert.NotEmpty(last.Refusal);
        last.IsChosen = true;
        Assert.False(last.IsChosen, "a refused row cannot be chosen by any road");

        // One that is not installed any more can still be taken off, and only that.
        var gone = Row(model, "gone");
        Assert.True(gone is { HasRefusal: true, IsChosen: true, CanBeChosen: true });
        gone.IsChosen = false;
        Assert.False(gone.CanBeChosen);
        Assert.Equal([new ChosenService("app-server", "Application server")], model.Taken<ChosenService>());
    }

    [Fact]
    public async Task Of_the_running_programs_one_is_taken_with_what_tells_it_from_every_other()
    {
        var model = await RunningAsync();
        Assert.False(model.CanTake, "nothing is chosen yet");
        Row(model, "server.exe").IsChosen = true;
        Row(model, "Untitled").IsChosen = true;

        var program = Assert.Single(model.Taken<JoinedProgram>());
        Assert.Equal((16u, 133801632000000001ul, PeReader.Machine.X86), (program.Pid, program.Process.Created, program.Machine));
        Assert.Equal(@"C:\apps\editor.exe", program.Path);
        Assert.True(model.CanTake);
        Assert.Contains("16", Row(model, "Untitled").Detail, StringComparison.Ordinal);
        Assert.Contains("2026-12-29 14:05:33", Row(model, "Untitled").Detail, StringComparison.Ordinal);
    }

    /// <summary>A list that was opened with services chosen can be left with none, which is how they are all taken
    /// off. One that was opened empty has no answer to give until something is ticked.</summary>
    [Fact]
    public async Task Leaving_the_list_empty_is_an_answer_only_when_it_was_not_empty()
    {
        var fresh = await ServicesAsync();
        Assert.False(fresh.CanTake);

        var before = await ServicesAsync(new ChosenService("app-db", "Application database"));
        Row(before, "app-db").IsChosen = false;
        Assert.True(before.CanTake);
        Assert.Empty(before.Taken<ChosenService>());
    }

    [Fact]
    public async Task Enter_in_the_search_chooses_the_first_row_that_can_be()
    {
        var model = await ServicesAsync();
        Assert.False(model.ChooseFirst.CanExecute(null), "with nothing typed, Enter would tick whatever stands on top");

        model.Filter = "protected";
        Assert.False(model.ChooseFirst.CanExecute(null));
        model.Filter = "app-";
        model.ChooseFirst.Execute(null);
        model.ChooseFirst.Execute(null);
        Assert.Equal(["app-db", "app-server"], model.Taken<ChosenService>().Select(service => service.Name));

        model.Filter = "nothing has this name";
        Assert.True(model.HasNoMatches);
        Assert.Equal(2, model.Taken<ChosenService>().Count);
    }

    [Fact]
    public async Task A_list_that_could_not_be_read_says_so_in_its_own_words()
    {
        var model = MachineChoices.Services(
            new FakeMachine { Failure = new CalcException("chrono services: Access is denied. (os error 5)", 3) }, [], key => key);
        await model.LoadAsync();

        Assert.True(model.Status.HasFailed);
        Assert.Equal(TranslationKeyConverter.Resolve("services.list_failed"), model.Status.Failure);
        Assert.False(model.CanTake);
    }

    // ---- on the real list control ---------------------------------------------------------------------------

    private static (ChoiceDialog Dialog, FrameworkElement Root) Shown(ChoiceListViewModel model)
    {
        var dialog = new ChoiceDialog(model);
        var root = (FrameworkElement)dialog.Content;
        LayoutProbe.Settle(root, Width, Height);
        return (dialog, root);
    }

    /// <summary>The window with services on its list, for the checks that read every screen.</summary>
    internal static FrameworkElement ServicesOnScreen()
    {
        var model = MachineChoices.Services(Machine, [new ChosenService("app-db", "Application database")]);
        model.LoadAsync().GetAwaiter().GetResult();
        return Content(model);
    }

    /// <summary>What the dialog shows, taken off it so that another window or a check can hold it.</summary>
    private static UserControl Content(ChoiceListViewModel model)
    {
        var dialog = new ChoiceDialog(model);
        var content = dialog.Content;
        dialog.Content = null;
        return new UserControl { Content = content, DataContext = model };
    }

    /// <summary>What somebody does with the list: a click on a row that is on the screen, a word typed in the search,
    /// or a scroll that takes rows off the screen and brings them back.</summary>
    private sealed record Deed(int Kind, int At, string Word);

    private static readonly Gen<Deed> Deeds =
        from kind in Gen.Int[0, 2]
        from at in Gen.Int[0, 63]
        from word in Gen.OneOf("", "app", "other", "1", "protected", "nothing has this name")
        select new Deed(kind, at, word);

    /// <summary>
    /// Whatever is clicked, searched and scrolled, what the list hands back is what was clicked. The control drops
    /// a row from its selection when a search hides it, and builds and throws away rows as it scrolls, and either
    /// could reach the row's tick through its binding.
    /// </summary>
    [Fact]
    [Trait(Searching.Trait, Searching.Weekly)]
    public void Searching_and_scrolling_never_change_what_was_ticked()
    {
        var hidden = 0;
        Deeds.Array[1, 12].MustHold(
            deeds => WpfTestHost.InvokeSettled(() => TicksOnly(deeds, takesMany: true, ref hidden) && TicksOnly(deeds, takesMany: false, ref hidden)),
            cases: 24);
        Assert.True(hidden > 0, "no search ever hid a ticked row, so nothing was asked of the list");
    }

    private static bool TicksOnly(Deed[] deeds, bool takesMany, ref int hidden)
    {
        var model = new ChoiceListViewModel(
            new ChoiceWords("services.choose_title", "services.choose_intro", "services.search", "services.no_matches", "services.take", Calc.CatalogueWords.Scenarios),
            takesMany,
            _ => Task.FromResult<IReadOnlyList<ChoiceRow>>([.. Machine.Services.Select(service => new ChoiceRow<string>(
                service.Name, service.Name, service.Title, service.RefusalKey ?? string.Empty))]));
        model.LoadAsync().GetAwaiter().GetResult();
        var window = OffScreenWindow.Show(Content(model), Width, Height);
        try
        {
            var list = OffScreenWindow.All<ListBox>(window).Single();
            var ticked = new HashSet<string>();
            foreach (var deed in deeds)
            {
                Do(deed, model, list, ticked, takesMany);
                OffScreenWindow.Settle();
                hidden += ticked.Count(name => model.Visible.All(row => row.Name != name));
                if (!model.Taken<string>().ToHashSet().SetEquals(ticked))
                {
                    return false;
                }
            }

            return true;
        }
        finally
        {
            window.Close();
        }
    }

    private static void Do(Deed deed, ChoiceListViewModel model, ListBox list, HashSet<string> ticked, bool takesMany)
    {
        switch (deed.Kind)
        {
            case 0:
                model.Filter = deed.Word;
                break;
            case 1 when model.Visible.Count > 0:
                list.ScrollIntoView(model.Visible[deed.At % model.Visible.Count]);
                break;
            case 2 when model.Visible.Count > 0:
                Click(model.Visible[deed.At % model.Visible.Count], list, ticked, takesMany);
                break;
        }
    }

    /// <summary>A click as the control takes it: the selection of the row's container, which is where a click and the
    /// space bar both end.</summary>
    private static void Click(ChoiceRow row, ListBox list, HashSet<string> ticked, bool takesMany)
    {
        list.ScrollIntoView(row);
        list.UpdateLayout();
        if (list.ItemContainerGenerator.ContainerFromItem(row) is not ListBoxItem { IsEnabled: true } container)
        {
            return;
        }

        var was = container.IsSelected;
        if (!takesMany)
        {
            ticked.Clear();
        }

        container.SetCurrentValue(ListBoxItem.IsSelectedProperty, !takesMany || !was);
        if (takesMany && was)
        {
            ticked.Remove(row.Name);
        }
        else
        {
            ticked.Add(row.Name);
        }
    }


    [Theory]
    [InlineData("en")]
    [InlineData("pl")]
    public async Task The_window_renders_whole_in_each_language(string language)
    {
        // Before the lists are read: a row's words are made when it is.
        WpfTestHost.Invoke(() =>
        {
            LocalizationService.Apply(Application.Current, language);
            return 0;
        });
        var failed = MachineChoices.Running(new FakeMachine { Failure = new CalcException("chrono running: Access is denied. (os error 5)", 3) });
        var states = new Dictionary<string, ChoiceListViewModel>
        {
            ["services"] = await ServicesAsync(new ChosenService("app-db", "Application database"), new ChosenService("gone", "Uninstalled since")),
            ["running"] = await RunningAsync(),
            ["failed"] = failed,
            ["reading"] = MachineChoices.Services(Machine, []),
        };
        await failed.LoadAsync();
        var searched = await ServicesAsync();
        searched.Filter = "nothing has this name";
        states["no-matches"] = searched;

        var cut = WpfTestHost.InvokeSettled(() =>
        {
            try
            {
                var found = new List<string>();
                foreach (var (name, model) in states)
                {
                    var (_, root) = Shown(model);
                    found.AddRange(FilledScreenSweepTests.Cut(root).Select(c => $"{name}: {c}"));
                    Assert.True(StateSheet.Write($"choice-{language}-{name}", root, Width, Height).Count > 0);
                }

                return found;
            }
            finally
            {
                LocalizationService.Apply(Application.Current, LocalizationService.DefaultCulture);
            }
        });

        Assert.True(cut.Count == 0, string.Join("\n", cut));
    }
}
