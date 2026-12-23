using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using System.Windows;
using System.Windows.Controls;
using ChronoMock.App.Localization;
using ChronoMock.App.Views;
using ChronoMock.Protocol;

namespace ChronoMock.App.Tests;

/// <summary>
/// The window that makes a session shortcut (ADR-35): what each choice of a date puts into the shortcut, what it
/// says before and after, and how it is laid out.
/// </summary>
public sealed class ShortcutDialogTests : IDisposable
{
    private readonly string _folder = Directory.CreateTempSubdirectory("chrono-shortcut-dialog-").FullName;

    public void Dispose() => Directory.Delete(_folder, recursive: true);

    private const string Application = @"C:\tools\My App.exe";

    private static CancellationToken Ct => TestContext.Current.CancellationToken;

    private ShortcutPlace Place()
    {
        var program = Path.Combine(_folder, "ChronoMock.exe");
        File.WriteAllText(program, string.Empty);
        return new ShortcutPlace(program, _folder, _folder, AsAdministrator: false);
    }

    private static SessionViewModel Session(string target = Application, string arguments = "")
    {
        var session = new SessionViewModel();
        session.Setup.SetTarget(target);
        session.Setup.TargetArgs = arguments;
        return session;
    }

    /// <summary>A key resolves to itself with its arguments behind it, so a test reads which sentence was said and
    /// about what.</summary>
    private static string Spoken(string key)
        => key.StartsWith("shortcut.", StringComparison.Ordinal) ? key + "|{0}|{1}" : key;

    private (ShortcutViewModel Model, FakePlanner Planner, FakeShell Shell) Dialog(
        SessionViewModel? session = null, FakePlanner? planner = null, ShortcutPlace? place = null)
    {
        planner ??= FakePlanner.Answering(FakePlanner.Application);
        var model = new ShortcutViewModel((session ?? Session()).Setup, planner, place ?? Place(), Spoken);
        var shell = new FakeShell();
        model.AttachShell(shell);
        return (model, planner, shell);
    }

    private static void Choose(ShortcutViewModel model, ShortcutDate date)
        => model.Dates.Single(d => d.Date == date).IsChosen = true;

    private static async Task<bool> CreateAsync(ShortcutViewModel model)
    {
        if (!model.Create.CanExecute(null))
        {
            return false;
        }

        model.Create.Execute(null);
        for (var i = 0; i < 500 && !model.HasMade && !model.HasProblem; i++)
        {
            await Task.Delay(10, Ct);
        }

        return model.HasMade;
    }

    // ---- what the shortcut holds ---------------------------------------------------------------------------

    /// <summary>The whole road: the choice, the file, and the words this program reads back out of it.</summary>
    [Fact]
    public async Task A_shortcut_made_here_asks_this_program_for_the_same_session()
    {
        var (model, _, _) = Dialog(Session(arguments: "--log 100%"));
        await model.CheckAsync();
        Choose(model, ShortcutDate.FromNow);
        (model.Shift.Sign, model.Shift.Amount) = ("-", "3");
        await model.CheckAsync();

        Assert.True(await CreateAsync(model), model.Problem);

        var made = ShellShortcut.Read(Path.Combine(_folder, model.Name + ".lnk"))!;
        Assert.Equal(Path.Combine(_folder, "ChronoMock.exe"), made.Program, ignoreCase: true);
        var request = LaunchRequest.Parse(WindowsCommandLine.Split(made.Arguments), made.WorkingFolder)!;
        Assert.True(request.Background);
        Assert.Null(request.Unknown);
        Assert.Equal([Application, "--at", "-3d"], request.Words.Take(3));
        Assert.Equal(["--args", "--log 100%"], request.Words.TakeLast(2));
    }

    [Fact]
    public async Task The_date_in_the_form_is_the_first_choice_and_the_scenario_is_offered_only_when_there_is_one()
    {
        var (plain, _, _) = Dialog();
        Assert.Equal([ShortcutDate.Fixed, ShortcutDate.FromNow], plain.Dates.Select(d => d.Date));
        Assert.Equal(["--at", "2038-01-19T03:14:07"], plain.Request()!.Words.Skip(1).Take(2));

        var session = TestCatalogues.WithShippedScenarios(scenarios => new(new InMemorySessionHistoryStore(), scenarios: scenarios));
        session.Setup.SetTarget(Application);
        session.Setup.SelectedScenario = session.Setup.ScenarioPicker.Visible[0];
        var (withOne, planner, _) = Dialog(session);
        Choose(withOne, ShortcutDate.Scenario);
        await withOne.CheckAsync();

        Assert.Equal(["--preset", session.Setup.SelectedScenario!.Id], planner.Asked[^1].Skip(1).Take(2));
    }

