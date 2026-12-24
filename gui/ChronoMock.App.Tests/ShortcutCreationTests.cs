using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using ChronoMock.App.Views;

namespace ChronoMock.App.Tests;

/// <summary>
/// Writing a session shortcut while something else happens (ADR-35): another window writes the same one, or this
/// one is closed. What the window asks and says otherwise is ShortcutDialogTests.
/// </summary>
public sealed class ShortcutCreationTests : IDisposable
{
    private readonly string _folder = Directory.CreateTempSubdirectory("chrono-shortcut-made-").FullName;
    private readonly ShortcutPlace _place;

    public ShortcutCreationTests()
    {
        var program = Path.Combine(_folder, "ChronoMock.exe");
        File.WriteAllText(program, string.Empty);
        _place = new ShortcutPlace(program, _folder, _folder, AsAdministrator: false);
    }

    public void Dispose() => Directory.Delete(_folder, recursive: true);

    private static CancellationToken Ct => TestContext.Current.CancellationToken;

    private (ShortcutViewModel Model, FakeShell Shell) Dialog()
    {
        var session = new SessionViewModel();
        session.Setup.SetTarget(@"C:\tools\app.exe");
        var model = new ShortcutViewModel(session.Setup, FakePlanner.Answering(FakePlanner.Application), _place, key => key);
        var shell = new FakeShell();
        model.AttachShell(shell);
        return (model, shell);
    }

    /// <summary>Two windows writing one name at the same time: whichever comes second asks, whether it saw the other
    /// one's shortcut when it looked or found its place taken when it wrote.</summary>
    [Fact]
    public async Task Of_two_shortcuts_made_at_once_under_one_name_the_second_asks()
    {
        var dialogs = new[] { Dialog(), Dialog() };
        foreach (var (model, _) in dialogs)
        {
            await model.CheckAsync();
        }

        foreach (var (model, _) in dialogs)
        {
            model.Create.Execute(null);
        }

        for (var i = 0; i < 500 && !dialogs.All(d => d.Model.Create.CanExecute(null)); i++)
        {
            await Task.Delay(10, Ct);
        }

        Assert.Equal(["asked", "made"], dialogs.Select(d => (d.Model.HasMade, d.Shell.WasAsked) switch
        {
            (true, false) => "made",
            (false, true) => "asked",
            var other => other.ToString(),
        }).Order(StringComparer.Ordinal));
    }

    /// <summary>Closed while the folder is still being looked at, the window writes nothing: nobody would be told
    /// what became of it. While it writes it stays, and says it.</summary>
    [Fact]
    public Task Closing_stops_what_has_not_begun_and_waits_for_what_has() => WpfTestHost.RunAsync(async () =>
    {
        var (left, shell) = Dialog();
        await left.CheckAsync();
        left.Create.Execute(null); // on the dispatcher, so the answer about the folder waits for this method to yield
        left.Abandon();
        await FinishedAsync(left);
        Assert.Equal((false, false, false), (left.HasMade, left.HasProblem, shell.WasAsked));
        Assert.Empty(Directory.GetFiles(_folder, "*.lnk"));

        var (stays, _) = Dialog();
        await stays.CheckAsync();
        var dialog = new ShortcutDialog(stays);
        var (closed, tried) = (false, 0);
        dialog.Closed += (_, _) => closed = true;
        stays.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName == nameof(ShortcutViewModel.CanClose) && !stays.CanClose)
            {
                tried++;
                dialog.Close();
            }
        };
        stays.Create.Execute(null);
        await FinishedAsync(stays);
        Assert.Equal((1, false, true, true), (tried, closed, stays.HasMade, stays.CanClose));

        dialog.Close();
        Assert.True(closed);
        return true;

        static async Task FinishedAsync(ShortcutViewModel model)
        {
            for (var i = 0; i < 500 && !model.Create.CanExecute(null); i++)
            {
                await Task.Delay(10, Ct);
            }
        }
    });
}
