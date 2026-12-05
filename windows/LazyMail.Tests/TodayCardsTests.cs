namespace LazyMail.Tests;

public class TodayCardsTests
{
    static TodayFacts Quiet(int accounts = 1) => new(accounts, 0, 0, 0, false, false);

    [Fact]
    public void NothingIsShownBeforeThereIsAnAccount()
    {
        Assert.Empty(TodayCards.Show(Quiet(0)));
    }

    [Fact]
    public void AQuietDayShowsOnlyTheInbox()
    {
        Assert.Equal([TodayCard.Inbox], TodayCards.Show(Quiet()));
    }

    [Fact]
    public void ACardAppearsOnlyWhenItHasSomethingToSay()
    {
        Assert.Equal([TodayCard.Inbox, TodayCard.Proposals], TodayCards.Show(Quiet() with { Proposals = 3 }));
        Assert.Equal([TodayCard.Inbox, TodayCard.RuleNotices], TodayCards.Show(Quiet() with { RuleNotices = 1 }));
        Assert.Equal([TodayCard.Inbox, TodayCard.SignIn], TodayCards.Show(Quiet() with { NeedsSignIn = 1 }));
        Assert.Equal([TodayCard.Inbox, TodayCard.JoinRequests], TodayCards.Show(Quiet() with { JoinRequests = 1 }));
        Assert.Equal([TodayCard.Inbox, TodayCard.Ai], TodayCards.Show(Quiet() with { AiSignedOut = true }));
        Assert.Equal([TodayCard.Inbox, TodayCard.Ai], TodayCards.Show(Quiet() with { HasAllowance = true }));
    }

    [Fact]
    public void EveryCardKeepsItsPlaceWhenSeveralAreShown()
    {
        var all = new TodayFacts(2, 1, 1, 1, true, true, 1);
        Assert.Equal([TodayCard.Inbox, TodayCard.Proposals, TodayCard.RuleNotices, TodayCard.SignIn, TodayCard.JoinRequests, TodayCard.Ai], TodayCards.Show(all));
    }

    [Fact]
    public void TheModelCardShowsWhileAModelIsFetchedAndAfterItFailed()
    {
        Assert.Equal([TodayCard.Inbox, TodayCard.Model], TodayCards.Show(Quiet() with { Model = ModelFetchState.Running }));
        Assert.Equal([TodayCard.Inbox, TodayCard.Model], TodayCards.Show(Quiet() with { Model = ModelFetchState.Failed }));
    }

    [Theory]
    [InlineData(false, true, null, AiCardLine.Plan)]
    [InlineData(false, true, 0UL, AiCardLine.UsedUp)]
    [InlineData(false, true, 1_500_000UL, AiCardLine.Left)]
    // An allowance kept from before the sign-in ended says nothing about now.
    [InlineData(true, true, 1_500_000UL, AiCardLine.SignedOut)]
    [InlineData(true, true, 0UL, AiCardLine.SignedOut)]
    [InlineData(false, false, null, AiCardLine.SignedOut)]
    public void TheAiCardFollowsTheSignInBeforeTheAllowance(bool signedOut, bool hasAllowance, ulong? remaining, AiCardLine expected) =>
        Assert.Equal(expected, TodayCards.Ai(signedOut, hasAllowance, remaining));
}
