using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).

namespace ChronoMock.App.Tests;

/// <summary>
/// What the history and the settings share about their files: who may change one while another instance holds
/// it, and what is on disk when replacing a file this build cannot read fails half way.
/// </summary>
public sealed class LocalFileTests : IDisposable
{
    private const string Old = "a file from a later version";

    private readonly string _folder = Path.Combine(Path.GetTempPath(), "chrono-file-" + Guid.NewGuid().ToString("N"));
    private readonly string _gate = @"Local\ChronoMock.Test." + Guid.NewGuid().ToString("N");

    public LocalFileTests() => Directory.CreateDirectory(_folder);

    public void Dispose() => Directory.Delete(_folder, recursive: true);

    private LocalFile Kept(HeldGate whenHeld = HeldGate.Refuse)
        => new(_folder, "kept.json", _gate, TimeSpan.FromMilliseconds(50), whenHeld);

    private string[] Aside() => Directory.GetFiles(_folder, "*.unreadable-*");

    [Fact]
    public void A_change_that_can_be_made_again_is_refused_while_another_instance_holds_the_file()
    {
        var changed = false;
        using (new HeldMutex(_gate))
        {
            Assert.Throws<FileBusyException>(() => Kept().UnderGate(() => changed = true));
        }

        Assert.False(changed);
        Kept().UnderGate(() => changed = true);
        Assert.True(changed);
    }

    [Fact]
    public void A_change_that_would_be_lost_goes_ahead_after_the_wait()
    {
        var changed = false;
        using (new HeldMutex(_gate))
        {
            Kept(HeldGate.GoAhead).UnderGate(() => changed = true);
        }

        Assert.True(changed);
    }

    [Fact]
    public void An_unreadable_file_makes_way_for_the_new_one_and_is_kept()
    {
        var file = Kept();
        File.WriteAllText(file.FullPath, Old);

        var aside = file.WriteOverUnreadable("new");

        Assert.Equal("new", File.ReadAllText(file.FullPath));
        Assert.Equal(aside, Path.GetFullPath(Assert.Single(Aside())));
        Assert.Equal(Old, File.ReadAllText(aside));
    }

    /// <summary>A full disk, in short: the new file never became whole.</summary>
    [Fact]
    public void An_unreadable_file_does_not_move_when_the_new_one_cannot_be_written()
    {
        var file = Kept();
        File.WriteAllText(file.FullPath, Old);

        Assert.Throws<IOException>(() => file.WriteOverUnreadable(_ => throw new IOException("the disk is full")));

        Assert.Equal(Old, File.ReadAllText(file.FullPath));
        Assert.Empty(Aside());
    }

    /// <summary>The new file is whole and cannot take its place, because something holds it open. With the old
    /// one left aside the next start would find nothing, and go by the defaults.</summary>
    [Fact]
    public void An_unreadable_file_is_put_back_when_the_new_one_cannot_take_its_place()
    {
        var file = Kept();
        File.WriteAllText(file.FullPath, Old);
        FileStream? held = null;
        try
        {
            Assert.ThrowsAny<IOException>(() => file.WriteOverUnreadable(scratch => held = File.Create(scratch)));
        }
        finally
        {
            held?.Dispose();
        }

        Assert.Equal(Old, File.ReadAllText(file.FullPath));
        Assert.Empty(Aside());
    }

    [Fact]
    public async Task A_file_that_cannot_go_back_is_named_where_it_is_and_nothing_is_written_over()
    {
        var file = Kept();
        File.WriteAllText(file.FullPath, Old);
        var somebodyElse = Task.Run(
            () =>
            {
                Assert.True(SpinWait.SpinUntil(() => !File.Exists(file.FullPath), TimeSpan.FromSeconds(10)));
                File.WriteAllText(file.FullPath, "theirs");
            },
            TestContext.Current.CancellationToken);
        FileStream? held = null;
        IOException failure;
        try
        {
            failure = Assert.ThrowsAny<IOException>(() => file.WriteOverUnreadable(scratch => held = File.Create(scratch)));
        }
        finally
        {
            held?.Dispose();
        }

        await somebodyElse;
        var aside = Assert.Single(Aside());
        Assert.Contains(Path.GetFullPath(aside), failure.Message, StringComparison.Ordinal);
        Assert.Equal(Old, File.ReadAllText(aside));
        Assert.Equal("theirs", File.ReadAllText(file.FullPath));
    }
}

/// <summary>A named mutex held by a thread of its own, as another instance holds it, until disposed.</summary>
internal sealed class HeldMutex : IDisposable
{
    private readonly ManualResetEventSlim _letGo = new();
    private readonly Thread _holder;

    internal HeldMutex(string name)
    {
        using var taken = new ManualResetEventSlim();
        _holder = new Thread(() =>
        {
            using var gate = new Mutex(initiallyOwned: false, name);
            gate.WaitOne();
            taken.Set();
            _letGo.Wait();
            gate.ReleaseMutex();
        });
        _holder.Start();
        taken.Wait();
    }

    public void Dispose()
    {
        _letGo.Set();
        _holder.Join();
        _letGo.Dispose();
    }
}
