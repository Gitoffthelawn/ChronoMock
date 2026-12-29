using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using System.Text.Json;
using System.Text.Json.Serialization;

namespace ChronoMock.App;

/// <summary>Limits on the local history - it is a convenience log, not an archive.</summary>
public static class SessionHistoryLimits
{
    /// <summary>The most recent sessions kept - older ones are dropped on append.</summary>
    public const int Max = 50;
}

/// <summary>
/// Reads, appends, and prunes the local session history (docs/04 section 6). Local-only, never exported.
/// Injected into <see cref="SessionViewModel"/> so unit tests use an in-memory store and touch no files.
/// </summary>
public interface ISessionHistoryStore
{
    /// <summary>Load the recorded sessions in the order they were written (oldest first). Returns empty for
    /// a missing or corrupt file - a broken history must never crash the app or be silently deleted.</summary>
    IReadOnlyList<SessionRecord> Load();

    /// <summary>Append one session and persist, keeping only the most recent <see cref="SessionHistoryLimits.Max"/>.
    /// Throws <see cref="IOException"/> or <see cref="UnauthorizedAccessException"/> when the location cannot
    /// be written (e.g. a read-only drive) so the caller can say so out loud, never swallow it (rule 6).
    /// <para>
    /// An existing store this build cannot read is SET ASIDE, never written over: <see cref="Load"/>
    /// promises not to delete a broken history, and an append that overwrote it would have broken that
    /// promise one step later.
    /// </para></summary>
    void Append(SessionRecord record);

    /// <summary>Remove one recorded session (matched by value). Same write-failure contract as Append.</summary>
    void Remove(SessionRecord record);

    /// <summary>Remove every recorded session. Same write-failure contract as Append.</summary>
    void Clear();

    /// <summary>
    /// <see cref="Append"/> off the calling thread, answering with the empty string when it was written and
    /// the reason when it was not - the panel shows that reason rather than a dialog (rule 6).
    /// <para>
    /// 🔴 The three changes go to the pool, not only the append. Removing a row and clearing the log wrote the
    /// file on the UI thread, where the replace sleeps between retries while another instance holds the file,
    /// and where the gate between instances (R4-N49) would wait (R4/13). The panel's own list is still changed
    /// by the caller, on its thread - WPF refuses a bound collection changed from anywhere else.
    /// </para>
    /// </summary>
    Task<string> AppendAsync(SessionRecord record) => InBackground(() => Append(record));

    /// <summary><see cref="Remove"/> off the calling thread, answered like <see cref="AppendAsync"/>.</summary>
    Task<string> RemoveAsync(SessionRecord record) => InBackground(() => Remove(record));

    /// <summary><see cref="Clear"/> off the calling thread, answered like <see cref="AppendAsync"/>.</summary>
    Task<string> ClearAsync() => InBackground(Clear);

    /// <summary>Where the last change moved a history this build cannot read, said once and empty after - for
    /// the panel's note (R5-D73). A store that never sets anything aside says nothing.</summary>
    string TakeSetAside() => string.Empty;

    /// <summary>
    /// The exception is carried back as a value rather than rethrown: the message belongs on the panel, and
    /// awaiting a faulted Task.Run would wrap it in an AggregateException-shaped rethrow whose type filter is
    /// easy to get subtly wrong.
    /// </summary>
    private static Task<string> InBackground(Action change) => Task.Run(() =>
    {
        try
        {
            change();
            return string.Empty;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            return ex.Message;
        }
    });
}

/// <summary>In-memory store: the default for a bare view-model and for unit tests, so they touch no files.</summary>
public sealed class InMemorySessionHistoryStore : ISessionHistoryStore
{
    private readonly List<SessionRecord> _records = [];

    public IReadOnlyList<SessionRecord> Load() => [.. _records];

    public void Append(SessionRecord record)
    {
        _records.Add(record);
        if (_records.Count > SessionHistoryLimits.Max)
        {
            _records.RemoveAt(0); // drop the oldest
        }
    }

    public void Remove(SessionRecord record) => _records.Remove(record);

    public void Clear() => _records.Clear();
}

/// <summary>
/// File store: one JSON file, <c>history/sessions.json</c> in the per-user folder (docs/04 section 7). The file
/// wraps the records with a schema and an "unstable" marker while the shape is not frozen - history is
/// local-only, so its shape is not an exchange contract (docs/04 row 27).
/// </summary>
public sealed class FileSessionHistoryStore : ISessionHistoryStore
{
    private const int Schema = 1;
    private const string FileName = "sessions.json";

    /// <summary>The file in the per-user history folder that lists the histories already read in from beside
    /// an executable, one full path a line (R5-D72).</summary>
    internal const string ImportedName = "imported-from.txt";

    private static readonly JsonSerializerOptions Options = new()
    {
        WriteIndented = true,
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull,
    };

    private readonly string _directory;
    private readonly LocalFile _file;

    /// <summary>Where an older build of this copy kept its history, to read in once, or null.</summary>
    private readonly string? _besideExe;

