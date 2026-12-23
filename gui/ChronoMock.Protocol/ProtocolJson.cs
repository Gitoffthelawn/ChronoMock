using System.Collections;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Text.Json.Serialization.Metadata;

namespace ChronoMock.Protocol;

/// <summary>
/// Wire constants and the shared JSON options for the machine protocol (ADR-6, docs/08).
/// Mirrors the authoritative Rust contract in <c>crates/proto</c>, not docs/08 (which drifts:
/// no session_id, no standalone warning event, empty capabilities today).
/// </summary>
public static class ProtocolJson
{
    /// <summary>Wire protocol version carried in every message (mirrors <c>chrono_proto::PROTOCOL_VERSION</c>).</summary>
    public const int ProtocolVersion = 1;

    /// <summary>
    /// The longest protocol line a reader takes (mirrors <c>MAX_PROTOCOL_LINE</c> in <c>crates/cli/src/wire.rs</c>,
    /// checked by <c>RustConstantMirrorTests</c>). A line of this many bytes or more, its newline not counted,
    /// is read to its end and skipped whole rather than handed on cut, because the rest of it would arrive as
    /// the next line (R4-N52).
    /// </summary>
    public const int MaxProtocolLine = 1024 * 1024;

    /// <summary>
    /// Shared options: omit null fields on write (the core omits <c>None</c> via serde
    /// <c>skip_serializing_if</c>), and ignore unknown fields on read (additive evolution, docs/08 section 2).
    /// <para>
    /// A part the types here say is always there has to be there. An answer without one is refused as a whole,
    /// with the reason, where its reader catches that - instead of failing later in the code that uses it.
    /// </para>
    /// </summary>
    public static JsonSerializerOptions Options { get; } = new()
    {
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull,
        RespectNullableAnnotations = true,
        TypeInfoResolver = new DefaultJsonTypeInfoResolver { Modifiers = { RequireWhatIsAlwaysThere } },
    };

    /// <summary>
    /// Makes a part of a record required when its type leaves no room for its absence. The serializer's own
    /// switch for this asks for every part, and the engine leaves out the ones that are null.
    /// <para>
    /// The entries of a list and the texts of a name in several languages are asked for here too, because the
    /// serializer never looks at those: a null arrived where the type has no place for one. No list of this
    /// protocol does.
    /// </para>
    /// </summary>
    private static void RequireWhatIsAlwaysThere(JsonTypeInfo type)
    {
        foreach (var part in type.Properties.Where(p => p.AssociatedParameter is { IsNullable: false, HasDefaultValue: false }))
        {
            part.IsRequired = true;
        }

        var lists = type.Properties
            .Where(p => p.PropertyType != typeof(string) && typeof(IEnumerable).IsAssignableFrom(p.PropertyType))
            .ToArray();
        if (lists.Length > 0)
        {
            type.OnDeserialized = read =>
            {
                if (lists.FirstOrDefault(p => HoldsNull(p.Get?.Invoke(read))) is { } list)
                {
                    throw new JsonException($"an entry of '{list.Name}' is not there");
                }
            };
        }
    }

    private static bool HoldsNull(object? list)
        => (list is IDictionary map ? map.Values : list as IEnumerable)?.Cast<object?>().Contains(null) ?? false;
}
