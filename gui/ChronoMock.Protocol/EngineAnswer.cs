using System.Text.Json;
using System.Text.Json.Serialization;

namespace ChronoMock.Protocol;

/// <summary>
/// One answer of the engine's one-shot commands (<c>calc</c>, <c>presets</c>, <c>calendars</c>), read whole or
/// refused with a <see cref="CalcException"/> that says which of the three it is: no JSON, a schema this build
/// does not read, or an answer with a part missing. The schema is asked first, because a later one is free to
/// have other parts, and calling its answer damaged would send the reader looking for the wrong fault.
/// </summary>
internal static class EngineAnswer
{
    /// <param name="json">What the engine wrote to its standard output.</param>
    /// <param name="what">What was asked for, as the sentence of a refusal names it.</param>
    /// <param name="schema">The one schema this build reads for it.</param>
    internal static T Read<T>(string json, string what, string schema)
        where T : class
    {
        Header? header;
        try
        {
            header = JsonSerializer.Deserialize<Header>(json);
        }
        catch (JsonException e)
        {
            throw new CalcException($"{what} was not valid JSON: {e.Message}", 0);
        }

        if (header?.Schema is { } said && said != schema)
        {
            throw new CalcException($"{what} came in schema '{said}', and this window reads {schema}", 0);
        }

        try
        {
            return JsonSerializer.Deserialize<T>(json, ProtocolJson.Options) ?? throw new JsonException("there is nothing in it");
        }
        catch (JsonException e)
        {
            throw Incomplete(what, e.Message);
        }
    }

    /// <summary>The refusal of an answer with something missing, under the key the window has a sentence for.</summary>
    internal static CalcException Incomplete(string what, string why)
        => new($"{what} is incomplete: {why} (calc.incomplete_result)", 0);

    private sealed record Header([property: JsonPropertyName("schema")] string? Schema);
}
