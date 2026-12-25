using System.Collections;
using System.Reflection;
using System.Text;
using System.Text.Json;
using ChronoMock.Tests;
using CsCheck;

namespace ChronoMock.Protocol.Tests;

/// <summary>
/// What the window reads from a core, taken apart by random damage. A core that crashed half-way through a
/// line, or one of another build, costs the lines it spoiled and never the window: each reader answers with
/// what it read or with the one exception its caller catches.
/// </summary>
public class CoreOutputPropertyTests
{
    /// <summary>The bound of the reader under test, small so that lines on both sides of it are drawn often.</summary>
    private const int MaxLine = 24;

    /// <summary>One line as it was written, and what the reader has to make of it.</summary>
    private sealed record Written(byte[] Bytes, ProtocolLine Owed);

    private static readonly Gen<Written> Text =
        from pieces in Gen.OneOf("a", "{\"v\":1}", " ", "\r", "ż", "\U0001F600", "\0", "\u2028").Array[0, 9]
        from ending in Gen.OneOf("", "\r")
        select Line(Encoding.UTF8.GetBytes(string.Concat(pieces) + ending), string.Concat(pieces) + ending);

    /// <summary>Bytes no text encodes to, in a line short enough to be judged by them.</summary>
    private static readonly Gen<Written> NotText =
        from before in Gen.OneOf("", "ab", "ż")
        from broken in Gen.OneOf(new byte[] { 0xFF }, [0xC3], [0xC3, 0x28], [0xED, 0xA0, 0x80], [0xF8])
        select new Written([.. Encoding.UTF8.GetBytes(before), .. broken], new(ProtocolLineKind.NotText));

    private static Written Line(byte[] bytes, string text)
        => new(bytes, bytes.Length >= MaxLine
            ? new(ProtocolLineKind.TooLong)
            : new(ProtocolLineKind.Text, text.EndsWith('\r') ? text[..^1] : text));

    /// <summary>
    /// The core's output is read back line by line, whatever pieces it arrives in: a line that is not text or
    /// runs past the bound is said to be one, and the line behind it is read whole.
    /// </summary>
    [Fact]
    [Trait(Searching.Trait, Searching.Weekly)]
    public void Any_output_is_read_line_by_line_whatever_pieces_it_comes_in()
        => (from lines in Gen.Frequency((4, Text), (1, NotText)).Array[0, 8]
            from ended in Gen.Bool
            from piece in Gen.Int[1, 40]
            select (lines, ended, piece)).MustHold(
            drawn =>
            {
                var (lines, ended, piece) = drawn;
                var bytes = lines.SelectMany(line => line.Bytes.Append((byte)'\n')).ToArray();
                var owed = lines.Select(line => line.Owed).ToList();
                if (!ended && lines.Length > 0)
                {
                    bytes = bytes[..^1];
                    if (lines[^1].Bytes.Length == 0)
                    {
                        owed.RemoveAt(owed.Count - 1); // nothing behind the last line break is no line
                    }
                }

                var reader = new ProtocolLineReader(new InPieces(bytes, piece), MaxLine);
                var read = new List<ProtocolLine>();
                while (reader.ReadAsync().GetAwaiter().GetResult() is { Kind: not ProtocolLineKind.Eof } line)
                {
                    read.Add(line);
                }

                return read.SequenceEqual(owed);
            },
            drawn => $"ended {drawn.ended}, pieces of {drawn.piece}: "
                + string.Join(" | ", drawn.lines.Select(line => Convert.ToHexString(line.Bytes) + " " + line.Owed.Kind)));

    private static readonly string[] Events =
        File.ReadAllLines(Path.Combine(RepoPaths.RepoRoot(), "tests", "wire", "events.ndjson"));

    /// <summary>What one value of an answer is replaced with: every kind of JSON there is, numbers past every
    /// type here, and text whose escapes name half a character.</summary>
    private static readonly Gen<string> Value = Gen.OneOf(
        "null", "true", "0", "-1", "1.5", "1e999", "99999999999999999999", "\"\"", "\"x\"", "\"\\ud800\"", "[]", "[1]", "{}",
        "{\"type\":\"ended\"}", "{\"\\ud800\":1}", "");

    /// <summary>
    /// An answer with a few of its values replaced or its end cut off. A value is found in the text by where it
    /// starts, behind a colon, a comma or a bracket, so the damage reaches the lists and the objects in it.
    /// </summary>
    private static Gen<string> Damaged(IReadOnlyList<string> answers)
        => from answer in Gen.OneOf([.. answers])
           from hits in Gen.Select(Gen.Int[0, 10_000], Value).Array[0, 3]
           from keep in Gen.Frequency((5, Gen.Const(100)), (1, Gen.Int[0, 99]))
           select Cut(hits.Aggregate(answer, (text, hit) => Replaced(text, hit.Item1, hit.Item2)), keep);

