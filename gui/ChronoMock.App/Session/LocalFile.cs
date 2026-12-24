using System.Globalization;
using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).

namespace ChronoMock.App;

/// <summary>What a change does when another instance still holds the gate after the wait.</summary>
internal enum HeldGate
{
    /// <summary>Goes ahead without it. For a change nobody can make again: the wait is long beside a write, so
    /// one that runs out means something is wrong rather than busy, and losing the change to be tidy would be
    /// the very failure the gate is there against.</summary>
    GoAhead,

    /// <summary>Changes nothing and throws <see cref="FileBusyException"/>. For a change somebody can repeat,
    /// where going ahead could undo what the other instance is writing.</summary>
    Refuse,
}

/// <summary>Another instance was changing the file for longer than this one waits, so nothing was changed.</summary>
internal sealed class FileBusyException(string path) : IOException($"another instance is changing '{path}'");

/// <summary>
/// One file of the window's own, in the per-user folder (<see cref="WritableFolder"/>): how it is read while
/// somebody else holds it, replaced whole, changed by one instance at a time, and moved out of the way when this
/// build cannot read it. The session history and the settings both keep theirs through here, so the promise
/// that nothing is lost or half-written is one piece of code.
/// </summary>
internal sealed class LocalFile
{
    /// <summary>How many times a read or a replace is tried while the file is held by somebody else
    /// (20 + 40 + 60 + 80 + 100 ms between tries).</summary>
    private const int Attempts = 6;

    /// <summary>Distinguishes concurrent writes from within one process, as the process id does between
    /// instances - together they make every scratch file name unique.</summary>
    private static int _tempCounter;

    private readonly string _directory;
    private readonly string _name;
    private readonly string _gateName;
    private readonly TimeSpan _gateWait;
    private readonly HeldGate _whenHeld;
    private readonly string[] _scratchOf;

    /// <param name="directory">The folder the file lives in, made on the first write.</param>
    /// <param name="name">The file's name.</param>
    /// <param name="gateName">The named mutex every instance takes to change it.</param>
    /// <param name="gateWait">How long to wait for the other instance.</param>
    /// <param name="whenHeld">What a change does when that wait runs out.</param>
    /// <param name="besides">Other files of the same folder written through <see cref="Replace"/>, whose
    /// left-behind scratch files go with this one's.</param>
    internal LocalFile(
        string directory, string name, string gateName, TimeSpan gateWait, HeldGate whenHeld, params string[] besides)
    {
        _directory = directory;
        _name = name;
        _gateName = gateName;
        _gateWait = gateWait;
        _whenHeld = whenHeld;
        _scratchOf = [name, .. besides];
    }

    internal string FullPath => Path.Combine(_directory, _name);

    /// <summary>
    /// The file as <paramref name="parse"/> reads it, or null, plus whether there IS a file here that this build
    /// cannot read - <paramref name="parse"/> answers null for a text it does not understand.
    /// <para>
    /// A reader has nothing to do with the second half. A WRITER does: an unreadable file is still somebody's,
    /// and writing over it is a deletion however quietly it happens.
    /// </para>
    /// <para>
    /// 🔴 A file that is there and cannot be OPENED right now is neither, and throws once the retries are
    /// spent. It used to count as unreadable, so a scanner or a second instance holding it for a moment made
    /// the next append set the whole history aside and start a new one with a single row (R4-N49).
    /// </para>
    /// </summary>
    /// <exception cref="IOException">The file is held by somebody else and stayed held.</exception>
    internal T? Read<T>(Func<string, T?> parse, out bool unreadable)
        where T : class
    {
        for (var attempt = 1; ; attempt++)
        {
            try
            {
                return ReadOnce(parse, out unreadable);
            }
            catch (IOException) when (attempt < Attempts)
            {
                Thread.Sleep(20 * attempt);
            }
        }
    }

    private T? ReadOnce<T>(Func<string, T?> parse, out bool unreadable)
        where T : class
    {
        unreadable = false;
        string text;
        try
        {
            text = File.ReadAllText(FullPath);
        }
        catch (Exception e) when (e is FileNotFoundException or DirectoryNotFoundException)
        {
            // No file yet - asked directly rather than checked first, so a file deleted between a check and
            // the read is not mistaken for one that cannot be read.
            return null;
        }
        catch (UnauthorizedAccessException)
        {
            // A read-denied file is one this account will never read - unreadable, and so set aside by a
            // writer rather than written over.
            unreadable = true;
            return null;
        }

        var read = parse(text);
        unreadable = read is null;
        return read;
    }

