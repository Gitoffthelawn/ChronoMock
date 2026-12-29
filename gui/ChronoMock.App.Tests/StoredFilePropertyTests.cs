using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using System.Text;
using System.Text.Json;
using ChronoMock.App.Settings;
using ChronoMock.Tests;
using CsCheck;

namespace ChronoMock.App.Tests;

/// <summary>
/// The two files the window keeps for its user, in every state a disk, another build or a text editor can
/// leave them in. Whatever is in one, the window starts, the next change is written, and what was there is
/// either still in the file or beside it, byte for byte.
/// </summary>
public sealed class StoredFilePropertyTests : IDisposable
{
    private readonly string _folder = Path.Combine(Path.GetTempPath(), "chrono-stored-" + Guid.NewGuid().ToString("N"));

    public void Dispose()
    {
        if (Directory.Exists(_folder))
        {
            Directory.Delete(_folder, recursive: true);
        }
    }

    private static readonly SessionRecord Earlier = new()
    {
        TargetPath = @"C:\zq\żółć.exe",
        MomentLocal = "2038-01-19T03:14:07",
        TzBiasMin = -120,
        Mode = "multiplier",
        Multiplier = 60,
        Verdict = "works",
        EndedAtUtc = "2026-08-25T09:00:00Z",
    };

    private const string Settings = """
        {"schema":1,"stability":"unstable","language":"en","start_zone_bias_min":-120,"start_calendar":"pl","keep_history":true,
        "window":{"left":10,"top":-20.5,"width":1100,"height":900,"maximized":false,"screen":"\\\\.\\DISPLAY1"},"theme":{"name":"dark"}}
        """;

    /// <summary>What one value is replaced with: each kind of JSON, numbers past every type here and past what
    /// JSON can be written with, and text whose escape names half a character.</summary>
    private static readonly Gen<string> Value = Gen.OneOf(
        "null", "true", "-1", "1.5", "1e999", "-2147483648", "99999999999999999999", "\"\"", "\"x\"", "\"\\ud800\"", "[]", "[null]", "{}");

    /// <summary>A file as something left it: a few values replaced, cut short, a byte changed, saved with a
    /// mark or in UTF-16, emptied, or full of zeros after a power cut.</summary>
    private static Gen<byte[]> Left(string whole)
    {
        var values = Enumerable.Range(0, whole.Length - 1).Where(i => whole[i] == ':' && whole[i + 1] != '\\')
            .Select(i => (From: i + 1, To: EndOfValue(whole, i + 1))).ToArray();
        var replaced =
            from at in Gen.Int[0, values.Length - 1]
            from value in Value
            select whole[..values[at].From] + value + whole[values[at].To..];
        var text = Gen.Frequency((6, replaced), (1, Gen.Const(whole)));
        return Gen.Frequency(
            (6, text.Select(Encoding.UTF8.GetBytes)),
            (1, text.Select(t => (byte[])[.. Encoding.UTF8.GetPreamble(), .. Encoding.UTF8.GetBytes(t)])),
            (1, text.Select(t => (byte[])[.. Encoding.Unicode.GetPreamble(), .. Encoding.Unicode.GetBytes(t)])),
            (1, Gen.Int[0, whole.Length].Select(length => Encoding.UTF8.GetBytes(whole[..length]))),
            (2, from at in Gen.Int[0, whole.Length - 1]
                from b in Gen.Byte
                select Changed(Encoding.UTF8.GetBytes(whole), at, b)),
            (1, Gen.Int[0, 40].Select(length => new byte[length])));
    }

    private static byte[] Changed(byte[] bytes, int at, byte value)
    {
        bytes[at] = value;
        return bytes;
    }

    private static int EndOfValue(string text, int start)
    {
        var (depth, quoted, end) = (0, false, start);
        for (; end < text.Length; end++)
        {
            var c = text[end];
            quoted = c == '"' ? !quoted : quoted;
            depth += quoted ? 0 : c is '[' or '{' ? 1 : c is ']' or '}' ? -1 : 0;
            if (depth < 0 || (depth == 0 && !quoted && c == ','))
            {
                break;
            }
        }

        return end;
    }

