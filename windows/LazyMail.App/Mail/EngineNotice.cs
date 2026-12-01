using System.Globalization;
using uniffi.lazymail_core;

namespace LazyMail;

enum NoticeStep
{
    // Nothing leaves this computer, or the person has already seen where it goes.
    Go,
    // Say who receives the mail and what it costs, and wait for a yes.
    Ask,
}

// What the person sees before the organizer sends mail to an engine (section 14 and promise 4).
static class EngineNotice
{
    // Only the hosted notice is remembered, and it is remembered for hosted AI alone, so accepting
    // an own cloud key's cost never counts as having seen who receives the mail through Alazy.
    public static string? SeenKey(AiEngineClass engine, string address) =>
        engine == AiEngineClass.Hosted ? LocalKeys.OrganizeNotice + "hosted." + address.ToLowerInvariant() : null;

    // Hosted AI is explained once per account; the person's own cloud key shows its cost before
    // every request.
    public static NoticeStep Needed(AiEngineClass engine, bool seenBefore) => engine switch
    {
        AiEngineClass.Local => NoticeStep.Go,
        AiEngineClass.Hosted => seenBefore ? NoticeStep.Go : NoticeStep.Ask,
        _ => NoticeStep.Ask,
    };

    // The estimate refuses an account the person has not allowed to use a hosted or cloud engine.
    public static bool AccountNotAllowed(CoreException e) => e is CoreException.Ai { code: "nothing_allowed" };

    // Rounded up to the cent, since it is an upper bound. Null when the model has no known price.
    public static string? Cost(double? usd) => usd switch
    {
        null => null,
        var v => (Math.Ceiling(v.Value * 100) / 100).ToString("$0.00", CultureInfo.InvariantCulture),
    };
}
