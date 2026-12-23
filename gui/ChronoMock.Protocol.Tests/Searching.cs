using System.Globalization;
using CsCheck;

namespace ChronoMock.Tests;

/// <summary>
/// The one door every random property of the window goes through, compiled into both test projects.
/// <para>
/// On a pull request a property draws a few hundred cases from one fixed seed, the same ones every time, so a
/// red run is about the change under review. The many cases that find something rare come from the weekly run
/// (.github/workflows/search.yml), which sets <c>CsCheck_Time</c>, the seconds each property is searched for,
/// and draws from a fresh seed. A failure prints the seed that shows it again and the smallest input found.
/// </para>
/// <para>
/// The weekly run picks its properties by the trait below. One without it would be searched by nobody with
/// every run green, so the door asks for it: such a property fails the first time it is run.
/// </para>
/// </summary>
internal static class Searching
{
    /// <summary>The trait the weekly run picks properties by: <c>[Trait(Searching.Trait, Searching.Weekly)]</c>.</summary>
    internal const string Trait = "search";

    internal const string Weekly = "weekly";

    /// <summary>The seed of the cases a pull request draws, the one the Rust half has (ci.yml).</summary>
    private const ulong FixedSeed = 20261017;

    /// <summary>How many further cases a failure on a pull request is made smaller with.</summary>
    private const long ToMakeSmaller = 20_000;

    /// <summary>The folder the weekly run wants to be told in how much was searched, or unset: a file for each
    /// test project, a line for each property.</summary>
    private const string ReportVariable = "CHRONO_SEARCH_REPORT";

    /// <summary>
    /// Search for a value <paramref name="holds"/> is false for or throws on. One thread always, because the
    /// properties here set the culture or change files.
    /// </summary>
    internal static void MustHold<T>(this Gen<T> gen, Func<T, bool> holds, Func<T, string>? print = null, int cases = 256)
    {
        var test = TestContext.Current.Test ?? throw new InvalidOperationException("a property is searched inside a test");
        if (!test.Traits.TryGetValue(Trait, out var kinds) || !kinds.Contains(Weekly))
        {
            throw new InvalidOperationException(
                $"'{test.TestDisplayName}' draws random cases and carries no [Trait(Searching.Trait, Searching.Weekly)], "
                + "so the weekly search would never run it");
        }

        long drawn = 0;
        bool Counted(T value)
        {
            drawn++;
            return holds(value);
        }

        if (SetFor("CsCheck_Time") || SetFor("CsCheck_Seed"))
        {
            gen.Sample(Counted, threads: 1, print: print);
        }
        else
        {
            DrawFixed(gen, Counted, print, cases);
        }

        if (Environment.GetEnvironmentVariable(ReportVariable) is { Length: > 0 } report)
        {
            var project = typeof(Searching).Assembly.GetName().Name + ".txt";
            System.IO.File.AppendAllText(
                System.IO.Path.Combine(report, project),
                string.Create(CultureInfo.InvariantCulture, $"{drawn} {test.TestDisplayName}{Environment.NewLine}"));
        }
    }

    /// <summary>Whether the run was given its seconds, or the seed of a case to draw again. CsCheck reads both
    /// itself.</summary>
    private static bool SetFor(string variable) => !string.IsNullOrEmpty(Environment.GetEnvironmentVariable(variable));

    private static void DrawFixed<T>(Gen<T> gen, Func<T, bool> holds, Func<T, string>? print, int cases)
    {
        var random = new PCG(1, FixedSeed);
        for (var i = 0; i < cases; i++)
        {
            var seed = random.ToString();
            var value = gen.Generate(random, null, out _);
            if (!Holds(holds, value))
            {
                // Drawn again from this case's own seed, which fails on the first draw and is then made smaller.
                gen.Sample(holds, seed: seed, iter: ToMakeSmaller, threads: 1, print: print);
                throw new InvalidOperationException($"seed {seed} failed once and not when it was drawn again");
            }
        }
    }

    private static bool Holds<T>(Func<T, bool> holds, T value)
    {
        try
        {
            return holds(value);
        }
        catch (Exception)
        {
            return false;
        }
    }
}

/// <summary>
/// The canary of the weekly run: red when <c>CHRONO_SEARCH_CANARY</c> is set, and a property that holds in
/// every other run. The run starts with it and stops unless it sees it fail, so a run that then finds nothing
/// has shown it would have said so.
/// </summary>
public sealed class SearchCanaryTests
{
    [Fact]
    [Trait(Searching.Trait, Searching.Weekly)]
    public void The_canary_fails_only_when_asked_to()
    {
        var asked = Environment.GetEnvironmentVariable("CHRONO_SEARCH_CANARY") is { Length: > 0 };
        Gen.Int.MustHold(_ => !asked ? true : throw new InvalidOperationException("the canary failed, as it was asked to"));
    }

    /// <summary>What a pull request relies on: a case that does not hold is found, and one that throws counts
    /// as one.</summary>
    [Fact]
    [Trait(Searching.Trait, Searching.Weekly)]
    public void A_case_that_does_not_hold_is_found_and_named_with_its_seed()
    {
        var found = Assert.Throws<CsCheckException>(() => Gen.Int[0, 1000].MustHold(n => n < 500));
        Assert.Contains("CsCheck_Seed", found.Message, StringComparison.Ordinal);
        Assert.Throws<CsCheckException>(() => Gen.Int[0, 1000].MustHold(n => n < 500 ? true : throw new FormatException()));
    }
}
