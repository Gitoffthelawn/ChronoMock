using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using ChronoMock.App;
using ChronoMock.Protocol;

namespace ChronoMock.App.Tests;

/// <summary>
/// What the result phase leads with, and what hangs under it, for each way a session can end. Pure over the
/// view model - no window, no core - because the headline is a decision and a decision is tested as one.
/// </summary>
public class ResultPhaseModelTests
{
    [Fact]
    public void A_session_that_worked_leads_with_its_verdict_and_the_core_s_reason_for_it()
    {
        var vm = PhaseStates.ResultWorks();

        Assert.Equal("verdict.works", vm.Result.HeadlineKey);
        Assert.Equal(VerdictKind.Works, vm.Result.Kind);
        // Unlike the footer chip, the result explains a clean works too.
        Assert.True(vm.Result.HasReason);
        Assert.False(vm.Audit.ExplainsVerdict);
        Assert.Equal("session.family_covered", vm.Result.VerdictReasonKey);
        Assert.False(vm.Result.HasMeaning);
        Assert.True(vm.Result.HasEnding);
        Assert.True(vm.Result.HasTiming);
        Assert.False(vm.Result.HasVanishReason);
    }

    /// <summary>
    /// A works session that proves nothing about time (R5-D3) says so under its reason: the warnings that put
    /// the unreliable banner on the copied summary stand on the card, not only folded in the audit behind a
    /// count. The headline stays Works, as the CLI's verdict does.
    /// </summary>
    [Fact]
    public void A_works_session_that_proves_nothing_about_time_says_so_under_its_reason()
    {
        var vm = PhaseStates.ResultWorksButNotEvidence();

        Assert.Equal("verdict.works", vm.Result.HeadlineKey);
        Assert.Equal(VerdictKind.Works, vm.Result.Kind);
        Assert.True(vm.Result.HasEvidenceCaveats);
        Assert.Equal(
            ["coverage.session_clock_never_read", "runtime.go_wall_clock_unreachable"],
            vm.Result.EvidenceCaveats);
        // Every caveat is a warning the audit lists too - the card repeats, it does not invent.
        Assert.All(vm.Result.EvidenceCaveats, key => Assert.Contains(key, vm.Audit.Warnings));
    }

    /// <summary>The caveats are for a works headline alone: any other warning leaves a works card as it was,
    /// and a partial verdict has its meaning line and an open audit to say what went wrong.</summary>
    [Fact]
    public void The_caveats_stand_only_under_a_works_headline_and_only_for_the_warnings_that_undo_evidence()
    {
        var clean = PhaseStates.ResultWorks();
        Assert.True(clean.Audit.HasWarnings);
        Assert.False(clean.Result.HasEvidenceCaveats);
        Assert.Empty(clean.Result.EvidenceCaveats);

        var partial = PhaseStates.ResultPartialButNotEvidence();
        Assert.Contains("runtime.go_wall_clock_unreachable", partial.Audit.Warnings);
        Assert.False(partial.Result.HasEvidenceCaveats);
        Assert.True(partial.Result.HasMeaning);
        Assert.True(partial.Audit.StartsOpen);
    }

    [Fact]
    public void A_partial_session_explains_itself_twice_under_the_headline_and_not_in_the_audit()
    {
        var vm = PhaseStates.ResultPartial();

        Assert.Equal("verdict.partial", vm.Result.HeadlineKey);
        Assert.True(vm.Result.HasReason);
        Assert.True(vm.Result.HasMeaning);
        // The audit block gives the reasoning up once the session is over - it stands under the headline.
        Assert.False(vm.Audit.ExplainsVerdict);
        Assert.False(vm.Audit.ExplainsMeaning);
    }

    [Fact]
    public void The_audit_explains_the_verdict_only_while_the_session_runs()
    {
        var vm = SessionStates.Running();
        vm.Apply(new VerdictEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Verdict = "partial",
            ReasonKey = "coverage.time_channels_partial",
            RefuseStart = false,
        });

        Assert.True(vm.Audit.ExplainsVerdict);
        Assert.True(vm.Audit.ExplainsMeaning);