    [Fact]
    public void The_name_follows_the_date_until_somebody_types_one()
    {
        var (model, _, _) = Dialog();
        Assert.Equal("My App - 2038-01-19 03-14-07", model.Name);

        Choose(model, ShortcutDate.FromNow);
        Assert.StartsWith("My App - shortcut.now_shifted-+1-", model.Name, StringComparison.Ordinal); // the bars of Spoken are no file name

        model.Name = "Mine";
        model.Shift.Amount = "7";
        Assert.Equal("Mine", model.Name);
    }

    // ---- what it says --------------------------------------------------------------------------------------

    [Fact]
    public async Task The_date_a_start_would_have_is_the_engines_answer()
    {
        var plan = FakePlanner.Application;
        var (model, _, _) = Dialog(planner: FakePlanner.Answering(plan with { Time = plan.Time with { Moment = "2027-02-03T04:05:06" } }));

        await model.CheckAsync();

        Assert.Equal(ClockView.FormatMoment("2027-02-03T04:05:06", Session().Setup.SelectedZone.Label), model.Preview);
        Assert.True(model.CanCreate);
    }

    [Fact]
    public async Task What_the_engine_refuses_makes_no_shortcut()
    {
        var (model, _, _) = Dialog(planner: FakePlanner.Refusing("that is outside the range"));

        await model.CheckAsync();

        Assert.Equal(("that is outside the range", string.Empty), (model.DateProblem, model.Preview));
        Assert.False(await CreateAsync(model));
    }

    [Fact]
    public async Task An_amount_that_is_no_number_is_said_without_asking_the_engine()
    {
        var (model, planner, _) = Dialog();
        Choose(model, ShortcutDate.FromNow);
        model.Shift.Amount = "soon";
        var asked = planner.Asked.Count;

        await model.CheckAsync();

        Assert.Equal("moment.relative_bad_amount", model.DateProblem);
        Assert.Equal(asked, planner.Asked.Count);
        Assert.False(model.CanCreate);
    }

    [Theory]
    [InlineData("", null, "shortcut.name_missing")]
    [InlineData("   ", null, "shortcut.name_missing")]
    [InlineData("a:b", null, "shortcut.name_characters")]
    [InlineData(@"..\up", null, "shortcut.name_characters")]
    [InlineData("name", "", "shortcut.folder_needed")]
    [InlineData("name", @"relative\folder", "shortcut.folder_needed")]
    [InlineData("name", "C:folder", "shortcut.folder_needed")]
    [InlineData("name", "C:\\a\0b", "shortcut.folder_needed")]
    [InlineData("name", @"C:\folder", "")]
    public async Task A_name_or_a_folder_that_will_not_do_is_said_beside_it(string name, string? folder, string problem)
    {
        var (model, _, _) = Dialog();
        await model.CheckAsync();
        Assert.True(model.CanCreate); // the premise: nothing else is wrong

        model.Name = name;
        model.Folder = folder ?? model.Folder;

        Assert.Equal(problem, model.PlaceProblemKey);
        Assert.Equal(problem.Length == 0, model.CanCreate);
    }

