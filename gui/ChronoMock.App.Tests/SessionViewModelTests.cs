using System.Globalization;
using System.IO;
using System.Threading.Channels;
using ChronoMock.App;
using ChronoMock.Protocol;
using static ChronoMock.App.Tests.SessionSamples;

namespace ChronoMock.App.Tests;

/// <summary>
/// The event-to-panel mapping (SessionViewModel.Apply). Pure and synchronous, so it is tested without a
/// core process or a UI thread: a state heartbeat fills both clocks with explicit zones, and a terminal
/// outcome cannot be resurrected by a late heartbeat.
/// </summary>
public class SessionViewModelTests
{
    /// <summary>
    /// S-12. The README promises that a "does not work" verdict stops the target instead of handing back
    /// a session whose evidence would be about the real clock. The core now refuses and says so on the
    /// wire - the panel has to show that as a terminal state, not as a running session. refuse_start was
    /// declared in the event type but never read by anything.
    /// </summary>
    [Fact]
    public void A_refused_start_is_terminal_and_unreliable_not_a_running_session()
    {
        var vm = new SessionViewModel(new InMemorySessionHistoryStore());
        vm.Apply(State("2038-01-19T03:14:07", "2026-08-24T20:30:00", bias: 0, multiplier: 1));
        Assert.True(vm.IsRunning);

        vm.Apply(Verdict("fails", "coverage.time_channels_uncovered", refuseStart: true));

        Assert.False(vm.IsRunning);
        Assert.Equal(SessionStatusKind.Refused, vm.StatusKind);
        Assert.Equal("status.refused", vm.StatusKey);
        // The summary must still lead with the unreliable-evidence banner (chrono-mock 8.8).
        Assert.StartsWith("report.unreliable_banner", vm.BuildSummary(k => k), StringComparison.Ordinal);
    }

    /// <summary>The same verdict WITHOUT the refusal (the user ticked "run even if it does not work")
    /// keeps the session running - the override has to actually override.</summary>
    [Fact]
    public void A_failing_verdict_without_refusal_keeps_the_session_running()
    {
        var vm = new SessionViewModel(new InMemorySessionHistoryStore());
        vm.Apply(State("2038-01-19T03:14:07", "2026-08-24T20:30:00", bias: 0, multiplier: 1));
        vm.Apply(Verdict("fails", "coverage.time_channels_uncovered"));

        Assert.True(vm.IsRunning);
        Assert.NotEqual(SessionStatusKind.Refused, vm.StatusKind);
    }

    [Fact]
    public void State_event_fills_both_clocks_with_explicit_zones_and_rate()
    {
        var vm = new SessionViewModel();

        vm.Apply(State("2038-01-19T03:14:07", "2026-08-24T20:30:00", bias: -120, multiplier: 60));

        Assert.Equal("2038-01-19T03:14:07", vm.Fake.Wall);
        Assert.Equal("2038-01-19", vm.Fake.Date); // split onto two lines so a long ISO value never wraps
        Assert.Equal("03:14:07", vm.Fake.Time);
        Assert.Equal("UTC+02:00", vm.Fake.Zone);
        Assert.Equal("2026-08-24T20:30:00", vm.Real.Wall);
        Assert.Equal("2026-08-24", vm.Real.Date);
        Assert.Equal("20:30:00", vm.Real.Time);
        Assert.Equal("UTC+02:00", vm.Real.Zone);
        // 🔴 The multiplication sign, since 2026-09-12, so the rate reads the same here as on the buttons
        // that set it. This assertion is also the ONLY thing that caught the change: the status line it
        // renders into sits below the 800 px the panel baselines capture, so the 22 renders stayed
        // identical to the byte while a user-visible string changed.
        Assert.Equal("×60", vm.MultiplierText);
        Assert.Equal(SessionStatusKind.Running, vm.StatusKind);
    }

    private static ErrorEvent Error(string key) => new()
    {
        V = ProtocolJson.ProtocolVersion,
        Id = 11, // an in-flight command id (>= FirstInFlightCommandId): a jump/set_multiplier rejection
        Code = 1,
        Key = key,
        Origin = "core",
    };

