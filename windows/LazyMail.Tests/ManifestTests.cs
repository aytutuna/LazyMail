using System.Xml.Linq;

namespace LazyMail.Tests;

public class ManifestTests
{
    static XDocument Load()
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir != null && !File.Exists(Path.Combine(dir.FullName, "LazyMail.App", "app.manifest"))) dir = dir.Parent;
        Assert.NotNull(dir);
        return XDocument.Load(Path.Combine(dir!.FullName, "LazyMail.App", "app.manifest"));
    }

    [Fact]
    public void DeclaresPerMonitorV2Awareness()
    {
        var awareness = Load().Descendants().Single(e => e.Name.LocalName == "dpiAwareness");
        Assert.Equal("PerMonitorV2", awareness.Value);
        var legacy = Load().Descendants().Single(e => e.Name.LocalName == "dpiAware");
        Assert.Equal("true/pm", legacy.Value);
    }
}