        vm.Apply(new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true });

        Assert.False(vm.Audit.ExplainsVerdict);
        Assert.False(vm.Audit.ExplainsMeaning);
        Assert.True(vm.Result.HasReason);
    }

    [Fact]
    public void A_target_that_vanished_leads_with_did_not_take_effect_whatever_the_verdict_said()
    {
        var vm = PhaseStates.ResultVanished();
        // The first blink can carry a verdict of its own - the summary already overrides it, and so does this.
        vm.Apply(new VerdictEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Verdict = "works",
            ReasonKey = "coverage.time_channels_covered",
            RefuseStart = false,
        });

        Assert.Equal("result.headline_did_not_take_effect", vm.Result.HeadlineKey);
        Assert.Equal(VerdictKind.Fails, vm.Result.Kind);
        Assert.False(vm.Result.HasReason);
        Assert.False(vm.Result.HasMeaning);
        // The headline is the status, so the status line gives way to how long the target lived.
        Assert.False(vm.Result.HasEnding);
        Assert.True(vm.Result.HasVanishReason);
        Assert.Equal("target.single_instance_suspected", vm.Result.VanishReasonKey);
        Assert.Equal(180, vm.Result.LivedMs);
        Assert.False(vm.Result.HasTiming);
        // The core reported what it saw in the guard window, so the audit is there and no sentence denies it.
        Assert.True(vm.Audit.CoverageKnown);
        Assert.False(vm.Audit.NeverArrived);
        Assert.False(vm.Audit.NeverStarted);
    }

    [Fact]
    public void A_start_that_failed_before_any_heartbeat_leads_with_did_not_start()
    {
        var vm = PhaseStates.ResultNotStarted();

        Assert.Equal("result.headline_did_not_start", vm.Result.HeadlineKey);
        Assert.Equal(VerdictKind.Fails, vm.Result.Kind);
        Assert.True(vm.Result.HasEnding); // the status line is the error itself
        Assert.False(vm.Result.HasTiming);
        Assert.True(vm.Audit.NeverStarted);
        Assert.False(vm.Audit.NeverArrived);
        Assert.True(vm.Result.HasDiagnostics);
    }

    [Fact]
    public void An_error_after_the_first_heartbeat_keeps_the_verdict_and_says_the_audit_never_came()
    {
        var vm = SessionStates.Running();
        vm.Apply(new VerdictEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Verdict = "works",
            ReasonKey = "coverage.time_channels_covered",
            RefuseStart = false,
        });
        // Unsolicited (no id), so not an in-flight rejection: a fatal error that ends the session.
        vm.Apply(new ErrorEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Id = null,
            Code = 3,
            Key = "session.control_failed",
            Origin = "core",
        });

        Assert.Equal(SessionStatusKind.Error, vm.StatusKind);
        Assert.Equal("verdict.works", vm.Result.HeadlineKey);
        Assert.Equal(VerdictKind.Works, vm.Result.Kind);
        Assert.True(vm.Result.HasTiming);
        Assert.False(vm.Audit.NeverStarted);
        Assert.True(vm.Audit.NeverArrived);
    }

    [Fact]
    public void A_refusal_leads_with_fails_and_keeps_the_audit_the_core_sent_first()
    {
        var vm = PhaseStates.ResultRefused();

        Assert.Equal("verdict.fails", vm.Result.HeadlineKey);
        Assert.Equal(VerdictKind.Fails, vm.Result.Kind);
        Assert.True(vm.Result.HasReason);
        Assert.True(vm.Result.HasMeaning);
        Assert.True(vm.Result.HasEnding);
        Assert.False(vm.Result.HasTiming);
        Assert.True(vm.Audit.CoverageKnown);
        Assert.False(vm.Audit.NeverArrived);
        Assert.False(vm.Audit.NeverStarted);
        Assert.True(vm.Result.HasDiagnosticsSaved);
    }

    [Fact]
    public void The_audit_opens_itself_when_the_verdict_is_worse_than_works()
    {
        // Works has nothing to worry the reader - folded. Partial and fails answer "which clocks" - open.
        Assert.False(PhaseStates.ResultWorks().Audit.StartsOpen);
        Assert.True(PhaseStates.ResultPartial().Audit.StartsOpen);
        Assert.True(PhaseStates.ResultRefused().Audit.StartsOpen);
        // A vanish and a failed start carry no verdict, so the section stays folded and their own sentence stands.
        Assert.False(PhaseStates.ResultVanished().Audit.StartsOpen);
        Assert.False(PhaseStates.ResultNotStarted().Audit.StartsOpen);
    }

    [Fact]
    public void A_session_over_without_a_verdict_leads_with_no_verdict()
    {
        var vm = SessionStates.Running();
        vm.Apply(new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true });

        Assert.Equal("result.headline_no_verdict", vm.Result.HeadlineKey);
        Assert.Equal(VerdictKind.Undetermined, vm.Result.Kind);
        Assert.False(vm.Result.HasReason);
    }

    [Fact]
    public void The_fake_end_fact_prefers_the_end_timing_over_the_last_heartbeat()
    {
        var vm = PhaseStates.ResultWorks();

        // The last heartbeat said 04:15:06, the end report 04:15:07 - the report wins, the format matches the
        // contract sentence, and the zone is spelled out.
        Assert.Contains("04:15:07", vm.FakeEndPreview, StringComparison.Ordinal);
        Assert.Contains("(UTC+02:00)", vm.FakeEndPreview, StringComparison.Ordinal);
        Assert.DoesNotContain("04:15:06", vm.FakeEndPreview, StringComparison.Ordinal);
        Assert.Contains("2038", vm.FakeEndPreview, StringComparison.Ordinal);
    }

    [Fact]
    public void The_fake_end_fact_falls_back_to_the_heartbeat_when_no_end_timing_came()
    {
        var vm = SessionStates.Running(); // one heartbeat at 03:14:07, no end report
        vm.Apply(new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true });

        Assert.Contains("03:14:07", vm.FakeEndPreview, StringComparison.Ordinal);
    }

    [Fact]
    public void The_facts_are_absent_until_a_heartbeat_arrives()
    {
        var vm = new SessionViewModel();
        Assert.False(vm.Result.HasTiming);
        Assert.Equal(string.Empty, vm.FakeEndPreview); // the "-" placeholder is not a moment

        vm.Apply(new StateEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Fake = new Clock { Wall = "2038-01-19T03:14:07", ZoneBiasMin = 0 },
            Real = new Clock { Wall = "2026-09-09T20:30:00", ZoneBiasMin = 0 },
            Multiplier = 1,
            ElapsedFakeMs = 0,
            ElapsedRealMs = 0,
        });

        Assert.True(vm.Result.HasTiming);
    }

    [Fact]
    public async Task The_started_at_fact_reads_the_start_snapshot_not_the_form()
    {
        // The snapshot is taken before the target is read, so a start on a missing file still captures it.
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(Path.Combine(Path.GetTempPath(), $"chrono-missing-{Guid.NewGuid():N}.exe"));
        vm.Setup.Moment.DateText = "2030-06-15";
        vm.Setup.Moment.TimeText = "10:00:00";

        await vm.StartAsync();
        Assert.Equal(SessionStatusKind.Error, vm.StatusKind);

        // The form is unlocked again and gets edited - the fact must not follow it.
        vm.Setup.Moment.DateText = "2031-01-01";

        Assert.Contains("15 June 2030", vm.StartedAtPreview, StringComparison.Ordinal);
        Assert.DoesNotContain("2031", vm.StartedAtPreview, StringComparison.Ordinal);
        Assert.Contains("2031", vm.Setup.MomentPreview, StringComparison.Ordinal);
    }

    [Fact]
    public void Choosing_a_recorded_session_enables_the_actions_that_need_one()
    {
        var vm = PhaseStates.ResultWorks();
        Assert.False(vm.History.HasSelected);

        vm.History.Selected = vm.History.Records[0];
        Assert.True(vm.History.HasSelected);

        vm.History.Selected = null;
        Assert.False(vm.History.HasSelected);
    }

    [Fact]
    public void A_recorded_session_states_both_of_its_moments_in_full_with_their_zones()
    {
        var record = new SessionRecord
        {
            TargetPath = @"C:\apps\sample-app.exe",
            MomentLocal = "2028-02-29T12:00:00",
            TzBiasMin = 300,
            Mode = "multiplier",
            Multiplier = 60,
            Verdict = "partial",
            EndedAtUtc = "2026-09-12T15:40:02Z",
        };

        Assert.Equal("UTC-05:00", record.ZoneText);
        Assert.Contains("29 February 2028, 12:00:00 (UTC-05:00)", record.MomentText, StringComparison.Ordinal);
        Assert.Contains("12 September 2026, 15:40:02 (UTC)", record.EndedText, StringComparison.Ordinal);
    }
}
