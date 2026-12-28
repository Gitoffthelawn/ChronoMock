using System.Windows;
using ChronoMock.Protocol;

namespace ChronoMock.App.Tests;

/// <summary>
/// What a double click on a session shortcut does to the window (ADR-35): it closes by itself only after a
/// session nothing has to be said about, and comes up in every other case.
/// </summary>
public sealed class RequestedRunTests
{
    /// <summary>The sample target, for a session over a core that is not there. See SessionRunTests.</summary>
    private static string Target => SessionPlan.DefaultTargetPath()
        ?? throw new InvalidOperationException("the sample target is not built - build the solution first");

    private static FakeCoreConnection CoreEndingWith(string verdict, params string[] warnings) => new(
        [FakeCoreConnection.ReadyFor(Target)],
        command => command is StartCommand
            ?
            [
                new CoverageEvent { V = ProtocolJson.ProtocolVersion, WarningKeys = warnings },
                new VerdictEvent { V = ProtocolJson.ProtocolVersion, Verdict = verdict, ReasonKey = "verdict.reason." + verdict },
                new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true },
            ]
            : []);

    /// <summary>A window over one whole session, as a double click on a shortcut makes it. Never shown: what is
    /// asked is whether it closed and in which state it was left.</summary>
    private static Task<(bool Closed, WindowState State, string? Told)> Run(
        RunPlan plan, FakeCoreConnection core, bool background, Action<Window>? meanwhile = null)
        => WpfTestHost.RunAsync(async () =>
        {
            var planned = plan with { Target = plan.Target with { Path = Target, Cwd = null, Args = [] } };
            var session = new SessionViewModel(new InMemorySessionHistoryStore(), connect: core.Connector) { Planner = FakePlanner.Answering(planned) };
            session.PropertyChanged += (_, e) =>
            {
                if (e.PropertyName == nameof(SessionViewModel.StatusKind) && session.StatusKind == SessionStatusKind.Ended)
                {
                    core.End(); // a core that has said `ended` exits
                }
            };
            var window = new Window { WindowState = background ? WindowState.Minimized : WindowState.Normal };
            var closed = false;
            window.Closed += (_, _) => closed = true;
            var shell = new FakeShell();

            var run = new RequestedRun(window, session, shell).RunAsync(new LaunchRequest(background, KeepScriptWindow: false, [Target]));
            meanwhile?.Invoke(window);
            await run.WaitAsync(TimeSpan.FromSeconds(10), TestContext.Current.CancellationToken);
            return (closed, window.WindowState, shell.Told);
        });

    [Fact]
    public async Task A_window_in_the_background_closes_after_a_session_with_nothing_to_say()
        => Assert.Equal((true, WindowState.Minimized, null), await Run(FakePlanner.Application, CoreEndingWith("works"), background: true));

    [Fact]
    public async Task A_window_that_was_not_asked_to_keep_away_stays()
        => Assert.Equal((false, WindowState.Normal, null), await Run(FakePlanner.Application, CoreEndingWith("works"), background: false));

    /// <summary>Rule 6: whatever takes away from the session's result, went wrong or was left behind is said, so the
    /// window comes up with it - for a warning this window has never heard of as well.</summary>
    [Theory]
    [InlineData("partial")]
    [InlineData("fails")]
    [InlineData("undetermined")]
    [InlineData("works", "coverage.session_clock_never_read")]
    [InlineData("works", "runtime.dotnet_stopwatch_qpc", "session.target_crashed")]
    [InlineData("works", "embedded.policy_value_left")]
    [InlineData("works", "session.added_later")]
    public async Task A_window_in_the_background_comes_up_when_there_is_something_to_say(string verdict, params string[] warnings)
        => Assert.Equal((false, WindowState.Normal, null), await Run(FakePlanner.Application, CoreEndingWith(verdict, warnings), background: true));

    /// <summary>What only explains how such an application runs is the same at every start: a window that came up for
    /// it would come up after every session of every .NET application.</summary>
    [Fact]
    public async Task A_window_in_the_background_closes_over_warnings_that_only_explain()
    {
        Assert.All(SessionResult.WarningsThatOnlyExplain, key => Assert.NotEqual(key, TranslationKeyConverter.Resolve(key)));
        Assert.Empty(SessionResult.WarningsThatOnlyExplain.Intersect(SessionResult.WarningsThatUndoEvidence));

        Assert.Equal(
            (true, WindowState.Minimized, null),
            await Run(FakePlanner.Application, CoreEndingWith("works", SessionResult.WarningsThatOnlyExplain), background: true));
    }

    /// <summary>What an ordinary .NET program raises with the form as it comes, and an ordinary window program at a
    /// high speed (measured 2026-12-25). With one of these missing from the list, no shortcut would ever close its
    /// window by itself.</summary>
    [Theory]
    [InlineData("wait.object_waits_not_scaled", "coverage.channel_installed_late", "runtime.dotnet_stopwatch_qpc")]
    [InlineData("coverage.channel_installed_late", "timer.interval_floored", "wait.timeout_collapsed")]
    public async Task A_window_in_the_background_closes_after_an_ordinary_program(params string[] warnings)
        => Assert.Equal(
            (true, WindowState.Minimized, null),
            await Run(FakePlanner.Application, CoreEndingWith("works", warnings), background: true));

    [Fact]
    public async Task A_window_somebody_opened_meanwhile_stays_open()
        => Assert.Equal(
            (false, WindowState.Normal, null),
            await Run(FakePlanner.Application, CoreEndingWith("works"), background: true, w => w.WindowState = WindowState.Normal));

    [Fact]
    public async Task A_refusal_brings_the_window_up_and_starts_nothing()
    {
        var core = CoreEndingWith("works");
        Assert.Equal((false, WindowState.Normal, "launch.not_taken"), await Run(FakePlanner.Script, core, background: true));
        Assert.Null(core.ConnectedTo);
    }
}
