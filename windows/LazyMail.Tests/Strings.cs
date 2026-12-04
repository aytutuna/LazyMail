using System.Xml.Linq;

namespace LazyMail;

// The app's own texts, read from the same resource file, for the code compiled into these tests.
static class Strings
{
    static readonly Dictionary<string, string> text = XDocument
        .Load(Path.Combine(AppContext.BaseDirectory, "Resources.resw"))
        .Root!.Elements("data")
        .ToDictionary(d => (string)d.Attribute("name")!, d => (string)d.Element("value")!);

    public static string Get(string name) => text[name];
}
