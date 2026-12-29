using System.Text.Json;
using ChronoMock.Protocol;

namespace ChronoMock.App.Tests;

/// <summary>
/// A session asked for in words (ADR-35), over an engine whose answer the test chooses: what of it reaches the
/// form and what is refused out loud. What the window does about it is RequestedRunTests.
/// </summary>
public sealed class SessionRequestsTests
{
    private static LaunchRequest Request(bool background = false, bool keepScriptWindow = false)
        => new(background, keepScriptWindow, [@"C:\nowhere\app.exe"]);

    private static async Task<(SessionViewModel Session, Refusal? Refusal)> FilledFrom(RunPlan plan, bool elevated = false, bool keepScriptWindow = false)
    {
        var session = new SessionViewModel(new InMemorySessionHistoryStore(), canReachElevated: elevated) { Planner = FakePlanner.Answering(plan) };
        return (session, await session.Commands.Requests.FillAsync(Request(keepScriptWindow: keepScriptWindow)));
    }

    [Fact]
    public async Task Everything_the_engine_read_is_in_the_form()
    {
        var (session, refusal) = await FilledFrom(FakePlanner.Application);

        Assert.Null(refusal);
        var form = session.Setup.Current;
        Assert.Equal((@"C:\nowhere\app.exe", "--level \"3 and 4\"", @"C:\nowhere\data"), (form.TargetPath, form.TargetArgs, form.WorkingFolder));
        Assert.Equal(("2038-01-19T03:14:07", -120, 60L), (form.Moment, form.Zone.BiasMinutes, form.Mode.Rate));
        Assert.Equal((true, false, true, false), (form.ScaleDuration, form.ScaleQpc, form.Force, form.ReachEmbedded));
        Assert.True(form.ScaleWaits);
        Assert.Equal((false, false), (form.KeepBackgroundTimers, form.GeckoSandboxOff));
        Assert.Equal(ScriptStart.None, form.Script);
    }

    [Fact]
    public async Task A_scripts_options_are_in_the_form_with_the_windows_own_one()
    {
        var plan = FakePlanner.Script;
        var (session, refusal) = await FilledFrom(
            plan with { Session = plan.Session with { Ticks = 0, TimeoutSecs = null } }, keepScriptWindow: true);

        Assert.Null(refusal);
        var form = session.Setup.Current;
        Assert.Equal((300, 0L), (form.Zone.BiasMinutes, form.Mode.Rate));
        Assert.Equal((true, true, true, true), (form.ScaleQpc, form.KeepBackgroundTimers, form.GeckoSandboxOff, form.ReachEmbedded));
        Assert.Equal(new ScriptStart(TargetSpec.PowerShellFive, Allow: true, KeepWindow: true), form.Script);
    }

    /// <summary>The words of a form, asked again, are the words it was filled from: nothing is lost on the way
    /// through the form, whichever half of the options is on.</summary>
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task A_form_filled_from_words_says_the_same_words(bool script)
    {
        var plan = script ? FakePlanner.Script : FakePlanner.Application;
        var (session, _) = await FilledFrom(plan with { Session = plan.Session with { Ticks = 0, TimeoutSecs = null } });

        var words = SessionWords.For(session.Setup.Current, StartMoment.Fixed(session.Setup.Current.Moment));

        // As dry_run.rs asked for the two recorded plans, in this window's order.
        Assert.Equal(
            script
                ? [@"C:\nowhere\script.ps1", "--at", "2030-06-01T12:00:00", "--zone", "-05:00", "--mode", "frozen", "--scale-qpc",
                    "--keep-background-timers", "--no-gecko-sandbox", "--allow-script", "--powershell", "5"]
                : [@"C:\nowhere\app.exe", "--at", "2038-01-19T03:14:07", "--zone", "+02:00", "--mode", "x60", "--scale-duration",
                    "--scale-waits", "--force", "--no-embedded", "--cwd", @"C:\nowhere\data", "--args", "--level \"3 and 4\""],
            words);
    }

    /// <summary>For a Chromium application the plan states how the options of an embedded web engine come out
    /// there, which is off, whatever was asked. The form must not show that as a choice somebody made.</summary>
    [Fact]
    public async Task A_chromium_plan_leaves_the_embedded_option_as_the_form_has_it()
    {
        var plan = FakePlanner.Application;
        Assert.False(plan.Session.Embedded); // the premise

        var (session, refusal) = await FilledFrom(plan with { Mechanism = RunPlan.Chromium });

        Assert.Null(refusal);
        Assert.True(session.Setup.Current.ReachEmbedded);
    }

    [Fact]
    public async Task Words_without_a_date_start_from_now()
    {
        var plan = FakePlanner.Application;
        var before = DateTime.UtcNow.AddHours(2).AddMinutes(-1);
        var (session, refusal) = await FilledFrom(plan with { Time = plan.Time with { Moment = null } });

        Assert.Null(refusal);
        var filled = DateTime.Parse(session.Setup.Current.Moment, System.Globalization.CultureInfo.InvariantCulture);
        Assert.InRange(filled, before, before.AddMinutes(3));
    }

    public static TheoryData<string> LimitsNoWindowHas => ["--ticks", "--timeout", "--set-after", "--jump-after", "--commands", "--report"];

