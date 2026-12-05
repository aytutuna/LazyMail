namespace LazyMail;

enum TodayCard
{
    Inbox,
    Proposals,
    RuleNotices,
    SignIn,
    JoinRequests,
    Ai,
    Model,
}

// What the hosted allowance card says.
public enum AiCardLine
{
    SignedOut,
    UsedUp,
    Plan,
    Left,
}

readonly record struct TodayFacts(int Accounts, int Proposals, int RuleNotices, int NeedsSignIn, bool AiSignedOut, bool HasAllowance, int JoinRequests = 0, ModelFetchState Model = ModelFetchState.None);

// What Today shows in M4 (Question 8): a card appears only when it has something to say, and nothing
// is shown disabled or promised. The briefing, events, to-dos and the assistant box come with the
// milestones that supply them.
static class TodayCards
{
    public static IReadOnlyList<TodayCard> Show(TodayFacts facts)
    {
        var cards = new List<TodayCard>();
        if (facts.Accounts > 0) cards.Add(TodayCard.Inbox);
        if (facts.Proposals > 0) cards.Add(TodayCard.Proposals);
        if (facts.RuleNotices > 0) cards.Add(TodayCard.RuleNotices);
        if (facts.NeedsSignIn > 0) cards.Add(TodayCard.SignIn);
        if (facts.JoinRequests > 0) cards.Add(TodayCard.JoinRequests);
        if (facts.AiSignedOut || facts.HasAllowance) cards.Add(TodayCard.Ai);
        if (facts.Model != ModelFetchState.None) cards.Add(TodayCard.Model);
        return cards;
    }

    // Signed out comes first: an allowance kept from before the sign-in ended says nothing about now.
    // `remaining` is null for a plan with no cap.
    public static AiCardLine Ai(bool signedOut, bool hasAllowance, ulong? remaining)
    {
        if (signedOut || !hasAllowance) return AiCardLine.SignedOut;
        if (remaining == 0) return AiCardLine.UsedUp;
        return remaining is null ? AiCardLine.Plan : AiCardLine.Left;
    }
}