    [Fact]
    public async Task A_path_too_long_for_windows_is_said_and_one_that_just_fits_is_made()
    {
        var (model, _, _) = Dialog();
        await model.CheckAsync();
        var room = ShortcutFile.LongestPath - _folder.Length - 1 - ShortcutFile.Extension.Length;

        model.Name = new string('n', room + 1);
        Assert.Equal("shortcut.path_long", model.PlaceProblemKey);

        model.Name = new string('n', room);
        Assert.True(await CreateAsync(model), model.Problem);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task A_shortcut_that_is_there_is_replaced_only_on_a_yes(bool yes)
    {
        var (model, _, shell) = Dialog();
        await model.CheckAsync();
        Assert.True(await CreateAsync(model));
        Assert.False(shell.WasAsked);
        var lnk = Path.Combine(_folder, model.Name + ".lnk");
        var before = File.ReadAllBytes(lnk);

        model.InBackground = false; // another shortcut now, under the same name
        Assert.False(model.HasMade);
        shell.ConfirmResult = yes;
        model.Create.Execute(null);
        for (var i = 0; i < 100 && !model.HasMade && !(shell.WasAsked && !yes); i++)
        {
            await Task.Delay(10, Ct);
        }

        Assert.True(shell.WasAsked);
        Assert.Equal(yes, model.HasMade);
        Assert.Equal(yes, !before.SequenceEqual(File.ReadAllBytes(lnk)));
    }

    [Fact]
    public async Task A_folder_that_is_gone_and_arguments_past_the_limit_are_said()
    {
        var (gone, _, _) = Dialog();
        await gone.CheckAsync();
        gone.Folder = Path.Combine(_folder, "gone");
        Assert.False(await CreateAsync(gone));
        Assert.StartsWith("shortcut.folder_missing", gone.Problem, StringComparison.Ordinal);

        var (tooLong, _, _) = Dialog(Session(arguments: new string('x', ShortcutFile.LongestArguments)));
        await tooLong.CheckAsync();
        Assert.False(await CreateAsync(tooLong));
        Assert.StartsWith("shortcut.arguments_long", tooLong.Problem, StringComparison.Ordinal);
        Assert.Empty(Directory.GetFiles(_folder, "*.lnk"));
    }

    /// <summary>The button and Start share a gate, and the dialog opens on the form as it is once the date is
    /// settled.</summary>
    [Fact]
    public void The_button_opens_the_dialog_only_over_a_form_that_could_start()
    {
        var session = new SessionViewModel { Planner = FakePlanner.Answering(FakePlanner.Application) };
        var shell = new FakeShell();
        session.Commands.AttachShell(shell);
        Assert.False(session.Commands.MakeShortcut.CanExecute(null));

        session.Setup.SetTarget(Application);
        Assert.True(session.Commands.MakeShortcut.CanExecute(null));
        session.Commands.MakeShortcut.Execute(null);

        Assert.Equal("My App.exe", shell.Shortcut?.TargetName);
    }

    // ---- how it looks --------------------------------------------------------------------------------------

    /// <summary>ShortcutWidth from Themes/Values.xaml, with room to show the whole window.</summary>
    internal const int Width = 700;

    internal const int Height = 1000;

    private static ShortcutDialog Shown(ShortcutViewModel model)
    {
        Assert.True(model.CheckAsync().IsCompletedSuccessfully, "the fake engine answers at once");
        return new ShortcutDialog(model);
    }

    private static readonly ShortcutPlace Installed = new(
        @"C:\Program Files\Chrono Mock\ChronoMock.exe", @"C:\Program Files\Chrono Mock", @"C:\Users\Public\Desktop", AsAdministrator: false);

    private static ShortcutViewModel Plain() => new(Session().Setup, FakePlanner.Answering(FakePlanner.Application), Installed);

    /// <summary>Everything the dialog can say at once: a scenario to choose, arguments, an administrator's window, a
    /// date that is refused and a folder that is none.</summary>
    internal static ShortcutViewModel WithEverythingToSay()
    {
        var session = TestCatalogues.WithShippedScenarios(scenarios => new(new InMemorySessionHistoryStore(), scenarios: scenarios));
        session.Setup.SetTarget(@"C:\tools\an-application-with-a-file-name-nobody-would-type-by-hand-but-an-installer-made.exe");
        session.Setup.TargetArgs = "--profile test";
        session.Setup.SelectedScenario = session.Setup.ScenarioPicker.Visible[0];
        var model = new ShortcutViewModel(
            session.Setup,
            FakePlanner.Refusing("102025-12-23T22:15:42 cannot start a session - the moment is outside the range a session clock can hold (years 1601 to 30828)"),
            Installed with { AsAdministrator = true });
        Choose(model, ShortcutDate.FromNow);
        model.Folder = "desktop";
        return model;
    }

    [Theory]
    [InlineData("en")]
    [InlineData("pl")]
    public void The_window_renders_whole_in_each_language(string language)
    {
        var cut = WpfTestHost.InvokeSettled(() =>
        {
            LocalizationService.Apply(System.Windows.Application.Current, language);
            try
            {
                var found = new List<string>();
                foreach (var (name, model) in new[] { ("plain", Plain()), ("full", WithEverythingToSay()) })
                {
                    var root = (FrameworkElement)Shown(model).Content;
                    LayoutProbe.Settle(root, Width, Height);
                    found.AddRange(FilledScreenSweepTests.Cut(root).Select(c => $"{name}: {c}"));
                    Assert.True(StateSheet.Write($"shortcut-{language}-{name}", root, Width, Height).Count > 0);
                }

                return found;
            }
            finally
            {
                LocalizationService.Apply(System.Windows.Application.Current, LocalizationService.DefaultCulture);
            }
        });

        Assert.True(cut.Count == 0, string.Join("\n", cut));
    }

    /// <summary>Choosing a date moves nothing on the window: the shift is dimmed, never hidden, and the line with
    /// the date is always there.</summary>
    [Fact]
    public void Choosing_another_date_moves_nothing()
    {
        var (before, after, dimmed, open) = WpfTestHost.InvokeSettled(() =>
        {
            var model = Plain();
            var root = (FrameworkElement)Shown(model).Content;
            LayoutProbe.Settle(root, Width, Height);
            var name = LayoutProbe.FindNamed(root, "NameBox")!;
            var shift = LayoutProbe.FindNamed(root, "ShiftRow")!;
            var (at, was) = (name.TranslatePoint(default, root).Y, shift.IsEnabled);

            OffScreenWindow.All<RadioButton>(root).Last().IsChecked = true;
            LayoutProbe.Settle(root, Width, Height);
            Assert.True(model.CountsFromNow); // the buttons are one group, and the choice reached the model
            Assert.Single(model.Dates, d => d.IsChosen);
            return (at, name.TranslatePoint(default, root).Y, was, shift.IsEnabled);
        });

        Assert.Equal(before, after);
        Assert.Equal((false, true), (dimmed, open));
    }
}
