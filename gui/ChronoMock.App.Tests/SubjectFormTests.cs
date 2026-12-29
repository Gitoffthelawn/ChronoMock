using ChronoMock.Protocol;
using static ChronoMock.App.Tests.ServiceSamples;

namespace ChronoMock.App.Tests;

/// <summary>
/// What a session is about, on the form (ADR-40): a program to start, one that runs already, Windows services
/// beside them or alone - and what of that goes to the core, comes in on a command line and is kept in a shortcut.
/// </summary>
public sealed class SubjectFormTests
{
    /// <summary>The sentences are read from the application's texts, and there is an application once the host
    /// runs.</summary>
    public SubjectFormTests() => WpfTestHost.Invoke(() => 0);

    // ---- the form ---------------------------------------------------------------------------------------------

    [Fact]
    public void Services_alone_are_enough_to_start_and_only_where_they_can_be_restarted()
    {
        var setup = Window().Setup;
        Assert.Equal((false, "setup.needs_target"), (setup.CanStart, setup.StartRefusalKey));
        setup.Services.Take([Server]);
        Assert.True(setup.CanStart && !setup.HasStartRefusal);
        Assert.False(setup.CanLeaveTarget, "there is no application to take off");

        var plain = Window(administrator: false).Setup;
        plain.SetTarget(Application);
        plain.Services.Take([Server]);
        Assert.Equal((false, "setup.services_need_admin"), (plain.CanStart, plain.StartRefusalKey));
        plain.Services.Take([]);
        Assert.True(plain.CanStart);
    }

    /// <summary>What a program is started with has nobody to go to when none is started. It is neither sent nor
    /// recorded, and it is still in the form when a program is started after all.</summary>
    [Fact]
    public void Options_of_a_start_count_only_when_a_program_is_started()
    {
        var setup = Window().Setup;
        setup.SetTarget(Application);
        setup.TargetArgs = "--profile test";
        setup.WorkingFolder = @"C:\data";
        setup.GeckoSandboxOff = true;
        Assert.True(setup.StartOptionsEnabled && setup.HasTargetArgs);

        setup.Join(Running());
        Assert.False(setup.StartOptionsEnabled || setup.HasTargetArgs || setup.HasWorkingFolder || setup.GeckoSandboxOff);
        Assert.Equal((string.Empty, string.Empty), (setup.Current.TargetArgs, setup.Current.WorkingFolder));
        Assert.Contains("4321", setup.JoinsLine, StringComparison.Ordinal);

        setup.StartInstead();
        Assert.Equal(("--profile test", @"C:\data"), (setup.Current.TargetArgs, setup.Current.WorkingFolder));

        setup.Services.Take([Server]);
        Assert.True(setup.CanLeaveTarget);
        setup.LeaveTarget();
        Assert.True(setup is { StartsProgram: false, HasTarget: false, CanStart: true });
        Assert.Equal(string.Empty, setup.Current.TargetArgs);
    }

    /// <summary>The same file chosen again is a new choice: it is started, not joined.</summary>
    [Fact]
    public void Choosing_a_file_ends_the_joining_of_the_program_that_runs_from_it()
    {
        var setup = Window().Setup;
        setup.Join(Running());
        Assert.True(setup.IsJoining);
        setup.SetTarget(Application);
        Assert.False(setup.IsJoining);
    }

