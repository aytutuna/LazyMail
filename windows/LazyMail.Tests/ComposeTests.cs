using uniffi.lazymail_core;

namespace LazyMail.Tests;

public class ComposeReplyTests
{
    const string Me = "me@x.test";

    static MessageDetail Detail(string fromAddr, string to, string cc = "", string subject = "Plan", string? id = "<m1@x.test>", string[]? refs = null, string replyTo = "") => new(
        new MessageSummary(1, 1, 1, subject, "Ann", fromAddr, 0, new FlagSet(true, false, false, false, false), false, ""),
        to,
        cc,
        replyTo,
        id,
        null,
        refs ?? [],
        [],
        "body",
        null,
        []);

    static string[] Emails(IEnumerable<MailAddress> a) => a.Select(x => x.Email).ToArray();

    [Fact]
    public void AReplyGoesToTheSenderAlone()
    {
        var plan = ComposeReply.Plan(ComposeKind.Reply, Detail("ann@y.test", "me@x.test, bob@y.test", "cy@y.test"), Me);
        Assert.Equal(["ann@y.test"], Emails(plan.To));
        Assert.Empty(plan.Cc);
    }

    [Fact]
    public void ReplyAllKeepsEveryoneButTheSenderOfTheReplyAndNoOneTwice()
    {
        var plan = ComposeReply.Plan(ComposeKind.ReplyAll, Detail("ann@y.test", "ME@x.test, bob@y.test, ANN@y.test", "cy@y.test, bob@y.test, me@x.test"), Me);
        Assert.Equal(["ann@y.test", "bob@y.test"], Emails(plan.To));
        Assert.Equal(["cy@y.test"], Emails(plan.Cc));
    }

    [Fact]
    public void ReplyingToSomethingTheCallerSentGoesToWhoGotIt()
    {
        var plan = ComposeReply.Plan(ComposeKind.Reply, Detail(Me, "bob@y.test"), Me);
        Assert.Equal(["bob@y.test"], Emails(plan.To));
        var all = ComposeReply.Plan(ComposeKind.ReplyAll, Detail(Me, "bob@y.test, cy@y.test", "dee@y.test"), Me);
        Assert.Equal(["bob@y.test", "cy@y.test"], Emails(all.To));
        Assert.Equal(["dee@y.test"], Emails(all.Cc));
    }

    [Fact]
    public void AReplyGoesWhereTheReplyToHeaderSays()
    {
        var plan = ComposeReply.Plan(ComposeKind.Reply, Detail("noreply@shop.test", "me@x.test", replyTo: "Support <support@shop.test>"), Me);
        Assert.Equal(["support@shop.test"], Emails(plan.To));
        Assert.Empty(plan.Cc);
    }

    [Fact]
    public void ReplyAllAnswersTheReplyToAndKeepsTheSenderInCc()
    {
        var plan = ComposeReply.Plan(ComposeKind.ReplyAll, Detail("ann@y.test", "me@x.test, bob@y.test", "cy@y.test", replyTo: "list@y.test"), Me);
        Assert.Equal(["list@y.test", "bob@y.test"], Emails(plan.To));
        Assert.Equal(["ann@y.test", "cy@y.test"], Emails(plan.Cc));
    }

    [Fact]
    public void AReplyToOnSomethingTheCallerSentIsIgnored()
    {
        var plan = ComposeReply.Plan(ComposeKind.Reply, Detail(Me, "bob@y.test", replyTo: "other@x.test"), Me);
        Assert.Equal(["bob@y.test"], Emails(plan.To));
    }

    [Theory]
    [InlineData(null, 1, "New")]
    [InlineData("m1@x.test", 1, "Reply")]
    [InlineData("m1@x.test", 3, "ReplyAll")]
    public void AReopenedDraftIsJudgedByItsHeaders(string? inReplyTo, int recipients, string expected) =>
        Assert.Equal(Enum.Parse<ComposeKind>(expected), ComposeReply.DraftKind(inReplyTo, recipients));

    [Fact]
    public void AForwardStartsWithNoRecipients()
    {
        var plan = ComposeReply.Plan(ComposeKind.Forward, Detail("ann@y.test", "me@x.test"), Me);
        Assert.Empty(plan.To);
        Assert.Empty(plan.Cc);
        Assert.Equal("Fwd: Plan", plan.Subject);
    }

    [Theory]
    [InlineData("Reply", "Plan", "Re: Plan")]
    [InlineData("Reply", "RE: Plan", "RE: Plan")]
    [InlineData("ReplyAll", "re:Plan", "re:Plan")]
    [InlineData("Forward", "Fwd: Plan", "Fwd: Plan")]
    [InlineData("Forward", "FW: Plan", "FW: Plan")]
    [InlineData("Forward", "Re: Plan", "Fwd: Re: Plan")]
    [InlineData("New", "Plan", "Plan")]
    public void PrefixesTheSubjectOnce(string kind, string subject, string expected) =>
        Assert.Equal(expected, ComposeReply.Subject(Enum.Parse<ComposeKind>(kind), subject));

