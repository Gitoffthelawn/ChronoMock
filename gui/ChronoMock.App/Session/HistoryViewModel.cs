using System.Collections.ObjectModel;

namespace ChronoMock.App;

/// <summary>
/// Past sessions, as the history section shows them (docs/04 section 6): the rows, the one chosen, and what
/// went wrong with the store. It records, removes and clears - filling the form from a row is the session's
/// (<see cref="SessionViewModel.LoadFromHistory"/>), because that has to leave a finished result first.
/// </summary>
/// <remarks>
/// <see cref="Records"/> is bound to the window, so it is changed on the caller's thread. Only the WRITE goes
/// to the pool, because <c>FileSessionHistoryStore.Append</c> ends in a move-retry loop that sleeps 20, 40,
/// 60, 80 and 100 ms while the destination is locked - two portable instances finishing at once park the
/// dispatcher for up to ~300 ms exactly as the panel says "session ended". Measured without contention the
/// whole append cycle is about 5 ms at the 50-record cap, so this is about the contended case, not the
/// ordinary one. Moving a whole method off the UI thread, which is the obvious-looking fix, is wrong: the
/// collection would then be changed from a pool thread and WPF refuses that outright.
/// </remarks>
public sealed class HistoryViewModel : ObservableObject
{
    private readonly ISessionHistoryStore _store;
    private string _error = string.Empty;
    private string _setAside = string.Empty;
    private string _noteKey = string.Empty;
    private string _leftOutKey = string.Empty;
    private SessionRecord? _selected;

    internal HistoryViewModel(ISessionHistoryStore store)
    {
        _store = store;
        Records.CollectionChanged += (_, _) =>
        {
            RaisePropertyChanged(nameof(HasRecords));
            RaisePropertyChanged(nameof(ShowsSection));
        };
        foreach (var record in _store.Load())
        {
            Records.Insert(0, record); // newest first for display
        }
    }

    /// <summary>Past sessions, newest first. Loaded from the store on construction and prepended as each
    /// session ends.</summary>
    public ObservableCollection<SessionRecord> Records { get; } = [];

    /// <summary>True when there is at least one recorded session.</summary>
    public bool HasRecords => Records.Count > 0;

    /// <summary>Whether the history section is on the screen: while there is a recorded session, while it
    /// has to say where an unreadable history went - a clear that moved one leaves no rows, and the section
    /// that would say so used to go with them (R5-D73) - and while a write failed, for the same reason: a
    /// clear or the removal of the last row that the store refused took the section and its reason away. A
    /// session that was left out says so here too, also when it would have been the first.</summary>
    public bool ShowsSection => HasRecords || HasSetAside || HasError || WasLeftOut;

    /// <summary>Raw detail when the history could not be written (e.g. a read-only drive), empty
    /// otherwise. Surfaced, never swallowed (rule 6).</summary>
    public string Error
    {
        get => _error;
        private set
        {
            if (Set(ref _error, value))
            {
                RaisePropertyChanged(nameof(HasError));
                RaisePropertyChanged(nameof(ShowsSection));
            }
        }
    }

    /// <summary>True when a history write failed - the panel shows the reason (rule 6).</summary>
    public bool HasError => _error.Length > 0;

    /// <summary>Where recording this session moved a history this version cannot read, empty when it moved
    /// none (R5-D73). The move kept the old history (rule 7) and said nothing about it, so the panel opened on
    /// one row and the reader had no way to know their earlier sessions were kept, or where.</summary>
    public string SetAside
    {
        get => _setAside;
        private set
        {
            if (Set(ref _setAside, value))
            {
                RaisePropertyChanged(nameof(HasSetAside));
                RaisePropertyChanged(nameof(ShowsSection));
            }
        }
    }

    /// <summary>True when recording this session set an unreadable history aside - the panel says where.</summary>
    public bool HasSetAside => _setAside.Length > 0;

