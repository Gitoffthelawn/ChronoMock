using ChronoMock.App;
using static ChronoMock.App.Tests.SessionSamples;

namespace ChronoMock.App.Tests;

/// <summary>
/// Past sessions: what the panel and the store make of a session that ended, was removed or was
/// cleared, and what setting one up again fills the form with.
/// </summary>
public class HistoryViewModelTests
{
    [Fact]
    public void Load_from_history_fills_the_setup_and_does_not_start()
    {
        var vm = new SessionViewModel();

        vm.LoadFromHistory(HistoryRecord("Ledger", moment: "2040-06-15T08:30:00", bias: 300, mode: "frozen", multiplier: null));

        Assert.Equal(@"C:\apps\Ledger.exe", vm.Setup.TargetPath);
        Assert.Equal("2040-06-15T08:30:00", vm.Setup.Moment.Canonical);
        Assert.Equal(300, vm.Setup.SelectedZone.BiasMinutes);
        Assert.Equal("frozen", vm.Setup.SelectedMode.Mode);
        Assert.Equal(SessionStatusKind.Idle, vm.StatusKind); // rule 7: fills the form, never starts a session
    }

    /// <summary>
    /// Repeating a session has to repeat the SESSION. Five inputs decide what a run does and none of them
    /// used to be recorded - the arguments, the working folder and the three switches - so a load filled
    /// four fields and left the other five holding whatever the form had, producing a third setup that was
    /// never run and never recorded, silently. Scale-QPC is the expensive one: it decides whether the
    /// target's elapsed counters move at all.
    /// </summary>
    [Fact]
    public void Load_from_history_restores_every_input_that_changes_what_a_session_does()
    {
        var vm = new SessionViewModel();
        // Leave the form holding the OPPOSITE of the record, so a field that is not restored stands out.
        vm.Setup.TargetArgs = "--from-the-previous-run";
        vm.Setup.WorkingFolder = @"C:\previous";
        vm.Setup.ScaleDuration = false;
        vm.Setup.ScaleQpc = false;
        vm.Setup.ScaleWaits = false;
        vm.Setup.ForceStart = false;
        vm.Setup.ReachEmbedded = true; // the default, so the record has to carry the opt-out back
        vm.Setup.KeepBackgroundTimers = false;
        vm.Setup.GeckoSandboxOff = false;

        var record = HistoryRecord("Ledger") with
        {
            TargetArgs = "--seed 7 --headless",
            WorkingFolder = @"C:\apps\data",
            ScaleDuration = true,
            ScaleQpc = true,
            ScaleWaits = true,
            Force = true,
            Embedded = false,
            KeepBackgroundTimers = true,
            GeckoSandboxOff = true,
        };
        vm.LoadFromHistory(record);

        Assert.Equal("--seed 7 --headless", vm.Setup.TargetArgs);
        Assert.Equal(@"C:\apps\data", vm.Setup.WorkingFolder);
        Assert.True(vm.Setup.ScaleDuration);
        Assert.True(vm.Setup.ScaleQpc);
        Assert.True(vm.Setup.ScaleWaits);
        Assert.True(vm.Setup.ForceStart);
        Assert.False(vm.Setup.ReachEmbedded);
        Assert.True(vm.Setup.KeepBackgroundTimers);
        Assert.True(vm.Setup.GeckoSandboxOff);
        Assert.False(vm.History.HasNote, "everything was on offer, so there is nothing to report");
    }

