using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace LazyMail;

// Everything here belongs to this PC and is never synced.
sealed class GeneralSection(SettingsContext ctx) : SettingsSection(ctx, "SettingsGeneral")
{
    protected override Task Fill(StackPanel into)
    {
        var local = Ctx.Local;
        // Language names are written in their own language.
        Choice[] languages = [new("", Strings.Get("LanguageSystem")), new("en-US", "English (United States)")];
        into.Children.Add(Note(Strings.Get("GeneralDeviceNote")));
        into.Children.Add(Pick("GeneralAppearance",
            [new(Appearance.System, Strings.Get("AppearanceSystem")), new(Appearance.Light, Strings.Get("AppearanceLight")), new(Appearance.Dark, Strings.Get("AppearanceDark"))],
            local.Get(LocalKeys.Appearance, Appearance.System),
            value =>
            {
                Appearance.Set(local, value);
                return Task.CompletedTask;
            }));
        var system = Appearance.SystemAccent();
        var accents = Accent.Offered(system).Select(a => new Choice(a.Key, Strings.Get(AccentLabel(a.Key)))).ToList();
        into.Children.Add(Pick("GeneralAccent", accents, Accent.Pick(local.Get<string?>(LocalKeys.AccentChoice, null), system).Key,
            value =>
            {
                local.Set(LocalKeys.AccentChoice, value);
                Appearance.Apply(Appearance.Current(local));
                return Task.CompletedTask;
            }));
        into.Children.Add(Pick("GeneralLanguage", languages, local.Get(LocalKeys.Language, ""),
            async value =>
            {
                local.Set(LocalKeys.Language, value);
                if (await Ask("GeneralLanguage", Strings.Get("GeneralLanguageRestart"), "GeneralRestartNow")) App.Running!.Restart();
            }));
        into.Children.Add(Heading("GeneralBackground"));
        into.Children.Add(Toggle("GeneralTray", local.Get(LocalKeys.Tray, true), on =>
        {
            local.Set(LocalKeys.Tray, on);
            App.Running!.UseTray(on);
            return Task.CompletedTask;
        }));
        into.Children.Add(Toggle("GeneralStartAtLogin", local.Get(LocalKeys.StartAtLogin, false), async on =>
        {
            try
            {
                App.UseStartAtLogin(on);
            }
            catch (Exception e) when (e is UnauthorizedAccessException or System.Security.SecurityException)
            {
                // The switch is back where it was before the message shows.
                await Rebuild();
                throw;
            }
            local.Set(LocalKeys.StartAtLogin, on);
        }));
        into.Children.Add(Toggle("GeneralCrashReports", local.Get(LocalKeys.CrashReports, false), on =>
        {
            local.Set(LocalKeys.CrashReports, on);
            return Task.CompletedTask;
        }));
        return Task.CompletedTask;
    }

    static string AccentLabel(string key) => key switch
    {
        "plum" => "AccentPlum",
        "blue" => "AccentBlue",
        Accent.SystemKey => "AccentSystem",
        _ => "AccentGreen",
    };
}
