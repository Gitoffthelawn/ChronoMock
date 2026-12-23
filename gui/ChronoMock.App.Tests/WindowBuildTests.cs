using System.Windows;
using ChronoMock.App;

namespace ChronoMock.App.Tests;

/// <summary>
/// The window-build test (method from the betterwindowsservices project): constructing the real window on
/// the real application catches the failures a human otherwise finds by running the app - a theme
/// dictionary that throws at startup, or a resource key that does not resolve. It does NOT catch pixels,
/// hierarchy, or spacing - those still need a look (a screenshot), never only a green test.
/// </summary>
public class WindowBuildTests
{
    [Fact]
    public void MainWindow_constructs_with_the_theme_applied()
    {
        var window = WpfTestHost.InvokeSettled(() => new MainWindow());
        Assert.NotNull(window);
    }

    /// <summary>Every road into the host, because a window left open slows every later change of language, and
    /// nothing else would say which test left it.</summary>
    [Fact]
    public async Task A_window_a_test_leaves_open_is_closed_with_that_test()
    {
        var before = WpfTestHost.Invoke(() => Application.Current.Windows.Count);

        var during = WpfTestHost.Invoke(OpenOne);
        var settled = WpfTestHost.InvokeSettled(OpenOne);
        var flowed = await WpfTestHost.RunAsync(async () =>
        {
            await Task.Yield();
            return OpenOne();
        });
        await Assert.ThrowsAsync<InvalidOperationException>(() => WpfTestHost.RunAsync<int>(() =>
        {
            OpenOne();
            throw new InvalidOperationException("a test that fails leaves its window as well");
        }));

        Assert.Equal([before + 1, before + 1, before + 1], [during, settled, flowed]);
        Assert.Equal(before, WpfTestHost.Invoke(() => Application.Current.Windows.Count));

        static int OpenOne()
        {
            _ = new Window();
            return Application.Current.Windows.Count;
        }
    }

    [Fact]
    public void A_window_that_fails_while_closing_hides_neither_the_other_windows_nor_the_failure_of_the_test()
    {
        var before = WpfTestHost.Invoke(() => Application.Current.Windows.Count);

        var closing = Assert.Throws<AggregateException>(() => WpfTestHost.Invoke(OpenTwo));
        Assert.IsType<NotSupportedException>(Assert.Single(closing.InnerExceptions));
        Assert.Equal(before, WpfTestHost.Invoke(() => Application.Current.Windows.Count));

        var own = Assert.Throws<InvalidOperationException>(() => WpfTestHost.Invoke<int>(() =>
        {
            OpenTwo();
            throw new InvalidOperationException("the failure of the test itself");
        }));
        Assert.Equal("the failure of the test itself", own.Message);
        Assert.Contains(TestContext.Current.Warnings ?? [], w => w.Contains(nameof(NotSupportedException)));
        Assert.Equal(before, WpfTestHost.Invoke(() => Application.Current.Windows.Count));

        static int OpenTwo()
        {
            var first = new Window();
            first.Closing += (_, _) => throw new NotSupportedException("planted: this window fails while closing");
            return new Window().OwnedWindows.Count;
        }
    }

    [Fact]
    public void MainWindow_resolves_its_localized_title_from_the_merged_strings()
    {
        var title = WpfTestHost.InvokeSettled(() => new MainWindow().Title);

        // Built from AppVersion rather than written out, so bumping the version does not redden a
        // test about the title. What is asserted is that the format was resolved at all.
        Assert.Equal($"Chrono Mock {AppVersion.Current}", title);
        Assert.DoesNotContain("{0}", title, StringComparison.Ordinal);
    }

    [Fact]
    public void CalculatorView_constructs_with_the_theme_applied()
    {
        // The calculator screen (slice G1) resolves every StaticResource (spacing, type, the new mono
        // family) and DynamicResource (brushes) from the merged dictionaries, exactly as at runtime.
        var view = WpfTestHost.InvokeSettled(() => new ChronoMock.App.Views.CalculatorView());
        Assert.NotNull(view);
    }
}