    /// <summary>
    /// A zone or a speed the catalogues no longer offer cannot be filled in, and leaving the CURRENT one
    /// standing without a word made the form claim to be the recorded session while one of its two decisive
    /// fields belonged to whatever was there before. Reachable when a record predates a change to either
    /// closed list.
    /// </summary>
    [Fact]
    public void Load_from_history_says_what_it_could_not_fill_in()
    {
        var vm = new SessionViewModel();
        var keptZone = vm.Setup.SelectedZone;
        var keptMode = vm.Setup.SelectedMode;

        // 999 is not a bias any zone option carries, and no mode option is x777.
        vm.LoadFromHistory(HistoryRecord("Ledger", bias: 999, mode: "multiplier", multiplier: 777));

        Assert.Equal("history.load_zone_and_mode_missing", vm.History.NoteKey);
        Assert.True(vm.History.HasNote);
        Assert.Equal(keptZone, vm.Setup.SelectedZone); // unchanged, and now said out loud
        Assert.Equal(keptMode, vm.Setup.SelectedMode);
        Assert.Equal(@"C:\apps\Ledger.exe", vm.Setup.TargetPath); // what DID load stays loaded
    }

    /// <summary>One missing field names that field alone, so the reader knows which box to set.</summary>
    [Fact]
    public void Load_from_history_names_the_one_field_it_could_not_fill()
    {
        var vm = new SessionViewModel();

        vm.LoadFromHistory(HistoryRecord("Ledger", bias: 999));
        Assert.Equal("history.load_zone_missing", vm.History.NoteKey);

        vm.LoadFromHistory(HistoryRecord("Ledger", multiplier: 777));
        Assert.Equal("history.load_mode_missing", vm.History.NoteKey);

        vm.LoadFromHistory(HistoryRecord("Ledger"));
        Assert.Equal(string.Empty, vm.History.NoteKey); // a clean load clears the note
    }

    [Fact]
    public void Load_from_history_is_ignored_while_a_session_runs()
    {
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Apply(State("2038-01-19T03:14:07", "2026-08-25T00:00:00", bias: 0, multiplier: 60)); // running

        vm.LoadFromHistory(HistoryRecord("Other", moment: "2000-01-01T00:00:00", bias: 0, mode: "flow", multiplier: null));

        Assert.Equal(@"C:\apps\Ledger.exe", vm.Setup.TargetPath); // unchanged - a run is in progress
    }

    [Fact]
    public void Constructor_loads_existing_history_newest_first()
    {
        var store = new InMemorySessionHistoryStore();
        store.Append(HistoryRecord("Alpha")); // oldest
        store.Append(HistoryRecord("Beta"));  // newest

        var vm = new SessionViewModel(store);

        Assert.Equal("Beta.exe", vm.History.Records[0].TargetName); // newest first
        Assert.Equal("Alpha.exe", vm.History.Records[1].TargetName);
        Assert.True(vm.History.HasRecords);
    }

    [Fact]
    public async Task Record_session_prepends_to_the_panel_and_persists()
    {
        var store = new InMemorySessionHistoryStore();
        var vm = new SessionViewModel(store);
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");
        vm.Apply(Verdict("works", "verdict.works.covered"));

        await vm.RecordSessionAsync();

        Assert.Equal("Ledger.exe", vm.History.Records[0].TargetName); // prepended for the panel
        Assert.Equal("Ledger.exe", Assert.Single(store.Load()).TargetName); // persisted to the store
    }

    /// <summary>The panel's collection is bound to the window, so it must be updated on the thread that
    /// called in - only the file write may leave it. The store here blocks inside Append, so the assertion
    /// runs while the write is still in flight: the entry has to be on the panel ALREADY. That is what
    /// fails if someone takes the obvious-looking shortcut and wraps the whole method in Task.Run, which
    /// WPF rejects at runtime with a collection-changed-from-the-wrong-thread failure that no test over an
    /// unbound collection would ever see.
    ///
    /// Checking a thread id instead does NOT work, and was tried: a Task.Run whose body is quick finishes
    /// before the await, the continuation then runs synchronously on the same thread, and the test passes
    /// whether the code is right or wrong.</summary>
    [Fact]
    public async Task Record_session_puts_the_entry_on_the_panel_before_the_write_finishes()
    {
        var store = new GatedHistoryStore();
        var vm = new SessionViewModel(store);
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");

        var recording = vm.RecordSessionAsync();

        Assert.Single(vm.History.Records);   // on the panel already - the mutation did not wait for the write
        Assert.Empty(store.Load());  // and the write really is still blocked

        store.Release();
        await recording;
        Assert.Single(store.Load());
    }

