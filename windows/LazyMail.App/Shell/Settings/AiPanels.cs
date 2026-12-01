using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Windows.Storage.Pickers;
using uniffi.lazymail_core;

namespace LazyMail;

// The parts of the AI settings that the AI and Privacy sections both show.
abstract class AiPanels(SettingsContext ctx, string titleKey) : SettingsSection(ctx, titleKey)
{
    const int LogRows = 50;

    // Which accounts' mail the hosted and cloud engines may read. Nothing is allowed until the person says so.
    protected async Task<UIElement> CloudRules()
    {
        var panel = new StackPanel { Spacing = 8 };
        panel.Children.Add(Note(Strings.Get("CloudRulesBody")));
        foreach (var account in await Host.Read(c => c.Accounts()))
        {
            var allowed = await Host.Read(c => c.AiAccountAllowsCloud(account.Id)) ?? false;
            var toggle = Toggle("CloudRulesAccount", allowed, on => Host.Read(c => c.AiSetAccountAllowsCloud(account.Id, on)));
            var name = string.Format(Strings.Get("CloudRulesAccountNamed"), account.Address);
            toggle.Header = name;
            AutomationProperties.SetName(toggle, name);
            panel.Children.Add(toggle);
        }
        var local = await Host.Read(c => c.AiLocalItemsToCloud()) ?? false;
        panel.Children.Add(Toggle("CloudRulesLocalItems", local, on => Host.Read(c => c.AiSetLocalItemsToCloud(on))));
        return panel;
    }

    protected async Task<UIElement> AiLog()
    {
        var panel = new StackPanel { Spacing = 4 };
        var rows = await Host.Read(c => c.AiLog(0, LogRows));
        if (rows.Length == 0) panel.Children.Add(Note(Strings.Get("AiLogEmpty")));
        foreach (var row in rows)
        {
            var when = DateTimeOffset.FromUnixTimeSeconds(row.Time).LocalDateTime.ToString("g");
            var cost = row.CostUsd is { } usd ? $" ${usd:F4}" : "";
            panel.Children.Add(Line($"{when}  {row.Task}  {row.Engine}  {row.Items}{cost}  {row.Outcome}"));
        }
        panel.Children.Add(Row(
            Act("AiLogExport", ExportLog, rows.Length > 0),
            Act("AiLogClear", ClearLog, rows.Length > 0)));
        return panel;
    }

    async Task ExportLog()
    {
        var text = await Host.Read(c => c.AiExportLog());
        var picker = new FileSavePicker { SuggestedFileName = "alazy-ai-log", SuggestedStartLocation = PickerLocationId.DocumentsLibrary };
        picker.FileTypeChoices.Add("JSON", [".json"]);
        WinRT.Interop.InitializeWithWindow.Initialize(picker, WinRT.Interop.WindowNative.GetWindowHandle(Ctx.Window));
        var file = await picker.PickSaveFileAsync();
        if (file is not null) await File.WriteAllTextAsync(file.Path, text);
    }

    async Task ClearLog()
    {
        if (!await Ask("AiLogClear", Strings.Get("AiLogClearAsk"), "AiLogClear")) return;
        await Host.Read(c => c.AiClearLog());
        await Rebuild();
    }
}