    [Fact]
    public void ThreadsTheAnswerOntoTheMailItAnswers()
    {
        var plan = ComposeReply.Plan(ComposeKind.Reply, Detail("ann@y.test", Me, refs: ["a@x.test", "b@x.test"]), Me);
        Assert.Equal("m1@x.test", plan.InReplyTo);
        Assert.Equal(["a@x.test", "b@x.test", "m1@x.test"], plan.References);
    }

    [Fact]
    public void AMailWithoutAnIdStartsNoThread()
    {
        var plan = ComposeReply.Plan(ComposeKind.Reply, Detail("ann@y.test", Me, id: null), Me);
        Assert.Null(plan.InReplyTo);
        Assert.Empty(plan.References);
    }

    [Fact]
    public void ALongThreadKeepsItsFirstAndLastIds()
    {
        var refs = Enumerable.Range(1, 40).Select(i => $"r{i}@x.test").ToArray();
        var plan = ComposeReply.Plan(ComposeKind.Reply, Detail("ann@y.test", Me, refs: refs), Me);
        Assert.Equal(20, plan.References.Count);
        Assert.Equal("r1@x.test", plan.References[0]);
        Assert.Equal("m1@x.test", plan.References[^1]);
        Assert.Equal("r40@x.test", plan.References[^2]);
    }
}

public class ComposeChecksTests
{
    const string Me = "me@corp.test";

    static IReadOnlyList<SendWarning> Check(ComposeKind kind, string[] to, string typed = "hi", int files = 0, long bytes = 0, ulong? limit = null, string own = Me) =>
        ComposeChecks.Check(kind, own, to, typed, files, bytes, 1000, limit);

    [Fact]
    public void ReplyAllToPeopleOutsideTheOwnDomainIsFlagged()
    {
        var found = Check(ComposeKind.ReplyAll, ["ann@corp.test", "bob@other.test", "BOB@other.test", "cy@third.test"]);
        var warning = Assert.Single(found);
        Assert.Equal(SendWarningKind.OutsideAddresses, warning.Kind);
        Assert.Equal("bob@other.test, cy@third.test", warning.Detail);
    }

    [Fact]
    public void OnlyAReplyAllIsAskedAboutOutsiders()
    {
        Assert.Empty(Check(ComposeKind.Reply, ["bob@other.test"]));
        Assert.Empty(Check(ComposeKind.New, ["bob@other.test"]));
    }

    [Fact]
    public void AMailboxAtAProviderEveryoneUsesHasNoOutsiders()
    {
        Assert.Empty(Check(ComposeKind.ReplyAll, ["bob@other.test"], own: "me@gmail.com"));
    }

    [Theory]
    [InlineData("See the attached file", true)]
    [InlineData("I have attached it", true)]
    [InlineData("Attachments below", true)]
    [InlineData("the file is enclosed", true)]
    [InlineData("nothing special", false)]
    [InlineData("detached house", false)]
    public void NoticesAMentionedAttachmentThatIsMissing(string typed, bool warns)
    {
        var found = Check(ComposeKind.New, ["a@x.test"], typed);
        Assert.Equal(warns, found.Any(w => w.Kind == SendWarningKind.MissingAttachment));
    }

    [Fact]
    public void AnAttachedFileSilencesIt() =>
        Assert.Empty(Check(ComposeKind.New, ["a@x.test"], "see attached", files: 1, bytes: 10));

    [Fact]
    public void WarnsWhenTheMailIsOverTheServersLimit()
    {
        var mb = 1024L * 1024;
        var found = Check(ComposeKind.New, ["a@x.test"], files: 1, bytes: 30 * mb, limit: (ulong)(35 * mb));
        var warning = Assert.Single(found);
        Assert.Equal(SendWarningKind.TooLarge, warning.Kind);
        Assert.Equal("35", warning.Limit);
        Assert.StartsWith("40", warning.Detail);
    }

    [Fact]
    public void AttachmentsGrowByAThirdOnTheWire()
    {
        var mb = 1024L * 1024;
        Assert.Empty(Check(ComposeKind.New, ["a@x.test"], files: 1, bytes: 24 * mb, limit: (ulong)(33 * mb)));
        Assert.Single(Check(ComposeKind.New, ["a@x.test"], files: 1, bytes: 25 * mb, limit: (ulong)(33 * mb)));
    }

    [Fact]
    public void NoLimitMeansNoSizeWarning() =>
        Assert.Empty(Check(ComposeKind.New, ["a@x.test"], files: 1, bytes: 500L * 1024 * 1024, limit: null));
}

