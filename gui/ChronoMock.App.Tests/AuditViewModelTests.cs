using System.IO;
using ChronoMock.App;
using ChronoMock.Protocol;
using static ChronoMock.App.Tests.SessionSamples;

namespace ChronoMock.App.Tests;

/// <summary>
/// What the audit makes of the core's coverage reports: the counts stay each process's own, the gaps and
/// the warnings are gathered over the whole family (untouchable rule 4).
/// </summary>
public class AuditViewModelTests
{
    /// <summary>
    /// A new session starts with an empty audit, not with the previous session's lists.
    /// </summary>
    /// <remarks>
    /// 🔴 THIS GUARD EXISTS BECAUSE THE FAULT WAS MADE. The reset cleared the covered, observed, uncovered and
    /// warning lists and not the one saying what could not be watched, and those lists are unions - so a second
    /// session in the same window went on listing the first one's channels (untouchable rule 4). The start is
    /// aimed at a missing file, which fails after the reset and before any core is launched.
    /// </remarks>
    [Fact]
    public async Task A_new_session_does_not_inherit_the_previous_sessions_audit_lists()
    {
        var vm = new SessionViewModel();
        vm.Apply(new CoverageEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 100,
            Covered = [new CoveredChannel { Channel = "timeGetTime", Calls = 12 }],
            Unobserved = ["NtQuerySystemTime"],
            InstalledLate = ["timeGetTime"],
            WarningKeys = ["coverage.channel_installed_late"],
        });
        Assert.True(vm.Audit.HasUnobserved && vm.Audit.InstalledLate.Count > 0, "the fixture no longer carries a previous session");

        vm.Setup.SetTarget(Path.Combine(Path.GetTempPath(), $"chrono-missing-{Guid.NewGuid():N}.exe"));
        await vm.StartAsync();

