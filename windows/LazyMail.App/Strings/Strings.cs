using Microsoft.Windows.ApplicationModel.Resources;

namespace LazyMail;

static class Strings
{
    static readonly ResourceLoader loader = new();

    public static string Get(string name) => loader.GetString(name);
}
