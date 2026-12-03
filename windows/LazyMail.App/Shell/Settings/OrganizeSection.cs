using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace LazyMail;

sealed class OrganizeSection(SettingsContext ctx) : SettingsSection(ctx, "SettingsOrganize")
{
    protected override Task Fill(StackPanel into)
    {
        into.Children.Add(Note(Strings.Get("OrganizeBody")));
        into.Children.Add(Act("OrganizeOpen", () =>
        {
            Ctx.OpenOrganize();
            return Task.CompletedTask;
        }, primary: true));
        return Task.CompletedTask;
    }
}
