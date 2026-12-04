using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using uniffi.lazymail_core;
using Windows.Storage.Pickers;

namespace LazyMail;

static class AttachmentSaver
{
    // Saves one attachment where the person says, and reports what happened in a sentence.
    // Files that run get a warning first, and nothing here ever opens a saved file.
    public static async Task<string> Save(Window owner, XamlRoot root, CoreHost host, string accountId, long messageId, AttachmentInfo attachment)
    {
        var name = AttachmentFile.CleanName(attachment.Filename);
        try
        {
            if (AttachmentFile.Warns(name) && !await Confirm(root, name)) return "";

            // Fetched before the picker, so a failure leaves alone the file the person would have replaced.
            var data = await host.Read(c => c.Attachment(accountId, messageId, attachment.Id));

            var picker = new FileSavePicker { SuggestedFileName = AttachmentFile.SuggestedName(name) };
            WinRT.Interop.InitializeWithWindow.Initialize(picker, WinRT.Interop.WindowNative.GetWindowHandle(owner));
            var (label, extension) = AttachmentFile.SaveType(name, Strings.Get("AttachmentAnyFile"));
            picker.FileTypeChoices.Add(label, [extension]);
            if (await picker.PickSaveFileAsync() is not { } file) return "";

            // The picker has already made the file; one it made empty is not the person's to keep if the write fails.
            var made = new FileInfo(file.Path).Length == 0;
            try
            {
                await Task.Run(() => AttachmentFile.Save(file.Path, data));
            }
            catch
            {
                if (made) File.Delete(file.Path);
                throw;
            }
            return string.Format(Strings.Get("AttachmentSaved"), file.Name);
        }
        catch (Exception)
        {
            return string.Format(Strings.Get("AttachmentFailed"), name);
        }
    }

    static async Task<bool> Confirm(XamlRoot root, string name)
    {
        var dialog = new ContentDialog
        {
            XamlRoot = root,
            Title = Strings.Get("AttachmentWarnTitle"),
            Content = new TextBlock { Text = string.Format(Strings.Get("AttachmentWarnBody"), name), TextWrapping = TextWrapping.Wrap },
            PrimaryButtonText = Strings.Get("AttachmentWarnSave"),
            CloseButtonText = Strings.Get("LinkPromptCancel"),
            DefaultButton = ContentDialogButton.Close,
        };
        return await dialog.ShowAsync() == ContentDialogResult.Primary;
    }
}
