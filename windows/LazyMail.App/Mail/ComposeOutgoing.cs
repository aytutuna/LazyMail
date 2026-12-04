using uniffi.lazymail_core;

namespace LazyMail;

sealed record AttachedFile(string Name, string ContentType, byte[] Data);

// What the person filled in, as the core takes it for sending or for saving a draft.
sealed record ComposeFields(
    MailAddress? From,
    IReadOnlyList<MailAddress> To,
    IReadOnlyList<MailAddress> Cc,
    IReadOnlyList<MailAddress> Bcc,
    string Subject,
    string? InReplyTo,
    IReadOnlyList<string> References);

static class ComposeOutgoing
{
    // A plain message goes out as format=flowed text alone; a rich one as text and HTML.
    public static OutgoingMessage Build(ComposeFields f, EditorContent body, IEnumerable<AttachedFile> files)
    {
        var plain = body.Format == EditorFormat.Plain;
        return new OutgoingMessage(
            From: f.From,
            To: f.To.ToArray(),
            Cc: f.Cc.ToArray(),
            Bcc: f.Bcc.ToArray(),
            Subject: f.Subject,
            Text: body.Text,
            TextFlowed: plain,
            Html: plain ? null : body.Html,
            Attachments: files.Select(a => new OutgoingFile(a.Name, a.ContentType, a.Data)).ToArray(),
            InReplyTo: f.InReplyTo,
            References: f.References.ToArray());
    }
}