        Assert.Equal("status.target_unreadable", vm.StatusKey);
        Assert.Empty(vm.Audit.Covered);
        Assert.Empty(vm.Audit.Unobserved);
        Assert.Empty(vm.Audit.InstalledLate);
    }

    [Fact]
    public void Coverage_event_fills_the_lists_with_counts()
    {
        var vm = new SessionViewModel();

        vm.Apply(new CoverageEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 100,
            Covered = [new CoveredChannel { Channel = "GetSystemTimeAsFileTime", Calls = 842 }],
            Observed = [new CoveredChannel { Channel = "QueryPerformanceCounter", Calls = 5 }],
            Uncovered = ["KUSER_SHARED_DATA"],
            WarningKeys = ["source.network_at_start"],
        });

        Assert.True(vm.Audit.CoverageKnown);
        Assert.True(vm.Audit.HasCovered);
        Assert.Equal("GetSystemTimeAsFileTime", vm.Audit.Covered[0].Channel);
        Assert.Equal(842L, vm.Audit.Covered[0].Calls);
        Assert.NotEmpty(vm.Audit.Observed);
        Assert.Equal("QueryPerformanceCounter", vm.Audit.Observed[0].Channel);
        Assert.Equal("KUSER_SHARED_DATA", Assert.Single(vm.Audit.Uncovered));
        Assert.Equal("source.network_at_start", Assert.Single(vm.Audit.Warnings));
    }

    /// <summary>
    /// The channels hooked late are named, unioned over the family like the other reasons behind a verdict.
    /// </summary>
    [Fact]
    public void Channels_hooked_late_are_named_and_unioned_over_the_family()
    {
        var vm = new SessionViewModel();

        vm.Apply(new CoverageEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 100,
            Covered = [new CoveredChannel { Channel = "timeGetTime", Calls = 12 }],
            InstalledLate = ["timeGetTime"],
            WarningKeys = ["coverage.channel_installed_late"],
        });
        vm.Apply(new CoverageEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 200,
            InstalledLate = ["timeGetTime", "WSAWaitForMultipleEvents"],
            WarningKeys = ["coverage.channel_installed_late"],
        });

        Assert.NotEmpty(vm.Audit.InstalledLate);
        Assert.Equal(["timeGetTime", "WSAWaitForMultipleEvents"], vm.Audit.InstalledLate);
    }

    /// <summary>
    /// R2-S9. A full PID registry is about processes that never got a coverage slot, so it cannot ride
    /// a per-process coverage event - it arrives on the session verdict. The panel has one warnings
    /// list, so it has to land there beside the per-process ones rather than in a place of its own.
    /// </summary>
    [Fact]
    public void A_session_level_warning_joins_the_per_process_warnings()
    {
        var vm = new SessionViewModel();

        vm.Apply(new CoverageEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 100,
            Covered = [new CoveredChannel { Channel = "GetSystemTimeAsFileTime", Calls = 3 }],
            WarningKeys = ["source.network_at_start"],
        });
        vm.Apply(new SessionVerdictEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Verdict = "works",
            ReasonKey = "session.family_covered",
            ProcessCount = 254,
            WarningKeys = ["coverage.pid_registry_full", "source.network_at_start"],
        });

        Assert.Equal(254, vm.Audit.ProcessCount);
        // Both are present, and the one already reported per process is not duplicated.
        Assert.Equal(
            ["source.network_at_start", "coverage.pid_registry_full"],
            vm.Audit.Warnings);
    }

    /// <summary>
    /// A warning the core knows before the launch (a TZ of the tester's own left out, the runtime's QPC
    /// timers) rides the target's first coverage event only. A later coverage event of the same process
    /// and the session verdict do not repeat it, and the panel still shows it - and a new session starts
    /// without it.
    /// </summary>
    [Fact]
    public void A_warning_said_only_in_the_first_coverage_stays_through_later_events_and_not_into_the_next_session()
    {
        var vm = SessionStates.Running();

        vm.Apply(new CoverageEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 100,
            Covered = [new CoveredChannel { Channel = "GetSystemTimeAsFileTime", Calls = 1 }],
            WarningKeys = ["session.tz_variable_removed"],
        });
        vm.Apply(Coverage(pid: 100, "GetSystemTimeAsFileTime", 842));
        vm.Apply(new SessionVerdictEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Verdict = "works",
            ReasonKey = "session.family_covered",
            ProcessCount = 1,
            WarningKeys = ["session.left_running"],
        });
        vm.Apply(new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true, TargetExitCode = 0 });

        Assert.Equal(["session.tz_variable_removed", "session.left_running"], vm.Audit.Warnings);

        vm.BeginNewSession();
        Assert.Equal(SessionStatusKind.Idle, vm.StatusKind);
        Assert.Empty(vm.Audit.Warnings);
    }

    [Fact]
    public void A_child_coverage_never_replaces_or_sums_the_parent_coverage()
    {
        var vm = new SessionViewModel();

        vm.Apply(Coverage(pid: 100, "GetSystemTimeAsFileTime", 842)); // parent, first
        vm.Apply(Coverage(pid: 200, "GetSystemTimeAsFileTime", 5));   // a child - never summed in here

        // Still the parent's single channel and its own count (untouchable rule 4: never sum processes).
        var covered = Assert.Single(vm.Audit.Covered);
        Assert.Equal("GetSystemTimeAsFileTime", covered.Channel);
        Assert.Equal(842L, covered.Calls);
    }

    /// <summary>
    /// R2-W5. Measured on a real family session (probe pspawn launching probe pnet): the CHILD raised
    /// source.network_at_start and the parent raised nothing at all. Keeping only the first coverage event
    /// dropped the child's whole event, so the panel carried the family verdict with none of the reasons
    /// behind it - and for an uncovered channel in a child that verdict is `partial` with an empty evidence
    /// list (rule 6). Warnings and uncovered channels are not counts: they union across the family, like
    /// the CLI driver and the CDP branch.
    /// </summary>
    [Fact]
    public void A_child_coverage_contributes_its_warnings_and_uncovered_channels()
    {
        var vm = new SessionViewModel();

        vm.Apply(new CoverageEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 100,
            Covered = [new CoveredChannel { Channel = "GetSystemTimeAsFileTime", Calls = 842 }],
        });
        vm.Apply(new CoverageEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 200,
            Covered = [new CoveredChannel { Channel = "GetSystemTimeAsFileTime", Calls = 5 }],
            Uncovered = ["NtQuerySystemInformation"],
            WarningKeys = ["source.network_at_start"],
        });

        // Counts: the parent's, unchanged and unsummed (rule 4).
        var covered = Assert.Single(vm.Audit.Covered);
        Assert.Equal("GetSystemTimeAsFileTime", covered.Channel);
        Assert.Equal(842L, covered.Calls);
        // Reasons: the child's, which used to vanish entirely.
        Assert.Equal("source.network_at_start", Assert.Single(vm.Audit.Warnings));
        Assert.Equal("NtQuerySystemInformation", Assert.Single(vm.Audit.Uncovered));
        Assert.True(vm.Audit.HasWarnings);
        Assert.True(vm.Audit.HasUncovered);
    }

    /// <summary>
    /// R2-X8. The core reports a process twice - once when it is discovered, once when the session
    /// ends - because the first snapshot is taken inside the ADR-4 guard window and its call counts
    /// are the session's first blink. Measured: a probe that read the clock 25 times was shown here
    /// as "read 2 times". The panel has to move to the later snapshot for that pid, and to no other.
    /// </summary>
    [Fact]
    public void A_later_snapshot_of_the_parent_replaces_its_counts_but_a_child_never_does()
    {
        var vm = new SessionViewModel();

        vm.Apply(Coverage(pid: 100, "GetSystemTime", 2));   // parent, inside the guard window
        vm.Apply(Coverage(pid: 200, "GetSystemTime", 900)); // a child - never becomes the headline
        vm.Apply(Coverage(pid: 100, "GetSystemTime", 25));  // the parent again, at the end

        var row = Assert.Single(vm.Audit.Covered);
        Assert.Equal("GetSystemTime", row.Channel);
        Assert.Equal(25L, row.Calls);
    }

    [Fact]
    public void A_warning_two_processes_raise_is_listed_once()
    {
        var vm = new SessionViewModel();

        vm.Apply(new CoverageEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 100,
            Uncovered = ["NtQuerySystemInformation"],
            WarningKeys = ["wait.object_waits_not_scaled"],
        });
        vm.Apply(new CoverageEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 200,
            Uncovered = ["NtQuerySystemInformation", "GetTickCount64"],
            WarningKeys = ["wait.object_waits_not_scaled", "source.network_at_start"],
        });

        // The family shares most of its reasons - the panel says each of them once.
        Assert.Equal(["wait.object_waits_not_scaled", "source.network_at_start"], vm.Audit.Warnings);
        Assert.Equal(["NtQuerySystemInformation", "GetTickCount64"], vm.Audit.Uncovered);
    }

    /// <summary>
    /// A Chromium channel is named by context TYPE plus API - "page Date.now" - and the core emits one
    /// coverage event per context. Each context's count stays its own and is never summed (rule 4), so two
    /// pages reading the same channel become two rows that tell apart by their count. The raw context id that
    /// once prefixed each row was dropped in P6 as a number that named nothing to the reader.
    /// </summary>
    [Fact]
    public void Cdp_keeps_each_contexts_count_separate_and_never_sums_them()
    {
        var vm = new SessionViewModel { Audit = { IsCdp = true } };

        vm.Apply(new CoverageEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 0,
            Covered = [new CoveredChannel { Channel = "page Date.now", Calls = 5 }],
        });
        vm.Apply(new CoverageEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 1,
            Covered = [new CoveredChannel { Channel = "page Date.now", Calls = 9 }],
        });

        Assert.Equal(2, vm.Audit.Covered.Count);
        // The raw context id is gone (P6), so the two contexts' rows tell apart by their read count.
        Assert.Contains(vm.Audit.Covered, r => r.Calls == 5);
        Assert.Contains(vm.Audit.Covered, r => r.Calls == 9);
        // Still never summed across contexts (rule 4) - two rows, each with its own count.
        Assert.DoesNotContain(vm.Audit.Covered, r => r.Calls == 14);
    }

    /// <summary>A covered row keeps the channel and its raw read count apart: the display folds the count
    /// into a sentence and the copy-summary builds the same line, but the model holds the two as data so a
    /// test - or a later per-process breakdown - can read either without parsing a string.</summary>
    [Fact]
    public void A_covered_row_keeps_the_channel_and_its_read_count_as_data()
    {
        var vm = new SessionViewModel();

        vm.Apply(Coverage(pid: 4242, "GetSystemTimeAsFileTime", 7));

        var row = Assert.Single(vm.Audit.Covered);
        Assert.Equal("GetSystemTimeAsFileTime", row.Channel);
        Assert.Equal(7L, row.Calls);
    }
}
