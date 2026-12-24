using System.IO;
using ChronoMock.App;
using ChronoMock.Protocol;
using static ChronoMock.App.Tests.SessionSamples;

namespace ChronoMock.App.Tests;

/// <summary>
/// What a session leaves to hand on, driven through the events the core sends: the copied summary, the
/// diagnostics block and the history record. <see cref="SessionReportTests"/> holds the same three to
/// facts written by hand.
/// </summary>
public class SessionSummaryTests
{
    /// <summary>The copy-into-a-ticket summary is the evidence a tester pastes, so a child's warning has
    /// to reach it too - it reads the same lists the panel does.</summary>
    [Fact]
    public void The_summary_carries_a_child_process_warning()
    {
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Installer.exe");
        vm.Apply(Coverage(pid: 100, "GetSystemTimeAsFileTime", 842));
        vm.Apply(new CoverageEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 200,
            WarningKeys = ["source.network_at_start"],
        });

        var summary = vm.BuildSummary(SummaryTexts());

        Assert.Contains("source.network_at_start", summary, StringComparison.Ordinal);
    }

    [Fact]
    public void The_summary_names_the_channels_that_could_not_be_watched()
    {
        // The screen has always listed them, the copied report left them out - and a report that omits a
        // watch the tool promised and is not running claims coverage it does not have (untouchable rule 4).
        // Reversal probe: drop the coverage.unobserved line from BuildSummary and this fails.
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Installer.exe");
        vm.Apply(new CoverageEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 100,
            Unobserved = ["NtQuerySystemTime"],
        });

        var summary = vm.BuildSummary(SummaryTexts());

        Assert.Contains("coverage.unobserved", summary, StringComparison.Ordinal);
        Assert.Contains("NtQuerySystemTime", summary, StringComparison.Ordinal);
    }

    /// <summary>
    /// The summary is the one artifact that LEAVES this tool and lands in somebody else's ticket, so it has
    /// to describe the session that RAN, not the form as it stands now. The two are reachable at once: the
    /// form unlocks the moment a session ends, while the summary stays copyable for every status but Idle
    /// and Connecting - so a tester lining up the next run and then copying the last one used to get a
    /// report carrying one session's verdict under another session's target name and zone.
    /// </summary>
    [Fact]
    public async Task The_summary_names_the_target_and_zone_the_session_ran_on_not_a_later_edit()
    {
        var vm = new SessionViewModel();
        var ranOn = Path.Combine(Path.GetTempPath(), $"chrono-ran-{Guid.NewGuid():N}.exe");
        var startZone = TimeInputs.Zones.First(z => z.BiasMinutes == 0);
        vm.Setup.SetTarget(ranOn);
        vm.Setup.SelectedZone = startZone;

        // The file does not exist, so this ends as an error - but the snapshot is taken before the plan is
        // built, which is the whole point: even a session that never launched reports what it asked for.
        await vm.StartAsync();
        Assert.True(vm.IsIdle, "the form is unlocked again, which is what makes the edit below possible");
        Assert.True(vm.CanCopySummary, "and the summary is still copyable, which is what makes it a problem");

        var laterZone = TimeInputs.Zones.First(z => z.BiasMinutes != startZone.BiasMinutes);
        vm.Setup.SetTarget(Path.Combine(Path.GetTempPath(), $"chrono-next-{Guid.NewGuid():N}.exe"));
        vm.Setup.SelectedZone = laterZone;

        var summary = vm.BuildSummary(SummaryTexts());

        Assert.Contains(Path.GetFileName(ranOn), summary, StringComparison.Ordinal);
        Assert.Contains($"zone {startZone.Label}", summary, StringComparison.Ordinal);
        Assert.DoesNotContain($"zone {laterZone.Label}", summary, StringComparison.Ordinal);
    }

    /// <summary>The same snapshot, in the diagnostics block and the history record - they are built inside
    /// the Start finally, before the form unlocks, so reading live is correct there TODAY. Pinning them to
    /// the snapshot is what stops that from depending on when they happen to be called.</summary>
    [Fact]
    public async Task The_diagnostics_block_and_the_history_record_also_carry_the_start_setup()
    {
        var vm = new SessionViewModel();
        var ranOn = Path.Combine(Path.GetTempPath(), $"chrono-ran-{Guid.NewGuid():N}.exe");
        var startZone = TimeInputs.Zones.First(z => z.BiasMinutes == 0);
        vm.Setup.SetTarget(ranOn);
        vm.Setup.SelectedZone = startZone;
        await vm.StartAsync();

        vm.Setup.SetTarget(Path.Combine(Path.GetTempPath(), $"chrono-next-{Guid.NewGuid():N}.exe"));
        vm.Setup.SelectedZone = TimeInputs.Zones.First(z => z.BiasMinutes != startZone.BiasMinutes);

        var block = vm.BuildDiagnosticsBlock([]);
        Assert.Contains(ranOn, block, StringComparison.Ordinal);
        Assert.Contains($"zone {startZone.Label}", block, StringComparison.Ordinal);

        var record = vm.BuildRecord();
        Assert.Equal(ranOn, record.TargetPath);
        Assert.Equal(startZone.BiasMinutes, record.TzBiasMin);
    }

    [Fact]
    public void A_works_session_summary_has_no_unreliable_banner_and_echoes_the_target()
    {
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Apply(State("2038-01-19T03:14:07", "2026-08-25T00:00:00", bias: -120, multiplier: 60));
        vm.Apply(Verdict("works", "verdict.works.covered"));

        var summary = vm.BuildSummary(SummaryTexts());

        Assert.DoesNotContain("UNRELIABLE", summary, StringComparison.Ordinal);
        Assert.Contains("Ledger.exe", summary, StringComparison.Ordinal);
    }

    [Theory]
    [InlineData("partial")]
    [InlineData("fails")]
    [InlineData("undetermined")]
    public void A_non_works_session_summary_leads_with_the_unreliable_banner(string wire)
    {
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Apply(Verdict(wire, "verdict.some.reason"));

        Assert.StartsWith("!! UNRELIABLE EVIDENCE", vm.BuildSummary(SummaryTexts()), StringComparison.Ordinal);
    }

    [Fact]
    public void A_vanished_session_summary_is_unreliable_and_names_the_non_effect()
    {
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Apply(new VanishedEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 1234,
            ReasonKey = "target.single_instance_suspected",
            LivedMs = 1500,
        });

        var summary = vm.BuildSummary(SummaryTexts());

        Assert.StartsWith("!! UNRELIABLE EVIDENCE", summary, StringComparison.Ordinal);
        Assert.Contains("report.did_not_take_effect", summary, StringComparison.Ordinal); // key echoed by SummaryTexts()
        Assert.Contains("target.single_instance_suspected", summary, StringComparison.Ordinal);
        Assert.Contains("1500", summary, StringComparison.Ordinal); // lived ms
    }

    [Fact]
    public void The_summary_lists_uncovered_channels()
    {
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Apply(new CoverageEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 100,
            Covered = [new CoveredChannel { Channel = "GetSystemTimeAsFileTime", Calls = 842 }],
            Uncovered = ["KUSER_SHARED_DATA"],
        });

        var summary = vm.BuildSummary(SummaryTexts());

        Assert.Contains("GetSystemTimeAsFileTime", summary, StringComparison.Ordinal);
        Assert.Contains("KUSER_SHARED_DATA", summary, StringComparison.Ordinal);
    }

    [Fact]
    public void The_summary_timing_prefers_the_authoritative_end_wall_and_elapsed()
    {
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Apply(State("2038-01-19T03:14:07", "2026-08-25T00:00:00", bias: 0, multiplier: 60,
            elapsedRealMs: 1000, elapsedFakeMs: 60000));
        vm.Apply(new EndedEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Clean = true,
            FakeEndWall = "2038-01-20T00:00:00",
            ElapsedRealMs = 1500,
            ElapsedFakeMs = 90000,
        });

        var summary = vm.BuildSummary(SummaryTexts());

        Assert.Contains("fake clock reached 2038-01-20T00:00:00", summary, StringComparison.Ordinal);
        Assert.Contains("real 1.5s, fake 90.0s", summary, StringComparison.Ordinal);
    }

    [Fact]
    public void The_summary_timing_falls_back_to_the_last_heartbeat_when_ended_has_no_wall()
    {
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Apply(State("2038-01-19T03:14:07", "2026-08-25T00:00:00", bias: 0, multiplier: 60,
            elapsedRealMs: 1000, elapsedFakeMs: 60000));
        vm.Apply(new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true }); // no FakeEndWall

        var summary = vm.BuildSummary(SummaryTexts());

        Assert.Contains("fake clock reached 2038-01-19T03:14:07", summary, StringComparison.Ordinal);
        Assert.Contains("real 1.0s, fake 60.0s", summary, StringComparison.Ordinal);
    }

    [Fact]
    public void A_failed_session_captures_diagnostics_and_writes_a_log()
    {
        // The main RELEASE-012 case: an injection blocked (Defender/AV). The block is captured for the Copy
        // button and the same block is written to the log file.
        var log = new RecordingDiagnosticsLog();
        var vm = new SessionViewModel(new InMemorySessionHistoryStore(), log);
        vm.Setup.SetTarget(@"C:\apps\Foo.exe");
        vm.Apply(new ErrorEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Id = 1,
            Code = 1,
            Key = "target.inject_failed",
            Origin = "core",
        });

        vm.CaptureDiagnostics(new[] { "core stderr: chrono core: inject failed: access denied" });

        Assert.True(vm.Result.HasDiagnostics);
        Assert.Contains("Chrono Mock diagnostics", vm.Result.DiagnosticsText, StringComparison.Ordinal);
        Assert.Contains("target.inject_failed", vm.Result.DiagnosticsText, StringComparison.Ordinal);
        Assert.Contains(@"C:\apps\Foo.exe", vm.Result.DiagnosticsText, StringComparison.Ordinal);
        Assert.Contains("inject failed: access denied", vm.Result.DiagnosticsText, StringComparison.Ordinal);
        Assert.Equal(vm.Result.DiagnosticsText, log.LastSaved); // the same block was written to the log
        Assert.Equal(@"C:\logs\diagnostics-x.log", vm.Result.DiagnosticsSavedPath);
        Assert.True(vm.Result.HasDiagnosticsSaved);
    }

    [Fact]
    public void A_clean_works_session_captures_no_diagnostics()
    {
        var log = new RecordingDiagnosticsLog();
        var vm = new SessionViewModel(new InMemorySessionHistoryStore(), log);
        vm.Setup.SetTarget(@"C:\apps\Foo.exe");
        vm.Apply(Verdict("works", "verdict.works.covered"));
        vm.Apply(new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true });

        vm.CaptureDiagnostics(new[] { "core stderr: some noise" });

        Assert.False(vm.Result.HasDiagnostics);
        Assert.Equal(string.Empty, vm.Result.DiagnosticsText);
        Assert.Null(log.LastSaved); // nothing written on a clean success - the happy path stays quiet
        Assert.False(vm.Result.HasDiagnosticsSaved);
    }

    [Fact]
    public void A_vanished_session_captures_a_block_even_with_no_core_output()
    {
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Foo.exe");
        vm.Apply(new VanishedEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 1,
            ReasonKey = "target.single_instance_suspected",
            LivedMs = 5,
        });

        vm.CaptureDiagnostics(Array.Empty<string>());

        Assert.True(vm.Result.HasDiagnostics); // a vanish is not a clean success, so a block is still captured
        Assert.Contains("DidNotTakeEffect", vm.Result.DiagnosticsText, StringComparison.Ordinal);
        Assert.Contains("(no diagnostic output)", vm.Result.DiagnosticsText, StringComparison.Ordinal);
    }

    [Fact]
    public void The_diagnostics_block_names_the_requested_moment_zone_and_mode()
    {
        // Defaults: moment 2038-01-19T03:14:07, zone UTC, mode flow.
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Foo.exe");

        var block = vm.BuildDiagnosticsBlock(new[] { "core stderr: hi" });

        Assert.Contains("2038-01-19T03:14:07", block, StringComparison.Ordinal);
        Assert.Contains("zone UTC+00:00", block, StringComparison.Ordinal);
        Assert.Contains("mode flow", block, StringComparison.Ordinal);
        Assert.Contains("core stderr: hi", block, StringComparison.Ordinal);
    }

    /// <summary>
    /// A diagnostics block that is only the TAIL of the core's output has to say so, and say how much
    /// is missing - a reader who takes it for the whole draws conclusions from an absence that was
    /// never there (rule 6).
    ///
    /// 🔴 The old marker was a LINE enqueued once at the first drop. Enqueue appends and the trimming
    /// dequeues from the front, so after another cap's worth of lines the marker reached the front and
    /// was dropped itself - and the flag guarding it was already set, so it never came back. The block
    /// then read as complete again, which is exactly what the marker existed to prevent.
    /// </summary>
    [Fact]
    public void A_truncated_diagnostics_block_says_how_much_was_dropped()
    {
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Foo.exe");

        var whole = vm.BuildDiagnosticsBlock(["core stderr: one"], dropped: 0);
        Assert.DoesNotContain("dropped", whole, StringComparison.Ordinal);

        var tail = vm.BuildDiagnosticsBlock(["core stderr: one"], dropped: 137);
        Assert.Contains("137 earlier line(s) dropped", tail, StringComparison.Ordinal);
    }

    [Fact]
    public void A_read_only_medium_still_captures_diagnostics_without_a_saved_path()
    {
        // The log file could not be written (read-only), but the in-memory copy behind the button stands.
        var log = new RecordingDiagnosticsLog { PathToReturn = null };
        var vm = new SessionViewModel(new InMemorySessionHistoryStore(), log);
        vm.Setup.SetTarget(@"C:\apps\Foo.exe");
        vm.Apply(new ErrorEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Id = 1,
            Code = 1,
            Key = "core.hook_dll_missing",
            Origin = "core",
        });

        vm.CaptureDiagnostics(new[] { "core stderr: hook dll missing" });

        Assert.True(vm.Result.HasDiagnostics);        // the button still works
        Assert.False(vm.Result.HasDiagnosticsSaved);  // but no file path to show
    }

    [Fact]
    public void The_summary_echoes_the_requested_moment_zone_and_mode()
    {
        // Defaults: moment 2038-01-19T03:14:07, zone UTC, mode flow (shown as ×1).
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Apply(Verdict("works", "verdict.works.covered"));

        var summary = vm.BuildSummary(SummaryTexts());

        Assert.Contains("2038-01-19T03:14:07", summary, StringComparison.Ordinal);
        Assert.Contains("UTC+00:00", summary, StringComparison.Ordinal);
        Assert.Contains("×1", summary, StringComparison.Ordinal);
    }

    [Fact]
    public void Can_copy_summary_only_after_a_session_has_started()
    {
        var vm = new SessionViewModel();
        Assert.False(vm.CanCopySummary); // idle - nothing to copy yet

        vm.Apply(State("2038-01-19T03:14:07", "2026-08-25T00:00:00", bias: 0, multiplier: 60));
        Assert.True(vm.CanCopySummary); // running

        vm.Apply(new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true });
        Assert.True(vm.CanCopySummary); // ended - still copyable
    }

    [Fact]
    public void Build_record_captures_the_setup_and_the_verdict()
    {
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Setup.Moment.DateText = "2040-06-15";
        vm.Setup.Moment.TimeText = "08:30";
        vm.Setup.SelectedZone = vm.Setup.Zones.First(z => z.BiasMinutes == 300);
        vm.Setup.SelectedMode = vm.Setup.Modes.First(m => m.Mode == "frozen");
        vm.Apply(Verdict("works", "verdict.works.covered"));

        var record = vm.BuildRecord();

        Assert.Equal(@"C:\apps\Ledger.exe", record.TargetPath);
        Assert.Equal("2040-06-15T08:30:00", record.MomentLocal); // canonicalised to the 'T' form
        Assert.Equal(300, record.TzBiasMin);
        Assert.Equal("frozen", record.Mode);
        Assert.Null(record.Multiplier);
        Assert.Equal("works", record.Verdict);
        Assert.EndsWith("Z", record.EndedAtUtc, StringComparison.Ordinal); // UTC end time
    }

    [Fact]
    public void Build_record_is_undetermined_for_a_vanished_session()
    {
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Apply(new VanishedEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 1,
            ReasonKey = "target.single_instance_suspected",
            LivedMs = 1,
        });

        Assert.Equal("undetermined", vm.BuildRecord().Verdict); // could not be audited - never a faked verdict
    }

    /// <summary>The other half: what BuildRecord writes, or the load above has nothing to restore from.</summary>
    [Fact]
    public void Build_record_captures_every_input_that_changes_what_a_session_does()
    {
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Setup.TargetArgs = "--seed 7";
        vm.Setup.WorkingFolder = @"C:\apps\data";
        vm.Setup.ScaleDuration = true;
        vm.Setup.ScaleQpc = true;
        vm.Setup.ScaleWaits = true;
        vm.Setup.ForceStart = true;
        vm.Setup.ReachEmbedded = false;
        vm.Setup.KeepBackgroundTimers = true;
        vm.Setup.GeckoSandboxOff = true;

        var record = vm.BuildRecord();

        Assert.Equal("--seed 7", record.TargetArgs);
        Assert.Equal(@"C:\apps\data", record.WorkingFolder);
        Assert.True(record.ScaleDuration);
        Assert.True(record.ScaleQpc);
        Assert.True(record.ScaleWaits);
        Assert.True(record.Force);
        Assert.False(record.Embedded);
        Assert.True(record.KeepBackgroundTimers);
        Assert.True(record.GeckoSandboxOff);
    }

    // A fake diagnostics log: records the block it was asked to save and returns a canned path (or null to
    // simulate a read-only medium), so CaptureDiagnostics is tested without touching the file system.
    private sealed class RecordingDiagnosticsLog : IDiagnosticsLog
    {
        public string? LastSaved { get; private set; }
        public string? PathToReturn { get; init; } = @"C:\logs\diagnostics-x.log";

        public string? Save(string content)
        {
            LastSaved = content;
            return PathToReturn;
        }
    }
}