public class ComposeBridgeTests
{
    [Fact]
    public void ReadsTheContentTheEditorSends()
    {
        var json = """{"type":"content","id":"c1","format":"plain","html":"<p>a</p>","text":"a","typed":"a"}""";
        var content = Assert.IsType<EditorEvent.Content>(ComposeBridge.Parse(json)).Value;
        Assert.Equal(new EditorContent("c1", EditorFormat.Plain, "<p>a</p>", "a", "a"), content);
    }

    [Theory]
    [InlineData("""{"type":"changed"}""", typeof(EditorEvent.Changed))]
    [InlineData("""{"type":"paste-image"}""", typeof(EditorEvent.PasteImage))]
    [InlineData("""{"type":"drop-files"}""", typeof(EditorEvent.DropFiles))]
    [InlineData("""{"type":"shortcut","name":"save"}""", typeof(EditorEvent.Shortcut))]
    [InlineData("""{"type":"paste-html","html":"<b>x</b>"}""", typeof(EditorEvent.PasteHtml))]
    public void ReadsTheOtherMessages(string json, Type expected) => Assert.IsType(expected, ComposeBridge.Parse(json));

    [Theory]
    [InlineData("not json")]
    [InlineData("""{"type":"content","id":"c1","format":"rtf"}""")]
    [InlineData("""{"type":"content","format":"rich"}""")]
    [InlineData("""{"type":"paste-html","html":3}""")]
    [InlineData("""{"type":"navigate"}""")]
    [InlineData("""{"type":"shortcut","name":"quit"}""")]
    [InlineData("[]")]
    public void IgnoresWhatThePageShouldNotSend(string json) => Assert.Null(ComposeBridge.Parse(json));

    [Fact]
    public void WritesTheQuoteTheEditorPageExpects()
    {
        var quote = new QuoteSource("reply", "Ann <a@x.test>", ["me@x.test"], [], "Mon", "Plan", "<p>old</p>");
        var json = System.Text.Json.Nodes.JsonNode.Parse(ComposeBridge.SetContent(EditorFormat.Rich, "", "", quote))!;
        Assert.Equal("set-content", (string?)json["type"]);
        Assert.Equal("reply", (string?)json["quote"]!["kind"]);
        Assert.Equal("me@x.test", (string?)json["quote"]!["to"]![0]);
        Assert.Equal("<p>old</p>", (string?)json["quote"]!["html"]);
    }

    [Fact]
    public void MarksASavedTextPartAsFlowed()
    {
        var plain = System.Text.Json.Nodes.JsonNode.Parse(ComposeBridge.SetContent(EditorFormat.Plain, "", "a ", flowed: true))!;
        Assert.True((bool)plain["flowed"]!);
        Assert.Null(System.Text.Json.Nodes.JsonNode.Parse(ComposeBridge.SetContent(EditorFormat.Plain, "", "a"))!["flowed"]);
    }

    [Fact]
    public void TellsThePageToPasteAsText()
    {
        var on = System.Text.Json.Nodes.JsonNode.Parse(ComposeBridge.SetContent(EditorFormat.Rich, "", "", pasteAsText: true))!;
        Assert.True((bool)on["pasteAsText"]!);
        Assert.Null(System.Text.Json.Nodes.JsonNode.Parse(ComposeBridge.SetContent(EditorFormat.Rich, "", ""))!["pasteAsText"]);
        var later = System.Text.Json.Nodes.JsonNode.Parse(ComposeBridge.PasteAsText(true))!;
        Assert.Equal("paste-as-text", (string?)later["type"]);
        Assert.True((bool)later["on"]!);
    }
}

public class ComposeOutgoingTests
{
    static readonly ComposeFields Fields = new(null, [new MailAddress(null, "a@x.test")], [], [], "Hello", "m1@x.test", ["m1@x.test"]);

    [Fact]
    public void ARichMessageGoesOutAsTextAndHtml()
    {
        var m = ComposeOutgoing.Build(Fields, new EditorContent("c", EditorFormat.Rich, "<p>x</p>", "x", "x"), []);
        Assert.Equal("<p>x</p>", m.Html);
        Assert.Equal("x", m.Text);
        Assert.False(m.TextFlowed);
        Assert.Equal("m1@x.test", m.InReplyTo);
    }

    [Fact]
    public void APlainMessageGoesOutAsFlowedTextAlone()
    {
        var m = ComposeOutgoing.Build(Fields, new EditorContent("c", EditorFormat.Plain, "<p>x</p>", "x", "x"), [new AttachedFile("a.txt", "text/plain", [1])]);
        Assert.Null(m.Html);
        Assert.True(m.TextFlowed);
        var file = Assert.Single(m.Attachments);
        Assert.Equal("a.txt", file.Filename);
    }
}
