using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using System.Text.Json;
using System.Text.Json.Serialization;

namespace ChronoMock.App.Settings;

/// <summary>What a read of the settings gave: the choices, and whether they are really the user's.</summary>
/// <param name="Settings">The settings on disk, the defaults when there are none, or
/// <see cref="AppSettings.Unread"/>.</param>
/// <param name="Readable">False when there is a settings file this build could not read or open, so these are
/// not the choices the user made.</param>
public sealed record SettingsRead(AppSettings Settings, bool Readable);

/// <summary>Reads and changes the settings. Injected, so a view model's test touches no files.</summary>
public interface ISettingsStore
{
    /// <summary>The settings, or the defaults for a file that is missing, damaged or cannot be opened - broken
    /// settings must never stop the application from starting.</summary>
    SettingsRead Load();

    /// <summary>
    /// Apply one change to what is on disk NOW, so another instance's choice made since this one read the file
    /// is kept. A file this build cannot read is moved aside first and the answer is where it went, empty when
    /// nothing was moved. Throws <see cref="IOException"/> or <see cref="UnauthorizedAccessException"/> when it
    /// cannot be written, so the caller can say so (rule 6).
    /// </summary>
    string Change(Func<AppSettings, AppSettings> change);

    /// <summary>
    /// Remember where the window stood. Nobody pressed anything for this, so it leaves a file this build cannot
    /// read exactly where it is, and a failure to write is not an error to report.
    /// </summary>
    void Remember(WindowPlacement placement);
}

/// <summary>In-memory store: the default for tests and for a view model built with none.</summary>
public sealed class InMemorySettingsStore : ISettingsStore
{
    private AppSettings _settings;

    public InMemorySettingsStore(AppSettings? settings = null) => _settings = settings ?? AppSettings.Default;

    public SettingsRead Load() => new(_settings, Readable: true);

    public string Change(Func<AppSettings, AppSettings> change)
    {
        ArgumentNullException.ThrowIfNull(change);
        _settings = change(_settings);
        return string.Empty;
    }

    public void Remember(WindowPlacement placement) => _settings = _settings.ClosedAt(placement);
}

/// <summary>File store: one JSON file, <c>settings/settings.json</c> in the per-user folder.</summary>
public sealed class FileSettingsStore : ISettingsStore
{
    internal const string FileName = "settings.json";

    /// <summary>The named mutex every instance takes to change the settings, scoped to the user's session.</summary>
    internal const string GateName = @"Local\ChronoMock.Settings";

    /// <summary>How long a change waits for another instance's, before it is refused. Shorter than the history's,
    /// because the last write of a run happens while its window is closing.</summary>
    private static readonly TimeSpan GateWait = TimeSpan.FromSeconds(1);

    private static readonly JsonSerializerOptions Options = new()
    {
        WriteIndented = true,
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull,
    };

    private readonly LocalFile _file;

    public FileSettingsStore(string directory) => _file = new LocalFile(directory, FileName, GateName, GateWait, HeldGate.Refuse);

    /// <summary>The store for the running application (<see cref="WritableFolder"/>).</summary>
    public static FileSettingsStore ForApp() => new(WritableFolder.ForApp("settings"));

    public SettingsRead Load()
    {
        try
        {
            var read = _file.Read(Parse, out var unreadable);
            return new SettingsRead(read ?? Without(unreadable), Readable: !unreadable);
        }
        catch (IOException)
        {
            // Held by somebody else past the retries: there are settings here, and these are not them.
            return new SettingsRead(AppSettings.Unread, Readable: false);
        }
    }

    public string Change(Func<AppSettings, AppSettings> change)
    {
        ArgumentNullException.ThrowIfNull(change);
        var setAside = string.Empty;
        _file.UnderGate(() =>
        {
            var now = _file.Read(Parse, out var unreadable);
            var changed = AsText(change(now ?? Without(unreadable)));
            if (unreadable)
            {
                setAside = _file.WriteOverUnreadable(changed);
            }
            else
            {
                _file.Write(changed);
            }
        });
        return setAside;
    }

    public void Remember(WindowPlacement placement)
    {
        try
        {
            _file.UnderGate(() =>
            {
                var now = _file.Read(Parse, out var unreadable);
                if (!unreadable)
                {
                    _file.Write(AsText((now ?? AppSettings.Default).ClosedAt(placement)));
                }
            });
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            // The window opens where it opened this time - a convenience, and the application is closing.
        }
    }

    /// <summary>What to go by when the file gave no settings: whether it was there matters.</summary>
    private static AppSettings Without(bool unreadable) => unreadable ? AppSettings.Unread : AppSettings.Default;

    private static string AsText(AppSettings settings) => JsonSerializer.Serialize(settings, Options);

    /// <summary>The settings in the file's text, or null when this build cannot read it. The schema gates the
    /// file: a shape a later build changed is not one to guess at. Neither is a file that can be read and not
    /// written again - a number no double holds, half of a character in what a later version added. Taken, it
    /// would fail every change of a setting from then on.</summary>
    private static AppSettings? Parse(string text)
    {
        try
        {
            if (JsonSerializer.Deserialize<AppSettings>(text, Options) is not { Schema: AppSettings.CurrentSchema } read)
            {
                return null;
            }

            _ = AsText(read);
            return read;
        }
        catch (Exception e) when (e is JsonException or ArgumentException or InvalidOperationException)
        {
            return null;
        }
    }
}