    /// <summary>History store whose writes block until the test releases them, so a test can look at the
    /// panel while a write is still in flight. Bounded, so a write made on the caller's thread by mistake
    /// costs the test five seconds and a red assertion rather than a hang.</summary>
    private sealed class GatedHistoryStore(params SessionRecord[] seeded) : ISessionHistoryStore
    {
        private readonly System.Threading.ManualResetEventSlim _gate = new(false);
        private readonly List<SessionRecord> _records = [.. seeded];

        public void Release() => _gate.Set();

        public IReadOnlyList<SessionRecord> Load()
        {
            lock (_records)
            {
                return [.. _records];
            }
        }

        public void Append(SessionRecord record) => Write(() => _records.Add(record));

        public void Remove(SessionRecord record) => Write(() => _records.Remove(record));

        public void Clear() => Write(_records.Clear);

        private void Write(Action change)
        {
            _gate.Wait(TimeSpan.FromSeconds(5));
            lock (_records)
            {
                change();
            }
        }
    }

    /// <summary>
    /// R4/13: removing a row and clearing the log wrote the file on the caller's thread - the UI thread, where
    /// the replace sleeps between retries while another instance holds the file, and where the instance gate
    /// added for R4-N49 would wait. Both now change the panel at once and leave only the write to the pool,
    /// exactly like recording a session.
    /// </summary>
    [Fact]
    public async Task Removing_and_clearing_history_change_the_panel_without_waiting_for_the_write()
    {
        var store = new GatedHistoryStore(HistoryRecord("Alpha"), HistoryRecord("Beta"));
        var vm = new SessionViewModel(store);

        var removal = vm.History.RemoveAsync(vm.History.Records.First(r => r.TargetName == "Alpha.exe"));
        Assert.False(removal.IsCompleted, "the caller must not wait for the store");
        Assert.Equal("Beta.exe", Assert.Single(vm.History.Records).TargetName);

        var clearing = vm.History.ClearAsync();
        Assert.False(clearing.IsCompleted, "the caller must not wait for the store");
        Assert.Empty(vm.History.Records);

        store.Release();
        await Task.WhenAll(removal, clearing);
        Assert.Empty(store.Load());
    }

    [Fact]
    public async Task Remove_from_history_drops_it_from_the_panel_and_the_store()
    {
        var store = new InMemorySessionHistoryStore();
        store.Append(HistoryRecord("Alpha"));
        store.Append(HistoryRecord("Beta"));
        var vm = new SessionViewModel(store);
        Assert.Equal(2, vm.History.Records.Count);

        await vm.History.RemoveAsync(vm.History.Records.First(r => r.TargetName == "Alpha.exe"));

        Assert.Equal("Beta.exe", Assert.Single(vm.History.Records).TargetName);
        Assert.Single(store.Load());
    }

    [Fact]
    public async Task Clear_history_empties_the_panel_and_the_store()
    {
        var store = new InMemorySessionHistoryStore();
        store.Append(HistoryRecord("Alpha"));
        var vm = new SessionViewModel(store);
        Assert.True(vm.History.HasRecords);

        await vm.History.ClearAsync();

        Assert.Empty(vm.History.Records);
        Assert.Empty(store.Load());
        Assert.False(vm.History.HasRecords);
    }

    [Fact]
    public async Task Record_session_caps_the_panel_at_the_maximum()
    {
        var vm = new SessionViewModel();
        vm.Setup.SetTarget(@"C:\apps\Ledger.exe");

        for (int i = 0; i < SessionHistoryLimits.Max + 5; i++)
        {
            await vm.RecordSessionAsync();
        }

        Assert.Equal(SessionHistoryLimits.Max, vm.History.Records.Count);
    }
}