    private static string Cut(string text, int percent) => text[..(text.Length * percent / 100)];

    private static string Replaced(string text, int which, string value)
    {
        var starts = Enumerable.Range(1, Math.Max(0, text.Length - 1)).Where(i => text[i - 1] is ':' or '[' or ',').ToArray();
        if (starts.Length == 0)
        {
            return text;
        }

        var start = starts[which % starts.Length];
        var end = start;
        for (var (depth, quoted) = (0, false); end < text.Length; end++)
        {
            var c = text[end];
            quoted = c == '"' ? !quoted : quoted;
            depth += quoted ? 0 : c is '[' or '{' ? 1 : c is ']' or '}' ? -1 : 0;
            if (depth < 0 || (depth == 0 && !quoted && c == ','))
            {
                break;
            }
        }

        return text[..start] + value + text[end..];
    }

    /// <summary>
    /// A damaged event is an event with everything in it, none the window knows, or refused with the exception
    /// the client skips a line for. An event with a missing part would fail later, in the view model that reads
    /// it, where nothing catches it.
    /// </summary>
    [Fact]
    [Trait(Searching.Trait, Searching.Weekly)]
    public void A_damaged_event_is_whole_unknown_or_refused()
        => Damaged(Events).MustHold(line =>
        {
            try
            {
                return EventParser.Parse(line) is not { } read || IsWhole(read);
            }
            catch (JsonException)
            {
                return true;
            }
        });

    /// <summary>The canary of the damage above: the events as the core writes them are read whole, and the
    /// check of that sees a part that is not there.</summary>
    [Fact]
    public void An_event_with_a_missing_part_is_told_from_a_whole_one()
    {
        Assert.NotEmpty(Events);
        Assert.All(Events, line => Assert.True(IsWhole(EventParser.Parse(line)!), line));
        Assert.All(Answers, answer => Assert.True(IsWhole(answer.Read(answer.Json)), answer.Json));
        Assert.All(Answers, answer => Assert.NotEqual(answer.Json, Replaced(answer.Json, 7, "null")));
        Assert.False(IsWhole(new ErrorEvent { Key = null!, Origin = "core" }));
        Assert.False(IsWhole(new StateEvent { Fake = new Clock { Wall = null! }, Real = null! }));
        Assert.False(IsWhole(new CoverageEvent { Uncovered = ["GetTickCount", null!] }));
    }

    /// <summary>A null where a list holds something is a missing part like any other: in an event, in an answer,
    /// and in a list inside one of its entries.</summary>
    [Fact]
    public void An_entry_that_is_not_there_is_refused()
    {
        Assert.Throws<JsonException>(() => EventParser.Parse(
            """{"type":"coverage","v":1,"pid":1,"kind":"process","covered":[null],"uncovered":[]}"""));

        foreach (var (whole, broken, read) in new[]
        {
            ("\"steps\":[\"+1mo\"]", "\"steps\":[null]", Answers[2]),
            ("\"parameters\":[{", "\"parameters\":[null,{", Answers[0]),
            ("\"choices\":[{", "\"choices\":[null,{", Answers[0]),
            ("\"en\":\"Name\"", "\"en\":null", Answers[0]),
        })
        {
            Assert.Contains(whole, read.Json, StringComparison.Ordinal);
            var refused = Assert.Throws<CalcException>(() => read.Read(read.Json.Replace(whole, broken, StringComparison.Ordinal)));
            Assert.Contains("incomplete", refused.Message, StringComparison.Ordinal);
        }
    }

    /// <summary>What is wrong with an answer is named for what it is: no JSON, another schema even when its
    /// parts are others too, or a part that is missing, under the key the window translates.</summary>
    [Fact]
    public void An_answer_is_refused_for_what_is_wrong_with_it()
    {
        foreach (var (json, says) in new[]
        {
            ("{", "not valid JSON"),
            ("""{"schema":"chronomock.calc/2","moments":[]}""", "chronomock.calc/2"),
            ("""{"schema":"chronomock.calc/1","moment":{"iso":"2024-02-29T00:00:00"}}""", "(calc.incomplete_result)"),
            ("null", "(calc.incomplete_result)"),
            ("{}", "(calc.incomplete_result)"),
        })
        {
            var refused = Assert.Throws<CalcException>(() => CalcClient.Parse(json));
            Assert.Contains(says, refused.Message, StringComparison.Ordinal);
        }
    }

