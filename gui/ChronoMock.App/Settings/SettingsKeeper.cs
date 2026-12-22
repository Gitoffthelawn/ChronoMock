using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).

namespace ChronoMock.App.Settings;

/// <summary>
/// The settings of the running window: what they are now, and the one way to change them. A choice holds from
/// the moment it is made, and its write follows in the background - on a machine with a virus scanner in the
/// loop a write can take longer than a click should.
/// </summary>
public sealed class SettingsKeeper
{
    /// <summary>How long a closing window waits for its place, and a choice made just before it, to be written.
    /// That takes milliseconds, so this is only ever reached with the file held by somebody else, and it is
    /// longer than one write takes to give up on them.</summary>
    private static readonly TimeSpan CloseWait = TimeSpan.FromSeconds(3);

    private readonly ISettingsStore _store;
    private Task _writes = Task.CompletedTask;

    // The choices that could not be written, to go with the next one. Only the writes touch it, one at a time.
    private Func<AppSettings, AppSettings>? _unsaved;

    // Whether the history is off because the settings could not be read, not because somebody chose it.
    private bool _historyUnknown;

    public SettingsKeeper(ISettingsStore store)
    {
        ArgumentNullException.ThrowIfNull(store);
        _store = store;
        var read = store.Load();
        Current = read.Settings;
        Readable = read.Readable;
        _historyUnknown = !read.Readable;
    }

    /// <summary>The choices in force in this window.</summary>
    public AppSettings Current { get; private set; }

    /// <summary>False when the settings file could not be read as the window opened, so what is in force are
    /// not the user's choices.</summary>
    public bool Readable { get; }

    /// <summary>Why a choice in force is not in the file, as a translation key or the system's own words. Empty
    /// while every choice is there.</summary>
    internal string SaveError { get; private set; } = string.Empty;

    /// <summary>Where a settings file this build cannot read was moved, empty while none was. Known from the
    /// write that moved it until the application closes.</summary>
    internal string SetAside { get; private set; } = string.Empty;

    /// <summary>Raised on the caller's thread when a choice changed, and again when its write is over.</summary>
    internal event EventHandler? Changed;

    /// <summary>Whether the history is off only because nobody can tell if the user wants it.</summary>
    internal bool IsHistoryOffUnread => _historyUnknown && Current.KeepHistory == false;

    /// <summary>
    /// Translation key for why finished sessions are not saved, empty while they are.
    /// </summary>
    /// <remarks>
    /// 🔴 Settings that cannot be read leave the history OFF. The file may say so, and a session saved against
    /// that choice names the application somebody tested on a machine they asked not to keep it on. A session
    /// missing from the history can be run again, one written there cannot be unwritten.
    /// </remarks>
    internal string HistoryOffKey => (Current.KeepHistory ?? true, IsHistoryOffUnread) switch
    {
        (true, _) => string.Empty,
        (false, true) => "history.off_unreadable",
        _ => "history.off",
    };

    /// <summary>Make a choice: in force at once, then written after the ones made before it. Never throws for
    /// a file that cannot be written - <see cref="SaveError"/> says why.</summary>
    internal async Task ChangeAsync(Func<AppSettings, AppSettings> change)
    {
        ArgumentNullException.ThrowIfNull(change);
        var before = Current;
        Current = change(before);
        _historyUnknown = _historyUnknown && Current.KeepHistory == before.KeepHistory;
        Changed?.Invoke(this, EventArgs.Empty);

        var write = WriteAfterAsync(_writes, change);
        _writes = write;
        var (error, setAside) = await write.ConfigureAwait(true);
        SaveError = error;
        SetAside = setAside.Length > 0 ? setAside : SetAside;
        Changed?.Invoke(this, EventArgs.Empty);
    }

    private async Task<(string Error, string SetAside)> WriteAfterAsync(Task before, Func<AppSettings, AppSettings> change)
    {
        // Nothing here comes back to the window's thread: a closing window waits on it for this very task.
        await before.ConfigureAwait(ConfigureAwaitOptions.SuppressThrowing);
        return await Task.Run(() => Write(change)).ConfigureAwait(false);
    }

    /// <summary>Write a choice together with the ones before it that could not be. A choice of its own, written
    /// alone, would take the failure off the screen with an earlier one still in this window only.</summary>
    private (string Error, string SetAside) Write(Func<AppSettings, AppSettings> change)
    {
        var all = _unsaved is { } earlier ? s => change(earlier(s)) : change;
        try
        {
            var setAside = _store.Change(all);
            _unsaved = null;
            return (string.Empty, setAside);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            _unsaved = all;
            return (e is FileBusyException ? "settings.busy" : e.Message, string.Empty);
        }
    }

    /// <summary>Remember where the window stands, on its way out: after the choices still being written, and off
    /// the window's thread. Over when it is written, or after <see cref="CloseWait"/>.</summary>
    internal async Task RememberAsync(WindowPlacement placement)
    {
        var remembered = RememberAfterAsync(_writes, placement);
        _writes = remembered;
        var first = await Task.WhenAny(remembered, Task.Delay(CloseWait)).ConfigureAwait(false);
        await first.ConfigureAwait(false);
    }

    private async Task RememberAfterAsync(Task before, WindowPlacement placement)
    {
        await before.ConfigureAwait(ConfigureAwaitOptions.SuppressThrowing);
        await Task.Run(() => _store.Remember(placement)).ConfigureAwait(false);
    }
}
