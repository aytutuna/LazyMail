using System.Text.RegularExpressions;
using uniffi.lazymail_core;

namespace LazyMail;

sealed record ReplyPlan(IReadOnlyList<MailAddress> To, IReadOnlyList<MailAddress> Cc, string Subject, string? InReplyTo, IReadOnlyList<string> References);

// Who a reply goes to, what it is called and what it points back at.
static partial class ComposeReply
{
    // A long thread keeps its first and last ids; mail servers and clients cut the header anyway.
    const int MaxReferences = 20;

    [GeneratedRegex(@"^\s*re\s*:", RegexOptions.IgnoreCase)]
    private static partial Regex ReplyPrefix();

    [GeneratedRegex(@"^\s*(fwd?)\s*:", RegexOptions.IgnoreCase)]
    private static partial Regex ForwardPrefix();

    public static ReplyPlan Plan(ComposeKind kind, MessageDetail m, string own)
    {
        var from = new MailAddress(string.IsNullOrWhiteSpace(m.Summary.FromName) ? null : m.Summary.FromName, m.Summary.FromAddr);
        var to = new List<MailAddress>();
        var cc = new List<MailAddress>();
        if (kind is ComposeKind.Reply or ComposeKind.ReplyAll)
        {
            var original = MailAddresses.Parse(m.To).Addresses;
            // Answering something the person sent goes to whoever it was sent to.
            var mine = MailAddresses.Same(from.Email, own);
            // The sender asked for answers to go elsewhere (a shop's no-reply address, a list).
            var replyTo = MailAddresses.Parse(m.ReplyTo).Addresses;
            if (!mine) to.AddRange(replyTo.Count > 0 ? replyTo : [from]);
            if (kind == ComposeKind.ReplyAll || mine) to.AddRange(original);
            if (kind == ComposeKind.ReplyAll)
            {
                if (!mine && replyTo.Count > 0) cc.Add(from);
                cc.AddRange(MailAddresses.Parse(m.Cc).Addresses);
            }
            to = Others(to, own, []);
            cc = Others(cc, own, to);
            if (to.Count == 0 && cc.Count == 0 && !mine) to.Add(from);
        }
        var id = Bare(m.MessageId);
        var references = m.References.Select(Bare).Where(r => r.Length > 0).ToList();
        if (id.Length > 0 && !references.Contains(id)) references.Add(id);
        if (references.Count > MaxReferences) references = [references[0], .. references.Skip(references.Count - (MaxReferences - 1))];
        return new(to, cc, Subject(kind, m.Summary.Subject), id.Length > 0 ? id : null, references);
    }

    // What a saved draft started as, judged by its headers: an answer to several people is a reply to all.
    public static ComposeKind DraftKind(string? inReplyTo, int recipients) =>
        inReplyTo is null ? ComposeKind.New : recipients > 1 ? ComposeKind.ReplyAll : ComposeKind.Reply;

    public static string Subject(ComposeKind kind, string subject) => kind switch
    {
        ComposeKind.Reply or ComposeKind.ReplyAll => ReplyPrefix().IsMatch(subject) ? subject : $"Re: {subject}",
        ComposeKind.Forward => ForwardPrefix().IsMatch(subject) ? subject : $"Fwd: {subject}",
        _ => subject,
    };

    // The list without the person's own address and without anyone twice or already in `taken`.
    static List<MailAddress> Others(IEnumerable<MailAddress> list, string own, IEnumerable<MailAddress> taken)
    {
        var seen = new HashSet<string>(taken.Select(a => a.Email), StringComparer.OrdinalIgnoreCase) { own };
        return list.Where(a => seen.Add(a.Email)).ToList();
    }

    static string Bare(string? id) => (id ?? "").Trim().Trim('<', '>').Trim();
}