    /// <summary>The engine's answers, damaged the same way: one is read whole or refused with a reason the
    /// window shows, never left half-read for a list or a card to fail on.</summary>
    [Fact]
    [Trait(Searching.Trait, Searching.Weekly)]
    public void A_damaged_answer_of_the_engine_is_whole_or_refused()
        => (from kind in Gen.Int[0, Answers.Length - 1]
            from json in Damaged([Answers[kind].Json])
            select (kind, json)).MustHold(drawn =>
        {
            try
            {
                return IsWhole(Answers[drawn.kind].Read(drawn.json));
            }
            catch (CalcException refused)
            {
                return refused.Message.Length > 0;
            }
        });

    /// <summary>One entry of each kind the engine's answers hold, in the form it writes them.</summary>
    private const string Calendars = """
        {"schema":"chronomock.calendars/1","dir":"calendars","calendars":[{"file":"pl.json","id":"pl","country":"PL","name":{"en":"Poland","local":"Polska","pl":"Polska"},"note":{"en":"Note","pl":"Uwaga"},"valid_from":2002,"law_as_of":"2026-12-24","fresh_until":"2027-12-24"}],"refused":[{"file":"zq.json","reason":"not JSON"}]}
        """;

    private const string Presets = """
        {"schema":"chronomock.presets/1","dir":"presets","presets":[{"file":"zq.json","id":"zq","applies_to":"both","market":"PL","calendar":"pl","name":{"en":"Name","pl":"Nazwa"},"explains":{"en":"Why?","pl":"Po co?"},"parameters":[{"id":"boundary","type":"variant","label":{"en":"Day","pl":"Dzień"},"default":"on_day","choices":[{"label":"on_day","days":0}]}],"moment":{"base":{"kind":"parameter","parameter":"boundary"},"steps":[{"kind":"shift","sign":"+","amount":18,"unit":"y"}]}}],"refused":[{"file":"zq2.json","reason":"no id"}]}
        """;

    private const string Moment = """
        {"schema":"chronomock.calc/1","moment":{"iso":"2024-02-29T00:00:00","zone_bias_min":-120,"base":"2024-01-31T00:00:00","steps":["+1mo"],"formats":{"iso_date":"2024-02-29","iso_datetime":"2024-02-29T00:00:00","us":"02/29/2024","pl":"29.02.2024","epoch_seconds":1709157600,"epoch_millis":1709157600000,"filetime":133536312000000000,"rfc1123":"Wed, 28 Feb 2024 22:00:00 GMT"},"metadata":{"weekday":"Thursday","iso_week_year":2024,"iso_week":9,"us_week":9,"day_of_year":60,"quarter":1,"is_leap_year":true,"days_from_today":-900,"business_day":true},"significance":["leap_day"],"clamped_steps":[{"step":1,"requested_day":31,"clamped_to":29}],"preset":{"id":"zq","name":"Name","explains":"Why?"}}}
        """;

    private const string Analysis = """
        {"schema":"chronomock.calc/1","analysis":{"input":"04/08/2026","ambiguous":true,"zone_bias_min":0,"readings":[{"reading":"us","iso":"2026-04-08T00:00:00","significance":[],"metadata":{"weekday":"Wednesday","iso_week_year":2026,"iso_week":15,"us_week":15,"day_of_year":98,"quarter":2,"is_leap_year":false,"days_from_today":0}}]}}
        """;

    /// <summary>What the window asks the engine for, and the reader of each answer.</summary>
    private static readonly (string Json, Func<string, object> Read)[] Answers =
    [
        (Presets, PresetCatalogueClient.Parse),
        (Calendars, CalendarCatalogueClient.Parse),
        (Moment, CalcClient.Parse),
        (Analysis, CalcClient.Parse),
    ];

    /// <summary>Whether every part a record says is always there is, all the way down, the entries of its lists
    /// among them.</summary>
    private static bool IsWhole(object value)
    {
        if (value is string or JsonElement || value.GetType().IsPrimitive)
        {
            return true;
        }

        if ((value is IDictionary map ? map.Values : value as IEnumerable) is { } list)
        {
            return list.Cast<object?>().All(entry => entry is not null && IsWhole(entry));
        }

        var nullability = new NullabilityInfoContext();
        return value.GetType().GetProperties(BindingFlags.Public | BindingFlags.Instance)
            .All(p => p.GetValue(value) is { } part ? IsWhole(part) : nullability.Create(p).ReadState != NullabilityState.NotNull);
    }

    /// <summary>A stream that hands its bytes over a few at a time, the way a pipe does.</summary>
    private sealed class InPieces(byte[] bytes, int piece) : MemoryStream(bytes)
    {
        public override ValueTask<int> ReadAsync(Memory<byte> buffer, CancellationToken cancellationToken = default)
            => base.ReadAsync(buffer[..Math.Min(piece, buffer.Length)], cancellationToken);
    }
}