    private void OnDisk(string name, byte[] bytes)
    {
        if (Directory.Exists(_folder))
        {
            Directory.Delete(_folder, recursive: true);
        }

        Directory.CreateDirectory(_folder);
        File.WriteAllBytes(Path.Combine(_folder, name), bytes);
    }

    private string WrittenHistory()
    {
        new FileSessionHistoryStore(_folder).Append(Earlier);
        return File.ReadAllText(Path.Combine(_folder, "sessions.json"));
    }

    /// <summary>
    /// A finished session is always recorded. The sessions before it are still in the list, or the file this
    /// build could not read is beside the new one, untouched, and the panel can say where. Every row that was
    /// read can be drawn.
    /// </summary>
    [Fact]
    [Trait(Searching.Trait, Searching.Weekly)]
    public void Whatever_is_in_the_history_file_the_next_session_is_recorded_and_nothing_is_lost()
        => Left(WrittenHistory()).MustHold(
            bytes =>
            {
                OnDisk("sessions.json", bytes);
                var store = new FileSessionHistoryStore(_folder);
                var before = store.Load();
                var drawn = before.Select(r => r.TargetName + r.ZoneText + r.MomentText + r.EndedText + r.VerdictKind).ToArray();

                var next = Earlier with { TargetPath = @"C:\zq\next.exe" };
                store.Append(next);

                var aside = store.TakeSetAside();
                return drawn.Length == before.Count
                    && store.Load().Select(Said).SequenceEqual(before.Append(next).Select(Said))
                    && (aside.Length == 0 || (before.Count == 0 && File.ReadAllBytes(aside).SequenceEqual(bytes)));
            },
            Encoding.UTF8.GetString,
            cases: 96);

    /// <summary>
    /// A choice made in the settings window is always kept, and so is every other one: in the file, or, when
    /// this build could not read it, in the file beside it. What a later version wrote is carried along, and
    /// the place the window is closed at is written after it.
    /// </summary>
    [Fact]
    [Trait(Searching.Trait, Searching.Weekly)]
    public void Whatever_is_in_the_settings_file_a_choice_is_kept_and_nothing_is_lost()
        => Left(Settings).MustHold(
            bytes =>
            {
                OnDisk(FileSettingsStore.FileName, bytes);
                var store = new FileSettingsStore(_folder);
                var before = store.Load();
                var aside = store.Change(settings => settings with { Language = "pl" });
                var after = store.Load();
                store.Remember(new WindowPlacement { Left = 1, Top = 2, Width = 3, Height = 4 });

                return after.Readable
                    && Same(after.Settings, before.Settings with { Language = "pl" })
                    && before.Readable == (aside.Length == 0)
                    && (aside.Length == 0 || File.ReadAllBytes(aside).SequenceEqual(bytes))
                    && store.Load().Settings.Window is { Left: 1, Top: 2, Width: 3, Height: 4 };
            },
            Encoding.UTF8.GetString,
            cases: 96);

    /// <summary>A session by what it says: a record with a list in it equals no copy of itself.</summary>
    private static string Said(SessionRecord record) => JsonSerializer.Serialize(record);

    /// <summary>The note on how settled the format is stands apart: it is no choice, and a file without it gets
    /// it back.</summary>
    private static bool Same(AppSettings one, AppSettings other)
    {
        string Choices(AppSettings settings) => JsonSerializer.Serialize(settings with { Stability = "" });
        return Choices(one) == Choices(other);
    }

    /// <summary>The canary of the damage: some of what is drawn is read and some is set aside, so both halves of
    /// the promise above are asked for.</summary>
    [Fact]
    public void The_damage_drawn_leaves_some_files_readable_and_others_not()
    {
        var (random, readable, unreadable) = (new PCG(1, 1), 0, 0);
        var files = Left(Settings);
        for (var i = 0; i < 60; i++)
        {
            OnDisk(FileSettingsStore.FileName, files.Generate(random, null, out _));
            _ = new FileSettingsStore(_folder).Load().Readable ? readable++ : unreadable++;
        }

        Assert.True(readable > 5 && unreadable > 5, $"{readable} read and {unreadable} not");
    }
}