    /// <summary>
    /// Run one read-modify-write of the file with the other instances kept out.
    /// <para>
    /// Replacing the file is safe on its own - a uniquely named scratch file and an atomic move, so what is on
    /// disk is never half-written. What is not safe is the sequence: two instances changing it at the same
    /// moment both read the same content, both write their own change, and the second move wins. Nothing fails,
    /// nothing retries, and one change is simply gone. The retry loop cannot see that, because both writes
    /// succeed.
    /// </para>
    /// <para>
    /// A named mutex is the same tool the mechanism uses for the session itself, and for the same reason: the
    /// kernel releases it when its owner dies, so a killed instance cannot wedge the file for the next one.
    /// </para>
    /// <para>
    /// 🔴 Every change goes through here, not only the obvious one: removing a row of the history ran outside
    /// the gate, read the list, another instance appended its session, and the removal wrote its list back over
    /// that session (R4-N49).
    /// </para>
    /// </summary>
    /// <exception cref="FileBusyException">The gate stayed held, and this file's changes do not go ahead without
    /// it (<see cref="HeldGate.Refuse"/>).</exception>
    internal void UnderGate(Action change)
    {
        using var gate = new Mutex(initiallyOwned: false, _gateName);
        var held = false;
        try
        {
            // AbandonedMutexException means the previous holder died without releasing - we now hold it,
            // and the file it left behind is a complete one either way (the move is atomic).
            try
            {
                held = gate.WaitOne(_gateWait);
            }
            catch (AbandonedMutexException)
            {
                held = true;
            }

            // Only with the gate held: then no other instance is between its scratch write and its move.
            if (held)
            {
                SweepLeftScratch();
            }
            else if (_whenHeld == HeldGate.Refuse)
            {
                throw new FileBusyException(FullPath);
            }

            change();
        }
        finally
        {
            if (held)
            {
                gate.ReleaseMutex();
            }
        }
    }

    /// <summary>How old a scratch file has to be before it counts as left behind. A write takes milliseconds and
    /// its retries end within half a second, so a file this old belongs to no write that is still going on.</summary>
    internal static readonly TimeSpan ScratchLeftBehind = TimeSpan.FromMinutes(10);

    /// <summary>
    /// Delete the scratch files a write left when its process was killed between writing and moving (R5-D73).
    /// They carry unique names, so nothing ever wrote over them, and each one stayed for good. Never somebody's
    /// data: that is in the file the move would have replaced, and it is still there. A set-aside file is not a
    /// scratch file and is never touched (rule 7). Housekeeping - a failure here changes nothing about the
    /// write that follows.
    /// </summary>
    private void SweepLeftScratch()
    {
        try
        {
            if (!Directory.Exists(_directory))
            {
                return;
            }

            var leftBefore = DateTime.UtcNow - ScratchLeftBehind;
            foreach (var scratch in Directory.EnumerateFiles(_directory, "*.tmp"))
            {
                var name = Path.GetFileName(scratch);
                var ours = _scratchOf.Any(file => name.StartsWith(file + ".", StringComparison.OrdinalIgnoreCase));
                if (ours && name.EndsWith(".tmp", StringComparison.OrdinalIgnoreCase)
                         && File.GetLastWriteTimeUtc(scratch) < leftBefore)
                {
                    File.Delete(scratch);
                }
            }
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            // Left for the next write to try.
        }
    }

    /// <summary>
    /// Rename a file this build cannot read out of the way, to a name that says what it is and cannot collide
    /// with an earlier one, and answer where it went. A move, never a copy-then-delete: on one volume it is
    /// atomic, so there is no window in which both or neither exists.
    /// <para>
    /// The ordinary way to get here is a DOWNGRADE: a newer build wrote a schema this one does not read, and
    /// the user came back to compare. What the newer build kept survives, and they can see where it went
    /// (rule 7 - nothing deletes itself).
    /// </para>
    /// </summary>
    internal string SetAside()
    {
        var stamp = DateTime.UtcNow.ToString("yyyyMMdd-HHmmss", CultureInfo.InvariantCulture);
        var target = $"{FullPath}.unreadable-{stamp}";
        // Two moves in the same second would land on one name, so the counter that already keeps scratch
        // names apart does the same job here.
        if (File.Exists(target))
        {
            target = $"{target}.{Interlocked.Increment(ref _tempCounter)}";
        }

        File.Move(FullPath, target);
        return Path.GetFullPath(target);
    }

