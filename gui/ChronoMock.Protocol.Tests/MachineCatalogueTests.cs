using System.Text.Json;
using ChronoMock.Protocol;
using ChronoMock.Tests;
using CsCheck;

namespace ChronoMock.Protocol.Tests;

/// <summary>
/// The two lists the window chooses from - the services of this computer and the programs running on it - and
/// what a choice from them becomes on the wire (ADR-40).
/// </summary>
public class MachineCatalogueTests
{
    private const string Services = """
        {"schema":"chronomock.services/1","services":[
          {"name":"ExampleDb","title":"Example database","state":"running","program":"C:\\Example\\db.exe","needs":[],"refusal_key":null},
          {"name":"ExampleShared","title":"Shared","state":"stopped","program":null,"needs":["ExampleDb"],"refusal_key":"service.shared_process"}]}
        """;

    private const string Running = """
        {"schema":"chronomock.running/1","programs":[
          {"pid":4711,"created":"134113536000000001","started":"2026-12-29T10:00:00Z","name":"client.exe","window":"Client","path":"C:\\Example\\client.exe","bitness":"x86","refusal_key":null},
          {"pid":4294967295,"created":null,"started":null,"name":"other.exe","window":null,"path":null,"bitness":null,"refusal_key":"attach.access_denied"}]}
        """;

    [Fact]
    public void The_services_are_read_with_the_reason_of_each_one_a_session_cannot_take()
    {
        var read = MachineCatalogueClient.ParseServices(Services).Services;

        Assert.Equal(new CatalogueService("ExampleDb", "Example database", "running", @"C:\Example\db.exe", null), read[0]);
        Assert.Equal(new CatalogueService("ExampleShared", "Shared", "stopped", null, "service.shared_process"), read[1]);
    }

    [Fact]
    public void A_running_program_is_joined_by_its_number_and_the_exact_start_of_its_process()
    {
        var read = MachineCatalogueClient.ParseRunning(Running).Programs;

        // Past 2^53, where a number read as a floating one would come back as its neighbour.
        Assert.Equal(new RunningTarget { Pid = 4711, Created = 134113536000000001 }, read[0].Target());
        Assert.Equal(new RunningTarget { Pid = uint.MaxValue, Created = null }, read[1].Target());
    }

    [Theory]
    [InlineData("")]
    [InlineData("null")]
    [InlineData("[]")]
    [InlineData("{}")]
    [InlineData("{\"schema\":\"chronomock.services/2\",\"services\":[]}")]
    [InlineData("{\"schema\":\"chronomock.services/1\"}")]
    [InlineData("{\"schema\":\"chronomock.services/1\",\"services\":null}")]
    [InlineData("{\"schema\":\"chronomock.services/1\",\"services\":[null]}")]
    [InlineData("{\"schema\":\"chronomock.services/1\",\"services\":[{\"name\":\"A\"}]}")]
    public void An_answer_that_is_not_the_list_is_refused(string json)
        => Assert.Throws<CalcException>(() => MachineCatalogueClient.ParseServices(json));

    [Theory]
    [InlineData("{\"schema\":\"chronomock.services/1\",\"services\":[]}")]
    [InlineData("{\"schema\":\"chronomock.running/1\",\"programs\":[{\"pid\":-1,\"name\":\"a.exe\"}]}")]
    [InlineData("{\"schema\":\"chronomock.running/1\",\"programs\":[{\"pid\":4294967296,\"name\":\"a.exe\"}]}")]
    public void A_list_of_something_else_or_with_a_number_no_process_has_is_refused(string json)
        => Assert.Throws<CalcException>(() => MachineCatalogueClient.ParseRunning(json));

    /// <summary>A list cut or changed anywhere is read or refused by the one exception the window catches.</summary>
    [Fact]
    [Trait(Searching.Trait, Searching.Weekly)]
    public void A_damaged_list_is_read_or_refused_and_nothing_else()
        => (from text in Gen.OneOf(Services, Running)
            from at in Gen.Int[0, Services.Length - 1]
            from gone in Gen.Int[0, 40]
            from put in Gen.OneOf("", "\"", "}", "]", "null", "9", "\0", "\u2028", "-", ",")
            select (text, at: Math.Min(at, text.Length), gone, put)).MustHold(drawn =>
            {
                var (text, at, gone, put) = drawn;
                var damaged = text[..at] + put + text[Math.Min(text.Length, at + gone)..];
                return ReadOrRefused(() => MachineCatalogueClient.ParseServices(damaged))
                    && ReadOrRefused(() => MachineCatalogueClient.ParseRunning(damaged).Programs.Select(p => p.Target()).ToList());
            });

    private static bool ReadOrRefused(Func<object> read)
    {
        try
        {
            return read() is not null;
        }
        catch (CalcException)
        {
            return true;
        }
    }

    [Fact]
    public void The_start_command_carries_the_program_to_join_and_the_services_that_were_agreed_to()
    {
        var start = new StartCommand
        {
            Id = 1,
            Target = new TargetSpec { Path = string.Empty, Running = new RunningTarget { Pid = 4711, Created = ulong.MaxValue } },
            Time = new TimeSpec
            {
                Moment = new MomentSpec { Kind = "absolute", Local = "2027-01-01T00:00:00", TzBiasMin = 60 },
                Mode = "flow",
            },
            Services = new ServicesSpec { Chosen = ["ExampleDb"], Agreed = ["ExampleDb", "ExampleServer"] },
        };

        using var written = JsonDocument.Parse(start.ToNdjson());
        var running = written.RootElement.GetProperty("target").GetProperty("running");
        Assert.Equal(4711u, running.GetProperty("pid").GetUInt32());
        Assert.Equal(ulong.MaxValue, running.GetProperty("created").GetUInt64());
        var services = written.RootElement.GetProperty("services");
        Assert.Equal(["ExampleDb"], services.GetProperty("chosen").EnumerateArray().Select(name => name.GetString()));
        Assert.Equal(["ExampleDb", "ExampleServer"], services.GetProperty("agreed").EnumerateArray().Select(name => name.GetString()));
    }

    [Fact]
    public void A_session_without_either_says_nothing_about_them()
    {
        var written = new StartCommand
        {
            Id = 1,
            Target = new TargetSpec { Path = @"C:\Example\app.exe" },
            Time = new TimeSpec
            {
                Moment = new MomentSpec { Kind = "absolute", Local = "2027-01-01T00:00:00", TzBiasMin = 60 },
                Mode = "flow",
            },
        }.ToNdjson();

        Assert.DoesNotContain("running", written, StringComparison.Ordinal);
        Assert.DoesNotContain("services", written, StringComparison.Ordinal);
    }
}