    /// <summary>A session without the limit or the report that was asked for is not the session that was asked
    /// for, so each is refused by its name and the form stays as it was.</summary>
    [Theory]
    [MemberData(nameof(LimitsNoWindowHas))]
    public async Task An_option_only_the_command_line_has_is_refused_by_name(string flag)
    {
        var plan = FakePlanner.Application;
        var something = JsonDocument.Parse("{}").RootElement;
        var asked = flag switch
        {
            "--ticks" => plan.Session with { Ticks = 3 },
            "--timeout" => plan.Session with { TimeoutSecs = 90 },
            "--set-after" => plan.Session with { SetAfter = something },
            "--jump-after" => plan.Session with { JumpAfter = something },
            "--commands" => plan.Session with { Commands = true },
            _ => plan.Session with { Report = @"C:\r.json" },
        };

        var (session, refusal) = await FilledFrom(plan with { Session = asked });

        Assert.Equal(new Refusal("launch.not_taken", flag), refusal);
        Assert.Null(session.Setup.TargetPath);
        Assert.False(session.Setup.HasTargetNote);
    }

    [Fact]
    public async Task What_the_engine_refuses_is_said_in_its_words_without_the_page_of_usage()
    {
        var session = new SessionViewModel { Planner = FakePlanner.Refusing("--mode 'x0' is not a speed") };

        var refusal = await session.Commands.Requests.FillAsync(Request());

        Assert.Equal(new Refusal("launch.refused", "--mode 'x0' is not a speed"), refusal);
        Assert.False(session.Setup.HasTargetNote);
    }

    /// <summary>A zone and a speed the engine takes and this window's lists do not have: the rest is filled in, the
    /// field in question keeps its value, and nothing is to start.</summary>
    [Fact]
    public async Task A_zone_or_a_speed_the_lists_do_not_have_is_said()
    {
        var plan = FakePlanner.Application;

        var (session, refusal) = await FilledFrom(plan with { Time = plan.Time with { ZoneBiasMin = -345, Multiplier = 7 } });

        Assert.Equal("launch.not_offered", refusal?.Key);
        Assert.Equal(TranslationKeyConverter.Resolve("history.load_zone_and_mode_missing"), refusal!.Detail);
        Assert.Equal(@"C:\nowhere\app.exe", session.Setup.TargetPath);
        Assert.False(session.Setup.HasTargetNote); // not that the whole form was filled in
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task Pages_of_an_elevated_application_need_an_elevated_window(bool elevated)
    {
        var plan = FakePlanner.Application;

        var (session, refusal) = await FilledFrom(
            plan with { Session = plan.Session with { Embedded = true, ElevatedEmbedded = true } }, elevated);

        Assert.Equal(elevated ? null : new Refusal("launch.needs_admin"), refusal);
        Assert.Equal(elevated, session.Setup.Current.ReachElevated);
        Assert.Equal(elevated ? "setup.from_session_shortcut" : string.Empty, session.Setup.TargetNoteKey);
    }

    [Fact]
    public async Task An_option_of_the_window_nobody_knows_is_refused_before_the_engine_is_asked()
    {
        var planner = FakePlanner.Answering(FakePlanner.Application);
        var session = new SessionViewModel { Planner = planner };

        var refusal = await session.Commands.Requests.FillAsync(LaunchRequest.Parse(["--minimised", "run", "app.exe"], @"C:\")!);

        Assert.Equal(new Refusal("launch.not_taken", "--minimised"), refusal);
        Assert.Empty(planner.Asked);
    }

    /// <summary>
    /// Every field the engine writes is read by the window or stands here with the reason it is not. An option
    /// added to <c>chrono run</c> shows up in the plan as a new field, and a window that passed over it would
    /// start a session other than the one the shortcut asks for.
    /// </summary>
    [Fact]
    public void Every_field_of_a_plan_is_read_or_left_alone_for_a_reason()
    {
        string[] whatItComesTo = // not what was asked for: the window's own session works these out again
        [
            "core_bitness", "session.elevated_embedded_value", "started", "target.program", "target.resolved",
            "target.script.powershell", "target.script.program", "target.script.refusal", "target.state",
            "target_bitness", "warnings",
        ];
        string[] whereItCameFrom = // the moment and the zone themselves are read
            ["origin.at", "origin.kind", "origin.parameters", "origin.preset", "time.zone_from_flag"];
        string[] whatTheWindowCannotChooseYet = // a running program and Windows services
        [
            "services", "services.agreed", "services.asked", "services.left_out", "services.refusal.detail",
            "services.refusal.goes_in_with", "services.refusal.key", "services.restarted", "target.running_pid",
        ];

        var written = FakePlanner.Written();
        var read = written.Select(plan => JsonSerializer.Serialize(RunPlanClient.Parse(plan)));

        Assert.Equal(
            whatItComesTo.Concat(whereItCameFrom).Concat(whatTheWindowCannotChooseYet).Order(StringComparer.Ordinal),
            written.SelectMany(FieldsOf).Except(read.SelectMany(FieldsOf)).Order(StringComparer.Ordinal));

        static IEnumerable<string> FieldsOf(string plan)
        {
            using var document = JsonDocument.Parse(plan);
            return [.. Under(document.RootElement, string.Empty)];
        }

        static IEnumerable<string> Under(JsonElement value, string path) => value.ValueKind == JsonValueKind.Object
            ? value.EnumerateObject().SelectMany(field => Under(field.Value, path.Length == 0 ? field.Name : $"{path}.{field.Name}"))
            : [path];
    }

    [Fact]
    public void The_plan_the_window_reads_is_the_one_the_engine_writes()
    {
        Assert.Equal(RunPlan.SupportedSchema, FakePlanner.Application.Schema);
        Assert.Throws<CalcException>(() => RunPlanClient.Parse("{\"schema\":\"chronomock.plan/2\"}"));
        Assert.Throws<CalcException>(() => RunPlanClient.Parse("{\"schema\":\"chronomock.plan/1\"}"));
        Assert.Throws<CalcException>(() => RunPlanClient.Parse("not a plan"));
    }
}
