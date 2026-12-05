using System.Text.Json;
using System.Text.Json.Nodes;
using uniffi.lazymail_core;

namespace LazyMail;

enum EditorFormat
{
    Rich,
    Plain,
}

// What the editor page reports for get-content: the message body in both shapes, and what the person
// typed apart from any quoted mail.
sealed record EditorContent(string Id, EditorFormat Format, string Html, string Text, string Typed);

abstract record EditorEvent
{
    public sealed record Changed : EditorEvent;
    public sealed record Content(EditorContent Value) : EditorEvent;
    public sealed record PasteHtml(string Html) : EditorEvent;
    public sealed record PasteImage : EditorEvent;
    public sealed record DropFiles : EditorEvent;
    public sealed record Shortcut(string Name) : EditorEvent;
}

// The messages between the compose window and the editor page (web/src/host.ts).
static class ComposeBridge
{
    public static string Name(EditorFormat f) => f == EditorFormat.Plain ? "plain" : "rich";

    public static string SetContent(EditorFormat format, string html, string text, QuoteSource? quote = null, bool flowed = false, bool pasteAsText = false)
    {
        var msg = new JsonObject { ["type"] = "set-content", ["format"] = Name(format), ["html"] = html, ["text"] = text };
        if (flowed) msg["flowed"] = true;
        if (pasteAsText) msg["pasteAsText"] = true;
        if (quote is not null)
        {
            msg["quote"] = new JsonObject
            {
                ["kind"] = quote.Kind,
                ["from"] = quote.From,
                ["to"] = new JsonArray(quote.To.Select(t => (JsonNode)t).ToArray()),
                ["cc"] = new JsonArray(quote.Cc.Select(t => (JsonNode)t).ToArray()),
                ["date"] = quote.Date,
                ["subject"] = quote.Subject,
                ["html"] = quote.Html,
            };
        }
        return msg.ToJsonString();
    }

    public static string GetContent(string id) => new JsonObject { ["type"] = "get-content", ["id"] = id }.ToJsonString();

    public static string InsertHtml(string html) => new JsonObject { ["type"] = "insert-html", ["html"] = html }.ToJsonString();

    public static string PasteAsText(bool on) => new JsonObject { ["type"] = "paste-as-text", ["on"] = on }.ToJsonString();

    public static string Focus() => new JsonObject { ["type"] = "focus" }.ToJsonString();

    // Null for anything the page should not have sent.
    public static EditorEvent? Parse(string json)
    {
        try
        {
            var o = JsonNode.Parse(json) as JsonObject;
            switch (o?["type"]?.GetValue<string>())
            {
                case "changed":
                    return new EditorEvent.Changed();
                case "paste-html":
                    return o["html"] is JsonValue h && h.TryGetValue<string>(out var html) ? new EditorEvent.PasteHtml(html) : null;
                case "paste-image":
                    return new EditorEvent.PasteImage();
                case "drop-files":
                    return new EditorEvent.DropFiles();
                case "shortcut":
                    var shortcut = o["name"]?.GetValue<string>();
                    return shortcut is "send" or "save" ? new EditorEvent.Shortcut(shortcut) : null;
                case "content":
                    var format = o["format"]?.GetValue<string>() switch { "rich" => EditorFormat.Rich, "plain" => EditorFormat.Plain, _ => (EditorFormat?)null };
                    if (format is null || o["id"]?.GetValue<string>() is not { } id) return null;
                    return new EditorEvent.Content(new(
                        id,
                        format.Value,
                        o["html"]?.GetValue<string>() ?? "",
                        o["text"]?.GetValue<string>() ?? "",
                        o["typed"]?.GetValue<string>() ?? ""));
                default:
                    return null;
            }
        }
        catch (Exception e) when (e is JsonException or InvalidOperationException or FormatException)
        {
            return null;
        }
    }
}

// The email a reply or forward quotes, in the words the editor page puts above it.
sealed record QuoteSource(string Kind, string From, IReadOnlyList<string> To, IReadOnlyList<string> Cc, string Date, string Subject, string Html);
