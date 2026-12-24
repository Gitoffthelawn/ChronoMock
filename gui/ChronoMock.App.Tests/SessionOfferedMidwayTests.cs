using ChronoMock.Protocol;

namespace ChronoMock.App.Tests;

/// <summary>
/// A session shortcut offered to a window that is in the middle of something (ADR-35): the result of a session
/// on the screen, or an offer made before it that is still being read. What of a request reaches the form is
/// SessionRequestsTests.
/// </summary>
public sealed class SessionOfferedMidwayTests
{
    private static readonly LaunchRequest Request = new(Background: false, KeepScriptWindow: false, [@"C:\nowhere\app.exe"]);

    /// <summary>The result of the session before stands over the form, so it is left first - or the form would be
    /// filled where nobody sees it, and lose its speed to the one before on the way there.</summary>
    [Fact]
    public async Task A_request_leaves_the_result_that_stands_over_the_form()
    {
        var target = SessionPlan.DefaultTargetPath()!;
        var core = new FakeCoreConnection(
            [FakeCoreConnection.ReadyFor(target)],
            command => command is StartCommand ? [new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true }] : []);
        var session = new SessionViewModel(new InMemorySessionHistoryStore(), connect: core.Connector)
        {
            Planner = FakePlanner.Answering(FakePlanner.Application),
        };
        session.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName == nameof(SessionViewModel.StatusKind) && session.StatusKind == SessionStatusKind.Ended)
            {
                core.End();
            }
        };
        session.Setup.SetTarget(target);
        await session.StartAsync().WaitAsync(TimeSpan.FromSeconds(10), TestContext.Current.CancellationToken);
        Assert.Equal((SessionStatusKind.Ended, 1L), (session.StatusKind, session.Setup.Current.Mode.Rate)); // the premise

        Assert.Null(await session.Commands.Requests.FillAsync(Request));

        Assert.Equal((SessionStatusKind.Idle, 60L), (session.StatusKind, session.Setup.Current.Mode.Rate));
    }

    /// <summary>Two offers are answered in the order they were made, also when the engine is slower about the older
    /// one than the disk about the newer: the form is the newer one's, and what is said under it.</summary>
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task A_request_still_being_read_gives_way_to_a_newer_offer(bool isRefused)
    {
        var answer = new TaskCompletionSource<RunPlan>();
        var session = new SessionViewModel { Planner = new WaitingPlanner(answer.Task) };
        session.Setup.SetTarget(@"C:\apps\newer.exe");
        Refusal? refusal = null;
        var link = new ShortcutTarget(@"C:\tools\ChronoMock.exe", "run app.exe", @"C:\");
        var older = session.Commands.Targets.TakeAsync(
            Task.FromResult(TargetIntake.Offer.OfShortcut(link) with { Session = Request }),
            async (request, isNewest) => refusal = await session.Commands.Requests.FillAsync(request, isNewest));
        Assert.Equal("launch.reading", session.Setup.TargetNoteKey); // the premise: it waits for the engine

        session.Commands.Targets.Take(@"C:\apps\newer.exe"); // the one that is there already, so nothing changes
        if (isRefused)
        {
            answer.SetException(new CalcException("chrono: no", 1));
        }
        else
        {
            answer.SetResult(FakePlanner.Application);
        }

        await older;

        Assert.Null(refusal);
        Assert.Equal((@"C:\apps\newer.exe", 1L), (session.Setup.TargetPath, session.Setup.Current.Mode.Rate));
        Assert.False(session.Setup.HasTargetNote);
    }

    private sealed class WaitingPlanner(Task<RunPlan> answer) : IRunPlanner
    {
        public Task<RunPlan> PlanAsync(IReadOnlyList<string> words, CancellationToken ct = default) => answer;
    }
}
