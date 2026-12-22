using ChronoMock.App;
using ChronoMock.Protocol;
using static ChronoMock.App.Tests.SessionSamples;

namespace ChronoMock.App.Tests;

/// <summary>
/// What a session came to: the verdict and the words under it, how the application ended and what the
/// session left behind.
/// </summary>
public class ResultViewModelTests
{
    [Fact]
    public void The_exit_code_after_a_vanish_is_kept_and_the_status_stays()
    {
        // `ended` after `vanished` carries how the target ended - a crash right after the start among them - and
        // the result screen has to show it, while the session stays one that did not take effect.
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Apply(new VanishedEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 1234,
            ReasonKey = "target.crashed",
            LivedMs = 120,
        });
        vm.Apply(new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true, TargetExitCode = unchecked((int)0xC0000005) });

        Assert.Equal(SessionStatusKind.DidNotTakeEffect, vm.StatusKind);
        Assert.True(vm.Result.HasTargetExit);
        Assert.Equal("-1073741819 (0xC0000005)", vm.Result.TargetExitText);
        Assert.Contains("target exited with code -1073741819 (0xC0000005)", vm.BuildSummary(SummaryTexts()), StringComparison.Ordinal);
        Assert.Equal("undetermined", vm.BuildRecord().Verdict);
    }

    [Fact]
    public void Works_verdict_shows_the_label_without_a_caveat()
    {
        var vm = new SessionViewModel();

        vm.Apply(Verdict("works", "verdict.works.covered"));

        Assert.True(vm.Result.VerdictKnown);
        Assert.Equal(VerdictKind.Works, vm.Result.VerdictKind);
        Assert.Equal("verdict.works", vm.Result.VerdictLabelKey);
        Assert.False(vm.Audit.ExplainsVerdict);  // a clean works needs no reason or meaning
        Assert.False(vm.Audit.ExplainsMeaning);
    }

    [Theory]
    [InlineData("partial", VerdictKind.Partial, "verdict.partial", "verdict.partial.meaning")]
    [InlineData("fails", VerdictKind.Fails, "verdict.fails", "verdict.fails.meaning")]
    [InlineData("undetermined", VerdictKind.Undetermined, "verdict.undetermined", "verdict.undetermined.meaning")]
    public void Non_works_verdict_shows_reason_and_meaning(
        string wire, VerdictKind kind, string labelKey, string meaningKey)
    {
        var vm = new SessionViewModel();

        vm.Apply(Verdict(wire, "verdict.some.reason"));

        Assert.Equal(kind, vm.Result.VerdictKind);
        Assert.Equal(labelKey, vm.Result.VerdictLabelKey);
        Assert.True(vm.Audit.ExplainsVerdict);
        Assert.Equal("verdict.some.reason", vm.Result.VerdictReasonKey);
        Assert.True(vm.Audit.ExplainsMeaning);
        Assert.Equal(meaningKey, vm.Result.VerdictMeaningKey);
    }

    [Fact]
    public void An_unrecognised_verdict_is_undetermined_never_works()
    {
        var vm = new SessionViewModel();

        vm.Apply(Verdict("something_new", "verdict.some.reason"));

        Assert.Equal(VerdictKind.Undetermined, vm.Result.VerdictKind);
    }

    [Fact]
    public void Session_verdict_overrides_the_per_process_verdict_and_reports_the_family_size()
    {
        var vm = new SessionViewModel();
        vm.Apply(Verdict("works", "verdict.works.covered")); // per-process, at start
        Assert.Equal(VerdictKind.Works, vm.Result.VerdictKind);

        vm.Apply(new SessionVerdictEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Verdict = "partial",
            ReasonKey = "verdict.partial.family",
            ProcessCount = 2,
        });

        Assert.Equal(VerdictKind.Partial, vm.Result.VerdictKind); // the family aggregate wins
        Assert.Equal(2, vm.Audit.ProcessCount);
        Assert.True(vm.Audit.IsFamily);
    }

    [Fact]
    public void Ended_surfaces_the_target_exit_code_in_state_and_summary()
    {
        // A native session whose app exited on its own carries target_exit_code (informational, not a verdict).
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Apply(State("2038-01-19T03:14:07", "2026-08-25T00:00:00", bias: 0, multiplier: 60));
        vm.Apply(new EndedEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Clean = true,
            TargetExitCode = 3,
            FakeEndWall = "2038-01-20T00:00:00",
        });

        Assert.True(vm.Result.HasTargetExit);
        Assert.Equal(3, vm.Result.TargetExitCode!.Value);
        Assert.Equal("3", vm.Result.TargetExitText);
        Assert.Contains("target exited with code 3", vm.BuildSummary(SummaryTexts()), StringComparison.Ordinal);
    }

    [Fact]
    public void A_crash_exit_code_is_shown_with_the_form_that_can_be_looked_up()
    {
        // An access violation arrives as -1073741819, which tells a tester nothing until it reads 0xC0000005 -
        // the CLI report spells it so, and the panel and the copied summary now do too.
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Apply(new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true, TargetExitCode = unchecked((int)0xC0000005) });

        Assert.Equal("-1073741819 (0xC0000005)", vm.Result.TargetExitText);
        Assert.Contains("target exited with code -1073741819 (0xC0000005)", vm.BuildSummary(SummaryTexts()), StringComparison.Ordinal);
    }

    [Fact]
    public void Ended_from_a_stop_or_cdp_has_no_exit_code()
    {
        // A Stop/end (and every CDP session) ends with target_exit_code null: show nothing, claim nothing.
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Apply(State("2038-01-19T03:14:07", "2026-08-25T00:00:00", bias: 0, multiplier: 60));
        vm.Apply(new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true });

        Assert.False(vm.Result.HasTargetExit);
        Assert.Null(vm.Result.TargetExitCode);
        Assert.DoesNotContain("target exited with code", vm.BuildSummary(SummaryTexts()), StringComparison.Ordinal);
    }

    [Fact]
    public void Ended_surfaces_cleanup_residue_in_state_and_summary()
    {
        // A CDP teardown that could not remove its temp profile reports residue - shown, never hidden (rule 6).
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Electron.exe");
        vm.Apply(State("2038-01-19T03:14:07", "2026-08-25T00:00:00", bias: 0, multiplier: 60));
        vm.Apply(new EndedEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Clean = false,
            ResidueKeys = ["cleanup.chromium_profile_left"],
            FakeEndWall = "2038-01-20T00:00:00",
        });

        Assert.True(vm.Result.HasResidue);
        Assert.Equal(["cleanup.chromium_profile_left"], vm.Result.ResidueKeys);
        var summary = vm.BuildSummary(SummaryTexts());
        Assert.Contains("not fully cleaned up (1):", summary, StringComparison.Ordinal);
        Assert.Contains("temp profile left behind", summary, StringComparison.Ordinal);
    }

    [Fact]
    public void A_clean_end_leaves_no_residue()
    {
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Apply(State("2038-01-19T03:14:07", "2026-08-25T00:00:00", bias: 0, multiplier: 60));
        vm.Apply(new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true });

        Assert.False(vm.Result.HasResidue);
        Assert.Empty(vm.Result.ResidueKeys);
        Assert.DoesNotContain("not fully cleaned up", vm.BuildSummary(SummaryTexts()), StringComparison.Ordinal);
    }
}
