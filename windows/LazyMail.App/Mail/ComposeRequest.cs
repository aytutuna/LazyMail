using uniffi.lazymail_core;

namespace LazyMail;

enum ComposeKind
{
    New,
    Reply,
    ReplyAll,
    Forward,
    Draft,
}

// What a compose window is asked to open: a blank message, an answer to the email with this
// local id, or a saved draft.
sealed record ComposeRequest(ComposeKind Kind, string AccountId, long MessageId = 0, DraftInfo? Draft = null, MailtoLink? Link = null)
{
    public static ComposeRequest NewMail(string accountId) => new(ComposeKind.New, accountId);

    public static ComposeRequest FromLink(string accountId, MailtoLink link) => new(ComposeKind.New, accountId, Link: link);

    public static ComposeRequest Reply(string accountId, long messageId, bool all = false) =>
        new(all ? ComposeKind.ReplyAll : ComposeKind.Reply, accountId, messageId);

    public static ComposeRequest Forward(string accountId, long messageId) => new(ComposeKind.Forward, accountId, messageId);

    public static ComposeRequest Reopen(string accountId, DraftInfo draft) => new(ComposeKind.Draft, accountId, draft.Summary.Id, draft);
}