    // A start/fatal error answers the START command (id 1) or is unsolicited (no id) - never an in-flight id.
    private static ErrorEvent StartError(string key, long? id = 1) => new()
    {
        V = ProtocolJson.ProtocolVersion,
        Id = id,
        Code = 3,
        Key = key,
        Origin = "core",
    };

    [Fact]
    public void In_flight_error_while_running_is_surfaced_without_ending_the_session()
    {
        var vm = new SessionViewModel();
        vm.Apply(State("2038-01-19T03:14:07", "2026-08-24T20:30:00", bias: 0, multiplier: 60)); // -> Running

        vm.Apply(Error("moment.invalid")); // e.g. a bad in-flight jump moment

        // The one command is rejected, but the session stays live and the error is shown (rule 6).
        Assert.Equal(SessionStatusKind.Running, vm.StatusKind);
        // 🔴 The IN-FLIGHT wording of that reason, since 2026-09-12. The core's own text for this key ends
        // "the session did not start", which the line above proves is false here - the panel was printing
        // that denial under a status reading "Running".
        Assert.Equal("moment.invalid_in_flight", vm.InFlightErrorKey);
        Assert.True(vm.HasInFlightError);
    }

    [Fact]
    public void Error_before_the_session_is_running_is_terminal()
    {
        var vm = new SessionViewModel(); // Idle - a start-time error (bad start moment, launch failed)

        vm.Apply(StartError("target.launch_failed"));

        Assert.Equal(SessionStatusKind.Error, vm.StatusKind);
        Assert.False(vm.HasInFlightError); // not surfaced as an in-flight notice - it is fatal
    }

