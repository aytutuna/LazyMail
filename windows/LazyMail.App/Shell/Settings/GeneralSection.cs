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
        into.Children.Add(Pick("GeneralLanguage", languages, local.Get(LocalKeys.Language, ""),
            async value =>
            {
                local.Set(LocalKeys.Language, value);
                await Tell("GeneralLanguage", Strings.Get("GeneralLanguageRestart"));
            }));
        into.Children.Add(Heading("GeneralBackground"));
        into.Children.Add(Toggle("GeneralTray", local.Get(LocalKeys.Tray, true), on =>
        {
            local.Set(LocalKeys.Tray, on);
            return Task.CompletedTask;
        }));
        into.Children.Add(Toggle("GeneralStartAtLogin", local.Get(LocalKeys.StartAtLogin, false), on =>
        {
            local.Set(LocalKeys.StartAtLogin, on);
            return Task.CompletedTask;
        }));
        into.Children.Add(Heading("GeneralCrashReports"));
        into.Children.Add(Note(Strings.Get("GeneralCrashNote")));
        into.Children.Add(Toggle("GeneralCrashReports", local.Get(LocalKeys.CrashReports, false), on =>
        {
            local.Set(LocalKeys.CrashReports, on);
            return Task.CompletedTask;
        }));
        return Task.CompletedTask;
    }
}
