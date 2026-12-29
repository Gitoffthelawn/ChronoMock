using ChronoMock.App.Calc;
using ChronoMock.Protocol;

namespace ChronoMock.App;

/// <summary>Why something asked for did not happen: the window's sentence, by its translation key, and what the
/// engine or Windows said about it, already as text. The second is empty when the first says it all.</summary>
internal sealed record Refusal(string Key, string Detail = "")
{
    /// <summary>Both, as a dialog shows them.</summary>
    internal string Text(Func<string, string> translate)
        => Detail.Length == 0 ? translate(Key) : translate(Key) + Environment.NewLine + Environment.NewLine + Detail;
}

/// <summary>
/// A session asked for on the command line (<see cref="LaunchRequest"/>), read into the setup form. The engine
/// says what the words come to and the form takes it, so what starts is what the form shows and what the
/// history records - and a form that cannot hold all of it says so instead of starting something else.
/// It fills the form and nothing more (rule 7). Starting is the caller's, for a shortcut that was double-clicked
/// and not for one that was dropped on the window.
/// </summary>
internal sealed class SessionRequests
{
    private const string Reading = "launch.reading";

    private readonly SetupViewModel _setup;
    private readonly Func<IRunPlanner> _planner;
    private readonly Action _leaveResult;
    private readonly Func<string, string> _translate;

    /// <summary>How many requests the engine is being asked about.</summary>
    private int _asked;

    /// <param name="leaveResult">Leaves the result of a session that has ended, which stands over the form.</param>
    internal SessionRequests(
        SetupViewModel setup, Func<IRunPlanner> planner, Action leaveResult, Func<string, string>? translate = null)
    {
        _setup = setup;
        _planner = planner;
        _leaveResult = leaveResult;
        _translate = translate ?? TranslationKeyConverter.Resolve;
    }

    /// <summary>Fill the form from a request. Null when all of it is there and the session may start - or when
    /// <paramref name="isWanted"/>, asked once the engine has answered, says that something newer has taken the
    /// request's place.</summary>
    internal async Task<Refusal?> FillAsync(LaunchRequest request, Func<bool>? isWanted = null)
    {
        ArgumentNullException.ThrowIfNull(request);
        if (request.Unknown is { } unknown)
        {
            return new Refusal("launch.not_taken", unknown);
        }

        _setup.SayOfTarget(Reading);
        var (plan, fault) = await AskAsync(request.Words).ConfigureAwait(true);
        if (isWanted?.Invoke() == false)
        {
            // What is under the target may be about the newer one by now.
            if (_asked == 0 && _setup.TargetNoteKey == Reading)
            {
                _setup.ForgetTargetNote();
            }

            return null;
        }

        if (plan is null)
        {
            return Refuse("launch.refused", fault);
        }

        if (NotForAWindow(plan) is { Length: > 0 } flags)
        {
            return Refuse("launch.not_taken", flags);
        }

        // Somebody was quicker: the form belongs to the session that runs now, and the target is start-only.
        return _setup.IsIdle ? Take(plan, request.KeepScriptWindow) : Refuse("launch.session_running", string.Empty);
    }

    /// <summary>What the engine makes of the words, or what it has against them.</summary>
    private async Task<(RunPlan? Plan, string Fault)> AskAsync(IReadOnlyList<string> words)
    {
        _asked++;
        try
        {
            return (await _planner().PlanAsync(words).ConfigureAwait(true), string.Empty);
        }
        catch (CalcException e)
        {
            return (null, CalcErrorText.DescribeRefusedWords(e.Message, _translate));
        }
        finally
        {
            _asked--;
        }
    }