    [Fact]
    public void A_failed_start_while_running_is_fatal_and_shows_its_reason_not_session_ended()
    {
        // The panel enters "running" optimistically right after `start`, before any heartbeat. When
        // injection fails, the core sends error{id:1} (answering the start command) then an `ended` that is
        // clean even on failure. The error must land as a FAILURE carrying its specific reason as the
        // headline, and the trailing `ended` must NOT overwrite it to "Session ended" (RELEASE-001).
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Apply(State("2038-01-19T03:14:07", "2026-08-24T20:30:00", bias: 0, multiplier: 60)); // optimistic running
        Assert.Equal(SessionStatusKind.Running, vm.StatusKind);

        vm.Apply(StartError("target.inject_failed"));

        Assert.Equal(SessionStatusKind.Error, vm.StatusKind);   // a failure, not still running or "ended"
        Assert.Equal("target.inject_failed", vm.StatusKey);     // the specific reason IS the headline
        Assert.False(vm.HasInFlightError);                      // never demoted to a small in-flight notice

        vm.Apply(new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true }); // clean even on failure
        Assert.Equal(SessionStatusKind.Error, vm.StatusKind);   // the honest failure stands
        Assert.Equal("target.inject_failed", vm.StatusKey);
    }

    [Fact]
    public void An_unsolicited_error_with_no_id_is_a_fatal_start_error_not_an_in_flight_notice()
    {
        // A protocol-level failure (no command, bad command, expected start) carries no id. Even while the
        // panel is optimistically running, it is a start/fatal error, never an in-flight command rejection.
        var vm = new SessionViewModel();
        vm.Apply(State("2038-01-19T03:14:07", "2026-08-24T20:30:00", bias: 0, multiplier: 60)); // running

        vm.Apply(StartError("protocol.expected_start", id: null));

        Assert.Equal(SessionStatusKind.Error, vm.StatusKind);
        Assert.Equal("protocol.expected_start", vm.StatusKey);
        Assert.False(vm.HasInFlightError);
    }

    [Fact]
    public async Task A_non_PE_target_reads_as_unsupported_not_core_missing()
    {
        // A non-executable target fails in SessionPlan.Build (before the core spawns), so StartAsync
        // classifies it as an unsupported executable, not a broken core install (RELEASE-007). No core is
        // launched, so this runs without one.
        var vm = new SessionViewModel();
        var path = Path.Combine(Path.GetTempPath(), $"chrono-{Guid.NewGuid():N}.txt");
        File.WriteAllText(path, "not a PE");
        try
        {
            vm.Setup.SetTarget(path);
            await vm.StartAsync();

            Assert.Equal(SessionStatusKind.Error, vm.StatusKind);
            Assert.Equal("status.target_unsupported", vm.StatusKey);
            Assert.True(vm.IsIdle); // returned to idle, nothing left running
        }
        finally
        {
            File.Delete(path);
        }
    }

    [Fact]
    public async Task A_missing_target_reads_as_unreadable_not_core_missing()
    {
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(Path.Combine(Path.GetTempPath(), $"chrono-missing-{Guid.NewGuid():N}.exe"));

        await vm.StartAsync();

        Assert.Equal(SessionStatusKind.Error, vm.StatusKind);
        Assert.Equal("status.target_unreadable", vm.StatusKey);
    }

    [Fact]
    public void Vanished_marks_did_not_take_effect_and_is_not_resurrected_by_a_late_state()
    {
        var vm = new SessionViewModel();

        vm.Apply(new VanishedEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 1234,
            ReasonKey = "target.single_instance_suspected",
            LivedMs = 10,
        });
        Assert.Equal(SessionStatusKind.DidNotTakeEffect, vm.StatusKind);

        // A heartbeat arriving after a terminal outcome must not flip the panel back to "running".
        vm.Apply(State("x", "y", bias: 0, multiplier: 1));
        Assert.Equal(SessionStatusKind.DidNotTakeEffect, vm.StatusKind);
    }

    [Fact]
    public void A_late_ended_or_error_after_a_vanish_keeps_the_did_not_take_effect_verdict()
    {
        // The core can emit `ended` (or `error`) right after `vanished` (the target's exit). The terminal
        // DidNotTakeEffect must survive it, or the honest "did not take effect" is lost from the summary and
        // the history record (M-9) - the guard used to protect only `state`, not `ended`/`error`.
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Apply(new VanishedEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 1234,
            ReasonKey = "target.single_instance_suspected",
            LivedMs = 10,
        });
        Assert.Equal(SessionStatusKind.DidNotTakeEffect, vm.StatusKind);

        vm.Apply(new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true });
        Assert.Equal(SessionStatusKind.DidNotTakeEffect, vm.StatusKind); // not overwritten to Ended

        Assert.Equal("undetermined", vm.BuildRecord().Verdict); // history stays honest (rule 4)
        Assert.StartsWith("!! UNRELIABLE EVIDENCE", vm.BuildSummary(SummaryTexts()), StringComparison.Ordinal);
    }

    [Fact]
    public void Ended_marks_the_session_ended()
    {
        var vm = new SessionViewModel();

        vm.Apply(new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true });

        Assert.Equal(SessionStatusKind.Ended, vm.StatusKind);
        Assert.Equal("status.ended", vm.StatusKey);
    }

    [Fact]
    public void Starts_idle_with_no_target_chosen()
    {
        var vm = new SessionViewModel();

        Assert.Equal(SessionStatusKind.Idle, vm.StatusKind);
        Assert.False(vm.Setup.HasTarget);   // nothing chosen yet
        Assert.False(vm.Setup.CanStart);    // Start stays disabled until a target is chosen (chrono-mock 7.1, zasady/13 11)
        Assert.False(vm.Result.VerdictKnown);
        Assert.Equal("clock.fake", vm.Fake.RoleKey);
        Assert.Equal("clock.real", vm.Real.RoleKey);
    }

    /// <summary>
    /// A session that is over stops offering on the session phase what only a live session can use: its
    /// controls, a refused command's error, and the promise of an audit that will not come.
    /// </summary>
    [Fact]
    public void A_session_that_is_over_stops_offering_what_only_a_live_session_can_use()
    {
        var vm = SessionStates.InFlightError();
        Assert.True(vm.ShowsSessionControls);
        Assert.True(vm.ShowsInFlightError);
        Assert.True(vm.Audit.IsPending);
        Assert.False(vm.Audit.NeverArrived);

        vm.Apply(new VanishedEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Pid = 4242,
            ReasonKey = "target.single_instance_handoff",
            LivedMs = 180,
        });

        Assert.False(vm.ShowsSessionControls);
        Assert.True(vm.HasInFlightError, "the shipped panel keeps the error it had");
        Assert.False(vm.ShowsInFlightError, "the session phase does not show it under a session that is over");
        Assert.False(vm.Audit.IsPending);
        Assert.True(vm.Audit.NeverArrived);

        var ended = SessionStates.Ended();
        Assert.False(ended.ShowsSessionControls);
        Assert.False(ended.Audit.NeverArrived, "an ended session that did report has nothing missing to announce");
    }

    [Fact]
    public void Is_running_follows_the_status()
    {
        var vm = new SessionViewModel();
        Assert.False(vm.IsRunning);

        vm.Apply(State("2038-01-19T03:14:07", "2026-08-25T00:00:00", bias: 0, multiplier: 60));
        Assert.True(vm.IsRunning);

        vm.Apply(new EndedEvent { V = ProtocolJson.ProtocolVersion, Clean = true });
        Assert.False(vm.IsRunning);
    }

    [Fact]
    public void Send_multiplier_is_a_safe_no_op_when_no_session_runs()
    {
        var vm = new SessionViewModel();

        vm.SendMultiplier(0); // idle, no client - must not throw

        Assert.False(vm.IsRunning);
    }

    [Fact]
    public void Send_jump_is_a_safe_no_op_when_no_session_runs()
    {
        var vm = new SessionViewModel();

        vm.SendJump("+1d"); // idle, no client - must not throw

        Assert.False(vm.IsRunning);
    }

    [Fact]
    public void Request_stop_is_a_safe_no_op_when_no_session_runs()
    {
        var vm = new SessionViewModel();

        vm.RequestStop(); // idle, no client - must not throw

        Assert.False(vm.IsRunning);
    }

    [Fact]
    public void Custom_speed_surfaces_an_error_for_a_bad_value_and_clears_it_on_a_good_one()
    {
        var vm = new SessionViewModel();
        vm.Apply(State("2038-01-19T03:14:07", "2026-09-02T00:00:00", bias: 0, multiplier: 60)); // running

        vm.SetCustomSpeed("not a number");
        Assert.Equal("speed.invalid", vm.InFlightErrorKey); // a bad value is surfaced, not a silent no-op
        Assert.True(vm.HasInFlightError);

        vm.SetCustomSpeed("500"); // a fresh, valid attempt clears the error
        Assert.False(vm.HasInFlightError);
        Assert.True(vm.IsRunning); // and never ends the session
    }

    [Fact]
    public void Custom_speed_refuses_a_rate_the_clock_cannot_survive()
    {
        // R2-K2: the box used to accept any non-negative long, so a number typed here could walk the
        // fake clock out of the representable date range mid-session, after which one channel wrapped
        // and another silently fell back to the REAL clock. The core refuses it too - this is the
        // local courtesy that turns a wire rejection into a readable message next to the box.
        var vm = new SessionViewModel();
        vm.Apply(State("2038-01-19T03:14:07", "2026-09-02T00:00:00", bias: 0, multiplier: 60));

        vm.SetCustomSpeed(SessionViewModel.MaxSpeed.ToString(CultureInfo.InvariantCulture));
        Assert.False(vm.HasInFlightError, "the bound itself is allowed");

        vm.SetCustomSpeed((SessionViewModel.MaxSpeed + 1).ToString(CultureInfo.InvariantCulture));
        Assert.Equal("speed.invalid", vm.InFlightErrorKey);
        Assert.True(vm.IsRunning); // refusing one command never ends the session
    }

    [Fact]
    public void Custom_speed_is_a_safe_no_op_when_no_session_runs()
    {
        var vm = new SessionViewModel();

        vm.SetCustomSpeed("abc"); // idle, no client - must not throw or set an error

        Assert.False(vm.HasInFlightError);
        Assert.False(vm.IsRunning);
    }

    [Fact]
    public async Task Watchdog_fires_when_the_core_stops_emitting()
    {
        // The core beats a `state` heartbeat every ~1 s. If it goes silent (hung with the pipe still open),
        // the idle watchdog must fire so the UI does not hang in "running" forever. Modelled with a channel
        // that emits once then never completes - a short timeout stands in for the real 15 s.
        var vm = new SessionViewModel();
        var channel = Channel.CreateUnbounded<ChronoEvent>();
        await channel.Writer.WriteAsync(State("2038-01-19T03:14:07", "2026-08-26T00:00:00", bias: 0, multiplier: 60), TestContext.Current.CancellationToken);

        var fired = await CoreSession.PumpAsync(channel.Reader, vm.Apply, TimeSpan.FromMilliseconds(150));

        Assert.True(fired); // the idle watchdog fired
        Assert.Equal("2038-01-19T03:14:07", vm.Fake.Wall); // the event before the silence was still applied
    }

    [Fact]
    public async Task Watchdog_does_not_fire_when_the_stream_completes()
    {
        // A clean end (the core exited, or Stop disposed the client) completes the channel - NOT a watchdog
        // fire, even with a generous timeout, because completion is observed immediately.
        var vm = new SessionViewModel();
        var channel = Channel.CreateUnbounded<ChronoEvent>();
        await channel.Writer.WriteAsync(State("2038-01-19T03:14:07", "2026-08-26T00:00:00", bias: 0, multiplier: 60), TestContext.Current.CancellationToken);
        channel.Writer.Complete();

        var fired = await CoreSession.PumpAsync(channel.Reader, vm.Apply, TimeSpan.FromSeconds(30));

        Assert.False(fired); // completed normally
        Assert.Equal("2038-01-19T03:14:07", vm.Fake.Wall);
    }

    /// <summary>
    /// 🔴 The watchdog must time the gap BETWEEN events, not the gap plus however long the handler took.
    ///
    /// It used to arm a timer before each wait and let it run through the handling loop - and the
    /// handler runs on the UI thread by design, so a stall there cancelled the token while events were
    /// arriving perfectly well. `CancelAfter` does not un-cancel an already-cancelled source, so the
    /// next wait threw at once and the session was reported as "core not responding": a statement about
    /// the CORE, made because of a stall in the interface (rule 4).
    ///
    /// Modelled with a handler slower than the window, on a stream that keeps delivering.
    /// </summary>
    [Fact]
    public async Task Watchdog_measures_the_gap_between_events_not_the_time_spent_handling_them()
    {
        var channel = Channel.CreateUnbounded<ChronoEvent>();
        for (var i = 0; i < 3; i++)
        {
            await channel.Writer.WriteAsync(
                State("2038-01-19T03:14:07", "2026-08-26T00:00:00", bias: 0, multiplier: 60),
                TestContext.Current.CancellationToken);
        }

        channel.Writer.Complete();

        var handled = 0;
        var fired = await CoreSession.PumpAsync(
            channel.Reader,
            _ =>
            {
                handled++;
                Thread.Sleep(80); // longer than the window below, as a parked UI thread would be
            },
            TimeSpan.FromMilliseconds(50));

        Assert.Equal(3, handled);
        Assert.False(fired, "the stream was delivering the whole time - the handler was simply slow");
    }

    /// <summary>
    /// A command the core rejects mid-session says what did not happen, not that nothing started.
    /// </summary>
    /// <remarks>
    /// 🔴 The core sends one key whether a bad moment arrives with the start command or with a jump, and
    /// both of its texts ended "the session did not start" - so the panel printed that denial directly
    /// under a status line reading "Running". The core's own comment on the rate path says "the session
    /// keeps running at the rate it had". Only the surface knows which command an error answered, so only
    /// the surface can pick the wording.
    /// </remarks>
    [Fact]
    public void A_rejected_in_flight_command_says_what_did_not_happen()
    {
        var vm = SessionStates.Running();

        vm.Apply(Error("moment.invalid"));

        Assert.True(vm.IsRunning, "an in-flight rejection never ends the session");
        Assert.True(vm.HasInFlightError);
        Assert.Equal("moment.invalid_in_flight", vm.InFlightErrorKey);

        vm.Apply(Error("time.bad_multiplier"));

        Assert.True(vm.IsRunning);
        Assert.Equal("time.bad_multiplier_in_flight", vm.InFlightErrorKey);

        // A reason with no start-time tail on it passes through untouched - the mapping is two entries,
        // not a translation layer over every key the core can send.
        vm.Apply(Error("moment.unsupported_kind"));

        Assert.Equal("moment.unsupported_kind", vm.InFlightErrorKey);
    }

    /// <summary>
    /// The pairing held from BOTH ends, in both languages: the start reason keeps the tail that is true
    /// there, and the in-flight reason does not have it. Without the second half a new key could quietly
    /// be written as a copy of the old one and the contradiction would be back with a longer name.
    /// </summary>
    [Fact]
    public void The_in_flight_reasons_drop_the_start_tail_and_the_start_reasons_keep_it()
    {
        (string Culture, string Tail)[] languages =
        [
            ("en", "did not start"),
            ("pl", "nie wystartowa"),
        ];

        (string Start, string InFlight)[] pairs =
        [
            ("moment.invalid", "moment.invalid_in_flight"),
            ("time.bad_multiplier", "time.bad_multiplier_in_flight"),
        ];

        foreach (var (culture, tail) in languages)
        {
            var strings = WpfTestHost.Invoke(
                () => ChronoMock.App.Localization.LocalizationService.Load(culture));

            foreach (var (start, inFlight) in pairs)
            {
                var startText = Assert.IsType<string>(strings[start]);
                var inFlightText = Assert.IsType<string>(strings[inFlight]);

                Assert.Contains(tail, startText, StringComparison.OrdinalIgnoreCase);
                Assert.DoesNotContain(tail, inFlightText, StringComparison.OrdinalIgnoreCase);
                Assert.NotEqual(startText, inFlightText);
            }
        }
    }

    [Fact]
    public void A_heartbeat_cannot_put_a_stopping_session_back_into_running()
    {
        // R2-W4: Stop is asynchronous - the core keeps heartbeating for up to its grace period. Every one
        // of those heartbeats used to reset the status to "running" and bring the in-flight controls back,
        // so a pressed Stop looked ignored.
        Assert.False(SessionViewModel.CanReturnToRunning(SessionStatusKind.Stopping));
    }

    [Fact]
    public void Only_pre_stop_statuses_let_a_heartbeat_report_running()
    {
        // Pinned over the WHOLE enum, so a status added later has to make this decision explicitly rather
        // than inherit "a heartbeat may resurrect me" by default.
        var mayReturn = new[]
        {
            SessionStatusKind.Idle,
            SessionStatusKind.Connecting,
            SessionStatusKind.Running,
        };

        foreach (var kind in Enum.GetValues<SessionStatusKind>())
        {
            Assert.Equal(mayReturn.Contains(kind), SessionViewModel.CanReturnToRunning(kind));
        }
    }

    [Fact]
    public void Ended_still_lands_after_a_stop_so_its_final_facts_are_not_lost()
    {
        // The companion guarantee to the two above: Stopping blocks the heartbeat, but must NOT block
        // `ended`, which carries the core's authoritative end timing, the target's exit code and any
        // cleanup residue. That is why the Stopping rule is its own predicate and not part of IsTerminal.
        Assert.True(SessionViewModel.CanReturnToRunning(SessionStatusKind.Running));

        var vm = new SessionViewModel();
        vm.Apply(new EndedEvent
        {
            V = ProtocolJson.ProtocolVersion,
            Clean = true,
            TargetExitCode = 7,
            ResidueKeys = ["cleanup.chromium_profile_left"],
        });

        Assert.Equal(SessionStatusKind.Ended, vm.StatusKind);
        Assert.Equal(7, vm.Result.TargetExitCode);
        Assert.Single(vm.Result.ResidueKeys);
    }
}
