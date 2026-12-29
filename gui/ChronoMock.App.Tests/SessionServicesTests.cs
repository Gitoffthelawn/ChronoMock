using ChronoMock.Protocol;
using static ChronoMock.App.Tests.ServiceSamples;
using static ChronoMock.App.Tests.ServiceStates;

namespace ChronoMock.App.Tests;

/// <summary>
/// A session with Windows services, and one that joins a program which runs already (ADR-40), from Start to the
/// record: what is asked before anything is stopped, what the core is told, and what is said about it afterwards.
/// </summary>
public sealed class SessionServicesTests
{
    private static readonly TimeSpan Limit = TimeSpan.FromSeconds(10);

    private static CancellationToken Ct => TestContext.Current.CancellationToken;

    /// <summary>The sentences are read from the application's texts, and there is an application once the host
    /// runs.</summary>
    public SessionServicesTests() => WpfTestHost.Invoke(() => 0);

    /// <summary>Start, and end the core's stream once the session has its <c>ended</c>, as a core that exits
    /// does.</summary>
    private static async Task RunToItsEndAsync(SessionViewModel window, FakeCoreConnection core)
    {
        var run = window.StartAsync();
        var clock = System.Diagnostics.Stopwatch.StartNew();
        while (window.StatusKind != SessionStatusKind.Ended && clock.Elapsed < Limit)
        {
            await Task.Delay(10, Ct);
        }

        core.End();
        await run.WaitAsync(Limit, Ct);
    }

    // ---- the question -------------------------------------------------------------------------------------------

    [Fact]
    public async Task Nothing_starts_before_somebody_has_seen_every_service_and_said_yes()
    {
        var core = new FakeCoreConnection([Ready("x64")]);
        var shell = new FakeShell { ConfirmResult = false };
        var window = Window(shell, core: core);
        window.Setup.Services.Take([Database]);
        await window.StartAsync().WaitAsync(Limit, Ct);

        Assert.True(shell.WasAsked);
        foreach (var name in new[] { "app-db", "app-server", "app-web", "license" })
        {
            Assert.Contains(name, shell.Question, StringComparison.Ordinal);
        }

        Assert.Null(core.ConnectedTo);
        Assert.True(window.IsIdle);
    }

    [Theory]
    [InlineData("service.protected", "a chosen one")]
    [InlineData("service.chromium", null)]
    public async Task Services_that_make_no_session_are_refused_in_words_and_nobody_is_asked(string key, string? detail)
    {
        var refused = FakePlanner.Services with
        {
            Services = new PlannedServices(["app-db"], false, [], [], new ServicesRefusal(key, detail, "app-server")),
        };
        var shell = new FakeShell { ConfirmResult = true };
        var window = Window(shell, refused);
        window.Setup.Services.Take([Database]);
        await window.StartAsync().WaitAsync(Limit, Ct);

        Assert.False(shell.WasAsked);
        Assert.Equal("services.refused", shell.Told);
        Assert.Contains(TranslationKeyConverter.Resolve(key), shell.Detail, StringComparison.Ordinal);
        Assert.Contains("app-server", shell.Detail, StringComparison.Ordinal);
    }

    /// <summary>The question stands while the program can still be closed, the form cannot be changed under it, and an
    /// engine that takes its time is the one place where both can.</summary>
    [Fact]
    public async Task A_form_that_changed_while_the_restart_was_worked_out_starts_nothing()
    {
        var core = new FakeCoreConnection([Ready("x64")]);
        SessionViewModel? window = null;
        window = new SessionViewModel(new InMemorySessionHistoryStore(), canReachElevated: true, connect: core.Connector)
        {
            Planner = new FakePlanner(_ =>
            {
                window!.Setup.Services.Take([]); // taken off meanwhile, so there is nothing left to start
                return Restarting();
            }),
        };
        window.Commands.AttachShell(new FakeShell { ConfirmResult = true });
        window.Setup.Services.Take([Database]);
        await window.StartAsync().WaitAsync(Limit, Ct);
        Assert.Null(core.ConnectedTo);
    }

