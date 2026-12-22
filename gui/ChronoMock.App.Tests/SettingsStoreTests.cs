using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using ChronoMock.App.Settings;

namespace ChronoMock.App.Tests;

/// <summary>
/// The settings file. What it promises is the history's promise on a smaller file: a choice made is a choice
/// kept, a broken file never stops the application, and nothing a user saved is written over unread.
/// </summary>
public sealed class SettingsStoreTests : IDisposable
{
    private readonly string _folder = Path.Combine(Path.GetTempPath(), "chrono-settings-" + Guid.NewGuid().ToString("N"));

    private FileSettingsStore Store => new(_folder);

    private string FilePath => Path.Combine(_folder, FileSettingsStore.FileName);

    public void Dispose()
    {
        if (Directory.Exists(_folder))
        {
            Directory.Delete(_folder, recursive: true);
        }
    }

    private void OnDisk(string text)
    {
        Directory.CreateDirectory(_folder);
        File.WriteAllText(FilePath, text);
    }

    private string[] SetAsideFiles() => Directory.GetFiles(_folder, "*.unreadable-*");

    [Fact]
    public void With_no_file_every_choice_is_at_its_default_and_nothing_is_written()
    {
        var read = Store.Load();

        Assert.True(read.Readable);
        Assert.True(read.Settings.HasDefaultChoices);
        Assert.Null(read.Settings.Window);
        Assert.False(Directory.Exists(_folder));
    }

    [Fact]
    public void Every_choice_comes_back_the_way_it_was_made()
    {
        Store.Change(s => s with { Language = "pl", StartZoneBiasMin = -60, StartCalendar = "us-federal", KeepHistory = false });
        Store.Remember(new WindowPlacement { Left = -1200.5, Top = 40, Width = 1100, Height = 900, Maximized = true });

        var settings = Store.Load().Settings;

        Assert.Equal("pl", settings.Language);
        Assert.Equal(-60, settings.StartZoneBiasMin);
        Assert.Equal("us-federal", settings.StartCalendar);
        Assert.False(settings.KeepHistory);
        Assert.Equal(new WindowPlacement { Left = -1200.5, Top = 40, Width = 1100, Height = 900, Maximized = true }, settings.Window);
    }

    [Fact]
    public void A_choice_nobody_made_is_not_in_the_file()
    {
        Store.Change(s => s with { Language = "pl" });

        var text = File.ReadAllText(FilePath);

        Assert.Contains("\"language\"", text, StringComparison.Ordinal);
        Assert.DoesNotContain("keep_history", text, StringComparison.Ordinal);
        Assert.DoesNotContain("start_zone_bias_min", text, StringComparison.Ordinal);
    }

    /// <summary>Two windows, each holding what it read at its own start: a change writes one choice over what is
    /// on disk now, never the whole of what this window remembers.</summary>
    [Fact]
    public void A_change_keeps_what_another_window_chose_in_the_meantime()
    {
        var first = Store;
        var second = Store;
        _ = first.Load();
        _ = second.Load();

        first.Change(s => s with { Language = "pl" });
        second.Change(s => s with { KeepHistory = false });
        second.Remember(new WindowPlacement { Width = 1000, Height = 700 });

        var settings = Store.Load().Settings;
        Assert.Equal("pl", settings.Language);
        Assert.False(settings.KeepHistory);
        Assert.NotNull(settings.Window);
    }

    [Theory]
    [InlineData("")]
    [InlineData("{ \"schema\": 1, \"language\": ")]
    [InlineData("null")]
    [InlineData("[]")]
    [InlineData("{ \"schema\": 1, \"keep_history\": \"no\" }")]
    [InlineData("{ \"schema\": 2, \"language\": \"pl\" }")]
    public void A_file_this_build_cannot_read_gives_the_defaults_without_a_history_and_says_so(string text)
    {
        OnDisk(text);

        var read = Store.Load();

        Assert.False(read.Readable);
        Assert.Equal(AppSettings.Default with { KeepHistory = false }, read.Settings);
        Assert.Equal(text, File.ReadAllText(FilePath));
    }