    /// <summary>A file dropped on the window can take long to be looked at, on a share that does not answer. What
    /// was chosen meanwhile is newer, and it stays.</summary>
    [Fact]
    public async Task What_was_chosen_while_a_dropped_file_was_looked_at_stays()
    {
        var window = Window();
        window.Setup.SetTarget(Application);
        window.Setup.Services.Take([Server]);
        var look = new TaskCompletionSource<TargetIntake.Offer>(TaskCreationOptions.RunContinuationsAsynchronously);
        var dropped = window.Commands.Targets.TakeAsync(look.Task);
        window.Commands.Subject.ServicesAlone.Execute(null);
        look.SetResult(TargetIntake.Offer.OfProgram(@"C:\tools\older.exe"));
        await dropped;
        Assert.False(window.Setup.HasTarget);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void Services_alone_keep_the_choices_about_web_pages(bool chosen)
    {
        var window = Window();
        window.Setup.Services.Take([Server]);
        window.Setup.ReachEmbedded = chosen;
        window.Setup.KeepBackgroundTimers = chosen;
        var target = window.Setup.Current.Plan().Start.Target;
        Assert.Equal((chosen, chosen), (target.Embedded, target.KeepBackgroundTimers));
    }

    [Fact]
    public void The_lists_fill_the_form_when_the_choice_is_taken_and_leave_it_alone_when_not()
    {
        var shell = new FakeShell
        {
            Choosing = list =>
            {
                list.LoadAsync().GetAwaiter().GetResult();
                list.Filter = list.TakesMany ? "app-server" : "editor";
                list.ChooseFirst.Execute(null);
                return true;
            },
        };
        var window = Window(shell);
        window.Commands.Subject.ChooseServices.Execute(null);
        window.Commands.Subject.JoinRunning.Execute(null);
        Assert.Equal([Server], window.Setup.Services.Chosen);
        Assert.Equal(16u, window.Setup.Joined?.Pid);

        shell.Choosing = _ => false;
        window.Commands.Subject.ChooseServices.Execute(null);
        window.Commands.Subject.JoinRunning.Execute(null);
        Assert.Equal((1, 16u), (window.Setup.Services.Chosen.Count, window.Setup.Joined?.Pid));

        window.Commands.Subject.StartAnew.Execute(null);
        Assert.False(window.Setup.IsJoining);
        window.Commands.Subject.ServicesAlone.Execute(null);
        Assert.False(window.Setup.HasTarget);
        window.Commands.Subject.WithoutServices.Execute(null);
        Assert.False(window.Setup.Services.HasAny);
    }

    [Fact]
    public void Without_administrator_rights_the_button_says_how_to_get_them_and_opens_no_list()
    {
        var shell = new FakeShell { Choosing = _ => throw new InvalidOperationException("no list is of use here") };
        Window(shell, administrator: false).Commands.Subject.ChooseServices.Execute(null);
        Assert.Equal("services.needs_admin", shell.Told);
    }

    // ---- what the core is sent ----------------------------------------------------------------------------------

    [Fact]
    public void A_joined_program_goes_to_the_core_of_its_own_bitness_by_its_process()
    {
        var setup = Window().Setup;
        setup.Join(Running(PeReader.Machine.X86));
        var plan = setup.Current.Plan();

        Assert.Equal((PeReader.Machine.X86, false), (plan.Machine, plan.IsCdp));
        Assert.Equal(AppPaths.SubstitutionCores.CoreFor(PeReader.Machine.X86), plan.CorePath);
        Assert.Equal((4321u, 133801632000000001ul), (plan.Start.Target.Running?.Pid, plan.Start.Target.Running?.Created));
        Assert.Contains("--attach 4321", string.Join(' ', SessionWords.For(setup.Current, StartMoment.Fixed(setup.Current.Moment))), StringComparison.Ordinal);
    }

    [Fact]
    public void Services_alone_name_no_program_and_agree_to_nothing_nobody_was_asked_about()
    {
        var setup = Window().Setup;
        setup.Services.Take([Database, Server]);
        var words = SessionWords.For(setup.Current, StartMoment.Fixed(setup.Current.Moment));
        Assert.Equal(["--service", "app-db", "--service", "app-server"], words.Take(4));

        var unasked = setup.Current.Plan().Start;
        Assert.Equal(string.Empty, unasked.Target.Path);
        Assert.Equal(["app-db", "app-server"], unasked.Services!.Chosen);
        Assert.Empty(unasked.Services.Agreed);
    }

    // ---- asked for in words, and kept in a shortcut --------------------------------------------------------------

    private static LaunchRequest Request(params string[] words) => new(Background: false, KeepScriptWindow: false, words);

    [Fact]
    public async Task Services_named_in_words_are_taken_by_the_names_Windows_has_for_them()
    {
        var plan = Restarting() with { Services = Restarting().Services! with { Asked = ["application server", "unknown"] } };
        var window = Window(plan: plan);
        Assert.Null(await window.Commands.Requests.FillAsync(Request("--service", "application server")));
        Assert.Equal([Server, new ChosenService("unknown", string.Empty)], window.Setup.Services.Chosen);
    }

    [Fact]
    public async Task What_a_window_cannot_do_with_services_is_refused_by_name()
    {
        var plain = Window(administrator: false);
        Assert.Equal("launch.services_need_admin", (await plain.Commands.Requests.FillAsync(Request("--service", "app-db")))?.Key);

        var agreed = Restarting() with { Services = Restarting().Services! with { Agreed = true } };
        var told = await Window(plan: agreed).Commands.Requests.FillAsync(Request("--service", "app-db", "--restart-services"));
        Assert.Equal(("launch.not_taken", true), (told?.Key, told?.Detail.Contains("--restart-services", StringComparison.Ordinal)));

        var joining = FakePlanner.Application with { Target = FakePlanner.Application.Target with { RunningPid = 4321 } };
        told = await Window(plan: joining).Commands.Requests.FillAsync(Request("--attach", "4321"));
        Assert.Equal(("launch.not_taken", true), (told?.Key, told?.Detail.Contains("--attach", StringComparison.Ordinal)));
    }

    [Fact]
    public void A_shortcut_starts_a_program_that_was_to_be_joined_and_says_so()
    {
        var window = Window();
        window.Setup.Join(Running());
        window.Setup.Services.Take([Database]);
        var shortcut = new ShortcutViewModel(window.Setup, FakePlanner.Answering(Restarting()), new ShortcutPlace(@"C:\chrono\ChronoMock.exe", @"C:\", @"C:\", true));

        Assert.True(shortcut.StartsAnew);
        var words = shortcut.Request()!.Words;
        Assert.DoesNotContain("--attach", words);
        Assert.Equal([Application, "--service", "app-db"], words.Take(3));
        Assert.Equal("client.exe + Application database", shortcut.TargetName);

        window.Setup.LeaveTarget();
        var alone = new ShortcutViewModel(window.Setup, FakePlanner.Answering(Restarting()), new ShortcutPlace(@"C:\chrono\ChronoMock.exe", @"C:\", @"C:\", true));
        Assert.StartsWith("Application database - ", alone.Name, StringComparison.Ordinal);
    }
}