    /// <summary>The yes is for the form that was read out. One with another date in it gets a question of its
    /// own, and that date is the one the core is told.</summary>
    [Fact]
    public async Task A_form_that_changed_to_another_session_meanwhile_is_asked_about_again()
    {
        var core = new FakeCoreConnection([Ready("x64")]);
        SessionViewModel? window = null;
        var planned = new List<string>();
        window = new SessionViewModel(new InMemorySessionHistoryStore(), canReachElevated: true, connect: core.Connector)
        {
            Planner = new FakePlanner(words =>
            {
                planned.Add(string.Join(' ', words));
                window!.Setup.Moment.DateText = "2031-05-06";
                return Restarting();
            }),
        };
        window.Commands.AttachShell(new FakeShell { ConfirmResult = true });
        window.Setup.Services.Take([Database]);
        var run = window.StartAsync();
        core.End();
        await run.WaitAsync(Limit, Ct);

        Assert.Equal((2, false, true), (planned.Count, planned[0].Contains("2031-05-06", StringComparison.Ordinal), planned[1].Contains("2031-05-06", StringComparison.Ordinal)));
        Assert.StartsWith("2031-05-06", core.Sent.OfType<StartCommand>().Single().Time.Moment.Local, StringComparison.Ordinal);
    }

    // ---- the session --------------------------------------------------------------------------------------------


    private static StateEvent Clocks => new()
    {
        V = ProtocolJson.ProtocolVersion,
        Fake = new Clock { Wall = "2038-01-19T03:14:08" },
        Real = new Clock { Wall = "2026-12-29T10:00:01" },
        Multiplier = 1,
        ElapsedRealMs = 1000,
        ElapsedFakeMs = 1000,
    };

    private static ReadyEvent Ready(string bitness) => new()
    {
        V = ProtocolJson.ProtocolVersion,
        Protocol = ProtocolJson.ProtocolVersion,
        CoreVersion = "0.0.0-test",
        Bitness = bitness,
    };

    [Fact]
    public async Task A_session_of_services_runs_from_the_question_to_its_record()
    {
        var store = new InMemorySessionHistoryStore();
        var core = new FakeCoreConnection(
            [Ready("x86")],
            command => command is StartCommand
                ?
                [
                    News("stopping", Database, waited: 6200), News("starting", Database), News("on_clock", Database, pid: 77),
                    Clocks,
                    new VerdictEvent { V = ProtocolJson.ProtocolVersion, Verdict = "works", ReasonKey = "verdict.reason.works" },
                    News("starting_again", Database), News("not_started", Database, reason: "service.took_too_long"),
                    new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true },
                ]
                : []);
        var window = Window(plan: Restarting("x86"), core: core, store: store);
        window.Setup.Services.Take([Database]);
        await RunToItsEndAsync(window, core);

        // The core the engine worked out leads it, and it is told everything that was agreed to.
        Assert.Equal(AppPaths.SubstitutionCores.CoreFor(PeReader.Machine.X86), core.ConnectedTo);
        var start = Assert.IsType<StartCommand>(core.Sent[0]);
        Assert.Equal(["app-db"], start.Services!.Chosen);
        Assert.Equal(["app-db", "app-server", "app-web"], start.Services.Agreed);

        Assert.False(window.ServiceNews.HasProgress, "the session is over, so nothing is under way");
        Assert.Equal(2, window.ServiceNews.Rows.Count);
        Assert.Contains("77", window.ServiceNews.Rows[0], StringComparison.Ordinal);
        Assert.Contains(TranslationKeyConverter.Resolve("service.took_too_long"), window.ServiceNews.Rows[1], StringComparison.Ordinal);
        Assert.False(window.EndedWithNothingToSay, "a service that did not come back is something to say");

        var summary = window.BuildSummary(TranslationKeyConverter.Resolve);
        Assert.Contains("Application database (app-db)", summary, StringComparison.Ordinal);
        Assert.DoesNotContain(TranslationKeyConverter.Resolve("report.target") + ":", summary, StringComparison.Ordinal);
        var record = Assert.Single(store.Load());
        Assert.Equal((string.Empty, "Application database"), (record.TargetPath, record.TargetName));
        Assert.Equal([Database], record.Services);