    [Fact]
    public void A_choice_made_over_an_unreadable_file_moves_it_aside_and_says_where()
    {
        const string broken = "{ \"schema\": 2, \"language\": \"pl\" }";
        OnDisk(broken);

        var movedTo = Store.Change(s => s with { KeepHistory = false });

        var aside = Assert.Single(SetAsideFiles());
        Assert.Equal(Path.GetFullPath(aside), movedTo);
        Assert.Equal(broken, File.ReadAllText(aside));
        Assert.False(Store.Load().Settings.KeepHistory);
        Assert.Empty(Store.Change(s => s with { Language = "en" }));
    }

    /// <summary>The file that cannot be read may be the one that said "do not save my sessions". Choosing a
    /// language over it must not start saving them.</summary>
    [Fact]
    public void Another_choice_made_over_an_unreadable_file_does_not_turn_the_history_on()
    {
        OnDisk("{ \"schema\": 1, \"keep_history\": false, ");

        Store.Change(s => s with { Language = "en" });

        Assert.False(Store.Load().Settings.KeepHistory);
    }

    /// <summary>Closing the window is not a choice, so it may not move anybody's file.</summary>
    [Fact]
    public void Closing_the_window_leaves_an_unreadable_file_where_it_is()
    {
        const string broken = "{ not json";
        OnDisk(broken);

        Store.Remember(new WindowPlacement { Width = 1000, Height = 700 });

        Assert.Empty(SetAsideFiles());
        Assert.Equal(broken, File.ReadAllText(FilePath));
    }

    [Fact]
    public void What_a_later_version_added_survives_a_change()
    {
        OnDisk("{ \"schema\": 1, \"language\": \"pl\", \"start_module\": \"calculator\" }");

        Store.Change(s => s.WithDefaultChoices());

        var text = File.ReadAllText(FilePath);
        Assert.Contains("\"start_module\": \"calculator\"", text, StringComparison.Ordinal);
        Assert.DoesNotContain("language", text, StringComparison.Ordinal);
    }

    [Fact]
    public void What_a_later_version_added_to_the_window_place_survives_a_choice_and_a_close()
    {
        OnDisk("{ \"schema\": 1, \"window\": { \"left\": 1, \"top\": 2, \"width\": 1000, \"height\": 700, \"snapped\": \"left\" } }");

        Store.Change(s => s with { Language = "pl" });
        Store.Remember(new WindowPlacement { Left = 5, Top = 6, Width = 1100, Height = 800 });

        Assert.Contains("\"snapped\": \"left\"", File.ReadAllText(FilePath), StringComparison.Ordinal);
        Assert.Equal(1100, Store.Load().Settings.Window?.Width);
    }

    /// <summary>Another window is between its read and its write. A choice written now would be lost under that
    /// write, or lose the choice in it.</summary>
    [Fact]
    public void While_another_window_is_saving_nothing_is_written_and_the_choice_is_refused()
    {
        Store.Change(s => s with { Language = "pl" });
        var before = File.ReadAllText(FilePath);
        using (new HeldMutex(FileSettingsStore.GateName))
        {
            Assert.Throws<FileBusyException>(() => Store.Change(s => s with { KeepHistory = false }));
            Store.Remember(new WindowPlacement { Width = 1000, Height = 700 });
        }

        Assert.Equal(before, File.ReadAllText(FilePath));
    }

    [Fact]
    public void Settings_held_by_another_program_read_as_not_readable_and_are_not_touched()
    {
        Store.Change(s => s with { KeepHistory = false });
        using (File.Open(FilePath, FileMode.Open, FileAccess.Read, FileShare.None))
        {
            var read = Store.Load();

            Assert.False(read.Readable);
            Assert.False(read.Settings.KeepHistory);
            Assert.ThrowsAny<IOException>(() => Store.Change(s => s with { Language = "pl" }));
            Store.Remember(new WindowPlacement { Width = 1000, Height = 700 });
        }

        Assert.Empty(SetAsideFiles());
        Assert.False(Store.Load().Settings.KeepHistory);
        Assert.Null(Store.Load().Settings.Window);
    }

    [Fact]
    public void Defaults_bring_back_the_choices_and_leave_the_window_where_it_was()
    {
        var placed = new WindowPlacement { Left = 10, Top = 20, Width = 1000, Height = 700 };
        var chosen = new AppSettings { Language = "pl", StartZoneBiasMin = 300, StartCalendar = "pl", KeepHistory = false, Window = placed };

        var restored = chosen.WithDefaultChoices();

        Assert.False(chosen.HasDefaultChoices);
        Assert.True(restored.HasDefaultChoices);
        Assert.Equal(placed, restored.Window);
    }
}
