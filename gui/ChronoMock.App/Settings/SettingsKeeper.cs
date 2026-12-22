using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).

namespace ChronoMock.App.Settings;

/// <summary>How saving a choice went, both empty when there is nothing to say.</summary>
/// <param name="Error">Why the choice could not be written.</param>
/// <param name="SetAside">Where a settings file this build could not read was moved.</param>
public sealed record SettingsWrite(string Error, string SetAside);

/// <summary>
/// The settings of the running window: what they are now, and the one way to change them. A choice holds from
/// the moment it is made, and its write follows in the background - on a machine with a virus scanner in the
/// loop a write can take longer than a click should.
/// </summary>
public sealed class SettingsKeeper
{
    /// <summary>How long a closing window waits for a choice made just before it. The write itself takes
    /// milliseconds, so this is only ever reached with the file held by somebody else.</summary>
    private static readonly TimeSpan CloseWait = TimeSpan.FromSeconds(1);

    private readonly ISettingsStore _store;
    private Task _writes = Task.CompletedTask;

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

    /// <summary>Raised on the caller's thread when a choice changed, before it is written.</summary>
    internal event EventHandler? Changed;

    /// <summary>
    /// Translation key for why finished sessions are not saved, empty while they are.
    /// </summary>
    /// <remarks>
    /// 🔴 Settings that cannot be read leave the history OFF. The file may say so, and a session saved against
    /// that choice names the application somebody tested on a machine they asked not to keep it on. A session
    /// missing from the history can be run again, one written there cannot be unwritten.
    /// </remarks>
    internal string HistoryOffKey => (Current.KeepHistory ?? true, _historyUnknown) switch
    {
        (true, _) => string.Empty,
        (false, true) => "history.off_unreadable",
        _ => "history.off",
    };

    /// <summary>Make a choice: in force at once, then written after the ones made before it. Never throws for
    /// a file that cannot be written - the answer says why.</summary>
    internal async Task<SettingsWrite> ChangeAsync(Func<AppSettings, AppSettings> change)
    {
        ArgumentNullException.ThrowIfNull(change);
        var before = Current;
        Current = change(before);
        _historyUnknown = _historyUnknown && Current.KeepHistory == before.KeepHistory;
        Changed?.Invoke(this, EventArgs.Empty);

        var write = WriteAfterAsync(_writes, change);
        _writes = write;
        return await write.ConfigureAwait(true);
    }

    private async Task<SettingsWrite> WriteAfterAsync(Task before, Func<AppSettings, AppSettings> change)
    {
        // Nothing here comes back to the window's thread: a closing window waits on it for this very task.
        await before.ConfigureAwait(ConfigureAwaitOptions.SuppressThrowing);
        return await Task.Run(() => Write(change)).ConfigureAwait(false);
    }

    private SettingsWrite Write(Func<AppSettings, AppSettings> change)
    {
        try
        {
            return new SettingsWrite(string.Empty, _store.Change(change));
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            return new SettingsWrite(e.Message, string.Empty);
        }
    }

    /// <summary>Remember where the window stands, on its way out: after the choices still being written, but
    /// never holding the close for longer than <see cref="CloseWait"/> on them.</summary>
    internal void Remember(WindowPlacement placement)
    {
        Task.WaitAny([_writes], CloseWait);
        _store.Remember(placement);
    }
}
