using Xunit;

namespace LazyMail.Tests;

public class RestartArgumentsTests
{
    [Fact]
    public void NewCopyGetsTheOldPidAndKeepsOtherArguments()
    {
        var args = RestartArguments.ForNewCopy(["a b", "--tray", "50%PATH%"], 42);
        Assert.Equal(["a b", "50%PATH%", "--after", "42"], args);
    }

    [Fact]
    public void AnEarlierAfterIsReplaced()
    {
        var args = RestartArguments.ForNewCopy(["--after", "7", "x"], 42);
        Assert.Equal(["x", "--after", "42"], args);
    }

    [Fact]
    public void PidIsReadFromTheCommandLine()
    {
        Assert.Equal(42, RestartArguments.PidToWaitFor(["x", "--after", "42"]));
        Assert.Null(RestartArguments.PidToWaitFor(["x"]));
        Assert.Null(RestartArguments.PidToWaitFor(["--after"]));
        Assert.Null(RestartArguments.PidToWaitFor(["--after", "abc"]));
        Assert.Null(RestartArguments.PidToWaitFor(["--after", "-3"]));
    }
}