    /// <summary>
    /// Write <paramref name="text"/> where a file this build cannot read stands, and answer where that one was
    /// moved. The new file is whole on disk before the old one moves, so a full disk moves nothing, and an old
    /// file whose place the new one did not take is put back: a missing file reads as "nothing was ever saved
    /// here", which is not what the old one said.
    /// </summary>
    internal string WriteOverUnreadable(string text) => WriteOverUnreadable(scratch => File.WriteAllText(scratch, text));

    /// <inheritdoc cref="WriteOverUnreadable(string)"/>
    internal string WriteOverUnreadable(Action<string> writeScratch)
    {
        var aside = string.Empty;
        try
        {
            Replace(FullPath, scratch =>
            {
                writeScratch(scratch);
                aside = SetAside();
            });
            return aside;
        }
        catch (Exception e) when (aside.Length > 0)
        {
            PutBack(aside, e);
            throw;
        }
    }

    /// <summary>Move a set-aside file back, never over one that has taken its place since. When it cannot go
    /// back, the failure being reported says where it is.</summary>
    private void PutBack(string aside, Exception failure)
    {
        try
        {
            File.Move(aside, FullPath);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            throw new IOException($"{failure.Message} The earlier file is now '{aside}'.", failure);
        }
    }

    /// <summary>Replace the file with <paramref name="text"/>, making its folder when there is none yet.</summary>
    internal void Write(string text)
    {
        Directory.CreateDirectory(_directory); // no-op when it exists; throws only on a real failure
        Replace(FullPath, scratch => File.WriteAllText(scratch, text));
    }

    /// <summary>
    /// Write to a sibling scratch file, then move it into place (L-13). A crash mid-write then leaves the
    /// PREVIOUS file intact rather than a truncated one that the next read cannot read and the next write
    /// replaces - losing everything in it, not just the change in flight. File.Move(overwrite) is atomic on one
    /// volume, and the scratch file is beside the target so it always is.
    /// <para>
    /// The scratch name carries this process's id and a counter, because a fixed one collides between two
    /// instances writing at once: both open the same path and one fails, losing its change.
    /// </para>
    /// </summary>
    internal static void Replace(string path, Action<string> writeScratch) => Put(path, writeScratch, overwrite: true);

    /// <summary>The same for a file that is not there yet. False when one is by now, which is then left as it
    /// was: asking first whether it is there leaves a gap in which somebody else can write it.</summary>
    internal static bool TryCreate(string path, Action<string> writeScratch) => Put(path, writeScratch, overwrite: false);

    private static bool Put(string path, Action<string> writeScratch, bool overwrite)
    {
        var temp = $"{path}.{Environment.ProcessId}.{Interlocked.Increment(ref _tempCounter)}.tmp";
        var isPut = false;
        try
        {
            writeScratch(temp);
            isPut = MoveWithRetry(temp, path, overwrite);
            return isPut;
        }
        finally
        {
            if (!isPut)
            {
                Discard(temp);
            }
        }
    }

    /// <summary>A scratch file is never left behind by a write that did not happen - and a delete that fails as
    /// well does not take the place of the failure being reported.</summary>
    private static void Discard(string temp)
    {
        try
        {
            File.Delete(temp);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            // The scratch file stays, and what became of the write is the thing worth reporting.
        }
    }

    /// <summary>Move the scratch file into place, retrying briefly while the destination is momentarily
    /// locked. A unique scratch name is not enough on its own: the replace itself contends, and Windows answers
    /// a simultaneous move onto the same destination with a sharing violation. A few short retries cover the
    /// overlap - if it still will not go, the error is reported rather than swallowed. False when a file is
    /// there and is not to be overwritten.</summary>
    private static bool MoveWithRetry(string temp, string destination, bool overwrite)
    {
        for (var attempt = 1; ; attempt++)
        {
            try
            {
                File.Move(temp, destination, overwrite);
                return true;
            }
            catch (IOException) when (!overwrite && File.Exists(destination))
            {
                return false;
            }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException && attempt < Attempts)
            {
                Thread.Sleep(20 * attempt);
            }
        }
    }
}
