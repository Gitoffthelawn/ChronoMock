using ChronoMock.App;
using ChronoMock.Protocol;

namespace ChronoMock.App.Tests;

/// <summary>
/// One event, one record and one reading of the report's texts, as the tests of a session's parts
/// need them - the smallest thing the core could have sent, with only what a test is about left to it.
/// </summary>
internal static class SessionSamples
{
    internal static StateEvent State(
        string fakeWall, string realWall, int bias, long multiplier,
        long elapsedRealMs = 0, long elapsedFakeMs = 0) => new()
        {
            V = ProtocolJson.ProtocolVersion,
            Fake = new Clock { Wall = fakeWall, ZoneBiasMin = bias },
            Real = new Clock { Wall = realWall, ZoneBiasMin = bias },
            Multiplier = multiplier,
            ElapsedRealMs = elapsedRealMs,
            ElapsedFakeMs = elapsedFakeMs,
        };

    /// <summary>A fake translator: known format templates for the keys under test, echoing the key otherwise
    /// (which is also the production fallback for a missing key). This keeps BuildSummary testable without
    /// WPF.</summary>
    internal static Func<string, string> SummaryTexts()
    {
        var map = new Dictionary<string, string>(StringComparer.Ordinal)
        {
            ["report.unreliable_banner"] = "!! UNRELIABLE EVIDENCE - not proof",
            ["report.title"] = "Chrono Mock - session report",
            ["report.vanish_detail"] = "suspected single-instance app: {0} - lived {1} ms",
            ["report.session_reached"] = "fake clock reached {0}",
            ["report.elapsed"] = "real {0}s, fake {1}s",
            ["report.processes"] = "processes: {0}",
            ["report.target_exit"] = "target exited with code",
            ["report.cleanup"] = "not fully cleaned up",
            ["cleanup.chromium_profile_left"] = "temp profile left behind",
            ["report.requested"] = "requested: {0} (zone {1}, mode {2})",
            ["mode.x60"] = "×60",
            // The shipped reading, so a test that prints a mode prints what a reader would see. It said
            // "Flowing" until 2026-09-12, and nothing here reddened when the label changed - this stub is
            // its own dictionary, which is right for the test and worth saying out loud: the label itself
            // is guarded by XamlResourceKeyTests and by the renders, not from in here.
            ["mode.flow"] = "×1",
            // The covered/observed rows of the copied summary fold their read count in through this -
            // without it a summary test would read the key back and pass or fail for the wrong reason.
            ["coverage.reads"] = "{0} - read {1} times",
            ["coverage.reads_one"] = "{0} - read once",
        };
        return key => map.TryGetValue(key, out var value) ? value : key;
    }

    internal static VerdictEvent Verdict(string verdict, string reasonKey, bool refuseStart = false) => new()
    {
        V = ProtocolJson.ProtocolVersion,
        Verdict = verdict,
        ReasonKey = reasonKey,
        RefuseStart = refuseStart,
    };

    internal static CoverageEvent Coverage(uint pid, string channel, long calls) => new()
    {
        V = ProtocolJson.ProtocolVersion,
        Pid = pid,
        Covered = [new CoveredChannel { Channel = channel, Calls = calls }],
    };

    internal static SessionRecord HistoryRecord(
        string name, string moment = "2038-01-19T03:14:07", int bias = -120,
        string mode = "multiplier", long? multiplier = 60) => new()
        {
            TargetPath = $@"C:\apps\{name}.exe",
            MomentLocal = moment,
            TzBiasMin = bias,
            Mode = mode,
            Multiplier = multiplier,
            Verdict = "works",
            EndedAtUtc = "2026-08-25T09:00:00Z",
        };
}