        window.BeginNewSession();
        Assert.False(window.ServiceNews.HasRows);
        Assert.Equal([Database], window.Setup.Services.Chosen);
    }

    [Fact]
    public void A_step_that_takes_long_says_which_service_it_is_at_and_for_how_long()
    {
        var news = new ServiceNewsViewModel(new SessionResult());
        news.Fold(News("stopping", Server));
        Assert.Contains("Application server (app-server)", news.Progress, StringComparison.Ordinal);
        news.Fold(News("stopping", Server, waited: 9100));
        Assert.Contains("9 s", news.Progress, StringComparison.Ordinal);
        news.Fold(News("on_clock", Server, pid: 5, late: 40));
        Assert.False(news.HasProgress);
        Assert.Contains("40 ms", Assert.Single(news.Rows), StringComparison.Ordinal);
    }

    /// <summary>What a service did is worth opening a window for unless it went on the clock and came back.</summary>
    [Theory]
    [InlineData("on_clock", null, false)]
    [InlineData("on_clock", 12L, true)]
    [InlineData("stopped", null, true)]
    [InlineData("off_clock", null, true)]
    [InlineData("not_stopped", null, true)]
    [InlineData("not_started", null, true)]
    public void News_that_is_not_as_it_should_be_is_reported(string news, long? late, bool reported)
    {
        var result = new SessionResult();
        new ServiceNewsViewModel(result).Fold(News(news, Server, pid: 5, late: late));
        Assert.Equal(reported, result.HasSomethingToReport);
    }

    /// <summary>Every news of the engine has words here, so none is shown by its key.</summary>
    [Fact]
    public void Every_news_of_the_engine_has_words()
    {
        foreach (var step in new[] { "stopping", "starting", "starting_again" })
        {
            Assert.True(ServiceNewsViewModel.IsStep(News(step, Server)));
            Assert.NotEqual("services.step_" + step, TranslationKeyConverter.Resolve("services.step_" + step));
        }

        foreach (var news in new[] { "on_clock", "stopped", "off_clock", "failed", "not_stopped", "not_started" })
        {
            Assert.False(ServiceNewsViewModel.IsStep(News(news, Server)));
            Assert.NotEqual("services.news_" + news, TranslationKeyConverter.Resolve("services.news_" + news));
        }
    }

    // ---- after the session --------------------------------------------------------------------------------------

    /// <summary>What the first session left in a program keeps a second one out of it, so the form does not offer
    /// what would be refused.</summary>
    [Fact]
    public async Task After_a_session_that_joined_a_program_the_form_starts_it_and_says_why()
    {
        var store = new InMemorySessionHistoryStore();
        var joined = new CoverageEvent { V = ProtocolJson.ProtocolVersion, Pid = 4321 };
        var core = new FakeCoreConnection(
            [Ready("x64")], command => command is StartCommand ? [joined, Clocks, new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true }] : []);
        var window = Window(core: core, store: store);
        window.Setup.Join(Running());
        await RunToItsEndAsync(window, core);
        Assert.Equal(4321u, Assert.IsType<StartCommand>(core.Sent[0]).Target.Running?.Pid);

        window.BeginNewSession();
        Assert.Equal((false, "setup.joined_before"), (window.Setup.IsJoining, window.Setup.TargetNoteKey));

        var record = Assert.Single(store.Load());
        Assert.True(record.Joined);
        window.LoadFromHistory(record);
        Assert.Equal((false, "setup.was_joined"), (window.Setup.IsJoining, window.Setup.TargetNoteKey));
        Assert.Equal(Application, window.Setup.Current.TargetPath);
    }

    /// <summary>A program that would not let the session in has nothing of it, so it can still be joined and the
    /// form does not say otherwise.</summary>
    [Fact]
    public async Task After_a_session_that_never_got_into_a_program_the_form_still_joins_it()
    {
        var refused = new ErrorEvent { V = ProtocolJson.ProtocolVersion, Id = 1, Key = "attach.not_allowed", Origin = "core" };
        var core = new FakeCoreConnection(
            [Ready("x64")], command => command is StartCommand ? [refused, new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true }] : []);
        var window = Window(core: core);
        window.Setup.Join(Running());
        var run = window.StartAsync();
        var clock = System.Diagnostics.Stopwatch.StartNew();
        while (window.StatusKind != SessionStatusKind.Error && clock.Elapsed < Limit)
        {
            await Task.Delay(10, Ct);
        }

        core.End();
        await run.WaitAsync(Limit, Ct);
        Assert.Equal("attach.not_allowed", window.StatusKey);

        window.BeginNewSession();
        Assert.True(window.Setup.IsJoining);
        Assert.NotEqual("setup.joined_before", window.Setup.TargetNoteKey);
    }

    [Fact]
    public void A_past_session_of_services_fills_the_form_without_an_application()
    {
        var window = Window();
        window.Setup.SetTarget(Application);
        window.LoadFromHistory(new SessionRecord
        {
            TargetPath = string.Empty,
            MomentLocal = "2038-01-19T03:14:07",
            Mode = "flow",
            Verdict = "works",
            EndedAtUtc = "2026-12-29T10:00:00Z",
            Services = [Database, Server],
        });

        Assert.False(window.Setup.HasTarget);
        Assert.Equal([Database, Server], window.Setup.Services.Chosen);
        Assert.True(window.Setup.CanStart);
    }
}