    private Refusal? Take(RunPlan plan, bool keepScriptWindow)
    {
        // Before the form is filled: leaving the result puts back the speed its session was started at.
        _leaveResult();
        var mode = TimeInputs.Modes.FirstOrDefault(m => m.Rate == Rate(plan.Time));
        var note = _setup.Load(Record(plan, mode, keepScriptWindow));
        if (plan.Time.Moment is null)
        {
            _setup.Moment.SetNow(plan.Time.ZoneBiasMin); // the words name no date, so the session's is now
        }

        if (note.Length > 0)
        {
            return Refuse("launch.not_offered", _translate(note)); // a zone or a speed the lists do not have
        }

        if (plan.Session.ElevatedEmbedded && !_setup.CanReachElevatedEmbedded)
        {
            return Refuse("launch.needs_admin", string.Empty);
        }

        if (_setup.Services.IsOutOfReach)
        {
            return Refuse("launch.services_need_admin", string.Empty);
        }

        _setup.SayOfTarget("setup.from_session_shortcut"); // that the whole form was filled, so only when it was
        return null;
    }

    private Refusal Refuse(string key, string detail)
    {
        _setup.ForgetTargetNote();
        return new Refusal(key, detail);
    }

    /// <summary>The setup the plan describes, in the shape a past session comes back in - the form has one way of
    /// being filled whole, and this is it.</summary>
    private static SessionRecord Record(RunPlan plan, ModeOption? mode, bool keepScriptWindow)
    {
        // 🔴 For a Chromium target the plan says how these two come out there - always off - and not what was
        // asked, and a form showing "leaves embedded pages" would claim a choice nobody made.
        var chromium = plan.Mechanism == RunPlan.Chromium;
        return new SessionRecord
        {
            TargetPath = plan.Target.Path,
            MomentLocal = plan.Time.Moment ?? string.Empty,
            TzBiasMin = plan.Time.ZoneBiasMin,
            Mode = mode?.Mode ?? string.Empty,
            Multiplier = mode?.Multiplier,
            Verdict = string.Empty,
            EndedAtUtc = string.Empty,
            TargetArgs = TargetArguments.Join(plan.Target.Args),
            WorkingFolder = plan.Target.Cwd ?? string.Empty,
            ScaleDuration = plan.Time.ScaleDuration,
            ScaleQpc = plan.Time.ScaleQpc,
            ScaleWaits = plan.Time.ScaleWaits,
            Force = plan.Session.Force,
            Embedded = chromium || plan.Session.Embedded,
            ElevatedEmbedded = plan.Session.ElevatedEmbedded,
            KeepBackgroundTimers = plan.Session.KeepBackgroundTimers,
            GeckoSandboxOff = !plan.Session.GeckoSandbox,
            PowerShell = plan.Target.Script?.Asked ?? TargetSpec.PowerShellAuto,
            AllowScript = plan.Target.Script?.AllowScript ?? false,
            KeepWindow = keepScriptWindow,
            Services = plan.Services is { } services ? [.. services.Asked.Select(asked => Chosen(asked, services.Restarted))] : [],
        };
    }

    /// <summary>A service the words name, as Windows writes it. One that makes no session is not in the plan's
    /// list: it is taken as it was asked for, and Start says what is wrong with it.</summary>
    private static ChosenService Chosen(string asked, IReadOnlyList<RestartedService> restarted)
        => restarted.FirstOrDefault(service => ChosenService.SameName(service.Name, asked) || ChosenService.SameName(service.Title, asked))
            is { } known ? new ChosenService(known.Name, known.Title) : new ChosenService(asked, string.Empty);

    private static long? Rate(PlannedTime time) => time.Mode switch
    {
        "flow" => 1,
        "frozen" => 0,
        _ => time.Multiplier,
    };

    /// <summary>The options of <c>chrono run</c> this window has nothing for, by name. A session without the time
    /// limit or the report that was asked for is not the session that was asked for.</summary>
    private static string NotForAWindow(RunPlan plan) => string.Join(", ", new (bool Asked, string Flag)[]
    {
        (plan.Session.Ticks != 0, "--ticks"),
        (plan.Session.TimeoutSecs is not null, "--timeout"),
        (plan.Session.SetAfter is not null, "--set-after"),
        (plan.Session.JumpAfter is not null, "--jump-after"),
        (plan.Session.Commands, "--commands"),
        (plan.Session.Report is not null, "--report"),
        // A process number means nothing the next time, and the window asks about the services every time.
        (plan.Target.RunningPid is not null, "--attach"),
        (plan.Services is { Agreed: true }, "--restart-services"),
    }.Where(option => option.Asked).Select(option => option.Flag));
}