    /// <param name="directory">The folder the history lives in.</param>
    /// <param name="besideExe">A folder an older build kept its history in, beside its executable, read into
    /// this one once (R5-D72), or null when there can be none.</param>
    public FileSessionHistoryStore(string directory, string? besideExe = null)
    {
        _directory = directory;
        _file = new LocalFile(directory, FileName, WriteMutexName, WriteMutexWait, HeldGate.GoAhead, ImportedName);
        _besideExe = besideExe;
    }

    /// <summary>The store for the running app: the per-user history folder, in every copy (R5-D4,
    /// <see cref="WritableFolder"/>). A portable copy reads in the history its older builds kept beside the
    /// executable, once - an installed copy never kept one there.</summary>
    public static FileSessionHistoryStore ForApp() => new(
        WritableFolder.ForApp("history"),
        AppPaths.IsInstalled ? null : Path.Combine(AppContext.BaseDirectory, "history"));

    private string FilePath => _file.FullPath;

    /// <summary>The named mutex every instance takes to change the history. Local scopes it to the user's
    /// session, which is where the file it protects lives.</summary>
    private const string WriteMutexName = @"Local\ChronoMock.History";

    /// <summary>How long to wait for the other instance to finish its append. History is written once
    /// at the end of a session and the whole cycle is milliseconds.</summary>
    private static readonly TimeSpan WriteMutexWait = TimeSpan.FromSeconds(5);

    /// <summary>
    /// The records on disk, or none. A file that cannot be opened even after retrying reads as empty and is
    /// left exactly where it is - unlike an unreadable one, nothing here sets it aside, so the next append
    /// simply tries again.
    /// </summary>
    public IReadOnlyList<SessionRecord> Load()
    {
        ImportBesideExeOnce();
        try
        {
            return ReadFile(out _);
        }
        catch (IOException)
        {
            return [];
        }
    }

    /// <summary>
    /// Read the history an older build kept beside the executable into this one, once (R5-D72) - the history
    /// moved to the per-user folder, and a tester who upgraded a portable copy would otherwise find their
    /// sessions gone. The old file is left exactly where it is (rule 7) and its path goes into
    /// <see cref="ImportedName"/>, so it is never read in twice and a cleared history does not come back.
    /// <para>
    /// Best-effort: a failure leaves the list unmarked, so the next start tries again, and never stops this
    /// one. A history either side that this build cannot read is not merged - into or out of - and not marked.
    /// </para>
    /// </summary>
    private void ImportBesideExeOnce()
    {
        if (_besideExe is null
            || string.Equals(Path.GetFullPath(_besideExe), Path.GetFullPath(_directory), StringComparison.OrdinalIgnoreCase)
            || !File.Exists(Path.Combine(_besideExe, FileName)))
        {
            return;
        }

        var old = new FileSessionHistoryStore(_besideExe);
        try
        {
            // 🔴 Asked BEFORE the gate as well as under it. The old file stays where it is, so it is there on
            // every start, and this runs on the window's thread while it opens: taking the gate just to read
            // "already done" made every start wait up to WriteMutexWait for another instance's write - the
            // wait the history's changes were moved off this thread to avoid (R4/13). Asked again under the
            // gate, because two instances may both see it unmarked and only one may read it in.
            if (AlreadyReadIn(old, out _))
            {
                return;
            }

            _file.UnderGate(() => ImportUnderGate(old));
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            // Left unmarked - the next start tries again, and the old file is untouched either way.
        }
    }

    /// <summary>Whether <paramref name="old"/> is listed in <see cref="ImportedName"/> already, with the list
    /// as read.</summary>
    private bool AlreadyReadIn(FileSessionHistoryStore old, out string[] done)
    {
        var marker = Path.Combine(_directory, ImportedName);
        done = File.Exists(marker) ? File.ReadAllLines(marker) : [];
        return done.Contains(Path.GetFullPath(old.FilePath), StringComparer.OrdinalIgnoreCase);
    }

    private void ImportUnderGate(FileSessionHistoryStore old)
    {
        var marker = Path.Combine(_directory, ImportedName);
        var source = Path.GetFullPath(old.FilePath);
        if (AlreadyReadIn(old, out var done))
        {
            return;
        }

        var theirs = old.ReadFile(out var theirsUnreadable);
        var ours = ReadFile(out var oursUnreadable);
        if (theirsUnreadable || oursUnreadable)
        {
            return;
        }

        if (theirs.Count > 0)
        {
            // Oldest first, as the file keeps them, and a session in both - a history folder copied along with
            // the program - once.
            Write([.. ours.Concat(theirs)
                .DistinctBy(r => (r.EndedAtUtc, r.TargetPath, r.MomentLocal))
                .OrderBy(r => r.EndedAtUtc, StringComparer.Ordinal)
                .TakeLast(SessionHistoryLimits.Max)]);
        }

        // Created here too: an old history with no sessions in it writes nothing above, and without the folder
        // the marker would fail on every start and the import be tried for good.
        Directory.CreateDirectory(_directory);
        LocalFile.Replace(marker, scratch => File.WriteAllLines(scratch, [.. done, source]));
    }