    /// <summary>Translation key for what filling the form from a row could not fill in, empty when it filled
    /// everything. Separate from <see cref="Error"/>, which is about a failed write and is rendered after a
    /// "could not save" lead-in that would be wrong here.</summary>
    public string NoteKey
    {
        get => _noteKey;
        internal set { if (Set(ref _noteKey, value)) { RaisePropertyChanged(nameof(HasNote)); } }
    }

    /// <summary>True when the last row used left a field of the form it could not fill.</summary>
    public bool HasNote => _noteKey.Length > 0;

    /// <summary>The recorded session chosen in the history well, or null. Choosing one does nothing by itself
    /// (untouchable rule 7) - the actions under the well act on it, and setting it up again fills the form and
    /// never starts a session.</summary>
    public SessionRecord? Selected
    {
        get => _selected;
        set { if (Set(ref _selected, value)) { RaisePropertyChanged(nameof(HasSelected)); } }
    }

    /// <summary>True while a recorded session is chosen - the actions that need one bind their IsEnabled here.</summary>
    public bool HasSelected => _selected is not null;

    /// <summary>Translation key for why sessions that end from now on are not saved, empty while they are. Set
    /// by the window from the settings.</summary>
    internal string OffKey { get; set; } = string.Empty;

    /// <summary>Translation key for why the session that has just ended is not in the history, empty when it is.
    /// Taken as the session ends, because the setting can change while its result is on the screen and what
    /// happened to that session does not.</summary>
    public string LeftOutKey
    {
        get => _leftOutKey;
        private set
        {
            if (Set(ref _leftOutKey, value))
            {
                RaisePropertyChanged(nameof(WasLeftOut));
                RaisePropertyChanged(nameof(ShowsSection));
                RaisePropertyChanged(nameof(NewSessionNoteKey));
            }
        }
    }

    /// <summary>True when the session that has just ended was not saved.</summary>
    public bool WasLeftOut => _leftOutKey.Length > 0;

    /// <summary>Translation key for what a new session leaves behind: the note promises that the record of
    /// this one stays, which is only true of a session that has one.</summary>
    public string NewSessionNoteKey => WasLeftOut ? "result.new_session_note_unsaved" : "result.new_session_note";

    /// <summary>Record a session that has just ended: prepend it to the panel and persist it - or say why it is
    /// not kept. A write failure is surfaced, never swallowed (rule 6, docs/04 section 7).</summary>
    internal async Task RecordAsync(SessionRecord record)
    {
        LeftOutKey = OffKey;
        if (WasLeftOut)
        {
            return;
        }

        Records.Insert(0, record);
        while (Records.Count > SessionHistoryLimits.Max)
        {
            Records.RemoveAt(Records.Count - 1); // keep the panel in step with the store's cap
        }

        Error = await _store.AppendAsync(record).ConfigureAwait(true);
        SetAside = _store.TakeSetAside();
    }

    /// <summary>Remove one past session from the panel and the store. Mild and left un-confirmed (zasady/13
    /// section 11) - it is a log entry, and a re-run re-creates one. The row leaves the panel at once, and
    /// the store follows in the background (R4/13).</summary>
    public async Task RemoveAsync(SessionRecord record)
    {
        ArgumentNullException.ThrowIfNull(record);
        Records.Remove(record);
        Error = await _store.RemoveAsync(record).ConfigureAwait(true);
    }

    /// <summary>Remove every past session from the panel and the store. The view confirms first (zasady/13
    /// section 11) - this method just performs it.</summary>
    public async Task ClearAsync()
    {
        Records.Clear();
        Error = await _store.ClearAsync().ConfigureAwait(true);
        // A clear that found the file unreadable moves it aside as an append does, and says so here - read
        // only by the next record, the move was silent now and claimed by a record that moved nothing.
        SetAside = _store.TakeSetAside();
    }

    /// <summary>A new form or a new session: what was said about the last one is over. The note about a field
    /// that did not load belongs to the form the user was about to run, and the moved history to the session
    /// that moved it.</summary>
    internal void ForgetNotes()
    {
        NoteKey = string.Empty;
        SetAside = string.Empty;
        LeftOutKey = string.Empty;
    }
}