    /// <summary>The records on disk, plus whether there IS a file here that this build could not read -
    /// <see cref="Load"/> answers only the first half, a writer needs both (<see cref="LocalFile.Read"/>).</summary>
    private IReadOnlyList<SessionRecord> ReadFile(out bool unreadable) => _file.Read(Parse, out unreadable) ?? [];

    /// <summary>
    /// The sessions in the file's text, or null when this build cannot read it - a corrupt history must not
    /// crash the app or be deleted, so the reader starts empty and leaves the file be (rule 6).
    /// <para>
    /// The schema gates the file, like the calendar and preset readers (R2-N10). The shape is marked unstable,
    /// so a file written by a later build is not a history this one can read - starting empty and leaving the
    /// file alone beats showing rows misread through an older shape.
    /// </para>
    /// </summary>
    private static IReadOnlyList<SessionRecord>? Parse(string text)
    {
        try
        {
            var file = JsonSerializer.Deserialize<HistoryFile>(text, Options);
            if (file is { Schema: Schema } && file.IsWhole)
            {
                return file.Sessions;
            }

            return null; // a real file, in a shape this build does not speak
        }
        catch (JsonException)
        {
            return null;
        }
    }

    public void Append(SessionRecord record) => _file.UnderGate(() => AppendUnderGate(record));

    /// <summary>Where the last change moved a history this build cannot read, empty when it moved none.</summary>
    private string _setAside = string.Empty;

    /// <summary>
    /// Where an append or a clear moved a history this build cannot read (R5-D73), once: empty the next time.
    /// The move had no word on the panel, which started again with one row, and the reader could not know their
    /// earlier sessions were kept, or where.
    /// </summary>
    public string TakeSetAside() => Interlocked.Exchange(ref _setAside, string.Empty);

    private void AppendUnderGate(SessionRecord record)
    {
        var existing = ReadFile(out var unreadable);
        if (unreadable)
        {
            // Set aside instead of written over (rule 7). Their log survives, they can see where it went,
            // and this session still gets recorded.
            SayWhereItWent(_file.WriteOverUnreadable(AsText([record])));
            return;
        }

        var sessions = new List<SessionRecord>(existing) { record };
        if (sessions.Count > SessionHistoryLimits.Max)
        {
            sessions.RemoveRange(0, sessions.Count - SessionHistoryLimits.Max); // drop the oldest
        }

        Write(sessions);
    }

    /// <summary>Remember where the unreadable history went, for the panel.</summary>
    private void SayWhereItWent(string setAside) => Interlocked.Exchange(ref _setAside, setAside);

    public void Remove(SessionRecord record) => _file.UnderGate(() =>
    {
        // A history this build cannot read has nothing in it this build could have shown, so there is
        // nothing to remove - and writing the remainder would write over it.
        var sessions = new List<SessionRecord>(ReadFile(out var unreadable));

        // By what the file says of it. A record with a list in it equals no copy of itself, only itself.
        var said = Said(record);
        var at = unreadable ? -1 : sessions.FindIndex(session => Said(session) == said);
        if (at >= 0)
        {
            sessions.RemoveAt(at);
            Write(sessions);
        }
    });

    private static string Said(SessionRecord record) => JsonSerializer.Serialize(record, Options);

    /// <summary>
    /// Clear what this build can read. A file it cannot read was never on the panel, so the reader never
    /// chose to delete it: it is set aside, like an append sets it aside, rather than deleted unseen. The
    /// panel can be out of step with the file - a newer build or another instance may have replaced it
    /// since it was loaded.
    /// </summary>
    public void Clear() => _file.UnderGate(() =>
    {
        _ = ReadFile(out var unreadable);
        if (unreadable)
        {
            SayWhereItWent(_file.SetAside());
        }
        else if (File.Exists(FilePath))
        {
            File.Delete(FilePath);
        }
    });

    private void Write(IReadOnlyList<SessionRecord> sessions) => _file.Write(AsText(sessions));

    private static string AsText(IReadOnlyList<SessionRecord> sessions) => JsonSerializer.Serialize(
        new HistoryFile { Schema = Schema, Stability = "unstable", Sessions = sessions }, Options);

    private sealed record HistoryFile
    {
        [JsonPropertyName("schema")] public int Schema { get; init; }

        [JsonPropertyName("stability")] public string Stability { get; init; } = "unstable";

        [JsonPropertyName("sessions")] public IReadOnlyList<SessionRecord> Sessions { get; init; } = [];

        /// <summary>
        /// Whether the list and every row in it are actually there. JSON can say <c>null</c> where the type
        /// says a value always is, and the reader takes it: <c>"sessions": null</c> stopped the application
        /// at start, and <c>[null]</c> or a row with a null text failed later, where that row was drawn or
        /// repeated (R4-N47). Such a file is treated like any other this build cannot read.
        /// </summary>
        [JsonIgnore] public bool IsWhole => Sessions is not null && Sessions.All(row => row is { IsWhole: true });
    }
}
