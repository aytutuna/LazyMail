using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using uniffi.lazymail_core;

namespace LazyMail;

// The controls of the rule dialog. Read copies what the person typed into the draft.
sealed class RuleForm
{
    readonly RuleDraft draft;
    readonly TextBox name, from, to, subject, words, labelName, folder, forwardTo;
    readonly ComboBox attachment, account;
    readonly CheckBox label, move, flag, markRead, notify, forward;

    public StackPanel Panel { get; } = new() { Spacing = 8, MinWidth = 420 };

    readonly InfoBar error = new() { Severity = InfoBarSeverity.Error, IsClosable = false };

    public RuleForm(RuleDraft draft, IEnumerable<AccountInfo> accounts)
    {
        this.draft = draft;
        name = Box("RuleName", draft.Name);
        from = Box("RuleFrom", draft.From);
        to = Box("RuleTo", draft.To);
        subject = Box("RuleSubject", draft.Subject);
        words = Box("RuleWords", draft.Words);
        attachment = new ComboBox { Header = Strings.Get("RuleAttachment"), HorizontalAlignment = HorizontalAlignment.Stretch };
        foreach (var choice in new[] { "RuleAttachmentAny", "RuleAttachmentWith", "RuleAttachmentWithout" })
            attachment.Items.Add(Strings.Get(choice));
        attachment.SelectedIndex = (int)draft.Attachment;
        Identify(attachment, "RuleAttachment");
        account = new ComboBox { Header = Strings.Get("RuleAccount"), HorizontalAlignment = HorizontalAlignment.Stretch };
        account.Items.Add(new ComboBoxItem { Content = Strings.Get("RuleAccountAll"), Tag = "" });
        var addresses = accounts.Select(a => a.Address).ToList();
        var selected = RuleDraft.AccountChoices(addresses, draft.Account);
        foreach (var address in addresses) account.Items.Add(new ComboBoxItem { Content = address, Tag = address });
        account.SelectedIndex = selected;
        Identify(account, "RuleAccount");
        label = Check("RuleDoLabel", draft.Label);
        labelName = Box("RuleLabelName", draft.LabelName);
        move = Check("RuleDoMove", draft.Move);
        folder = Box("RuleFolder", draft.Folder);
        flag = Check("RuleDoFlag", draft.Flag);
        markRead = Check("RuleDoMarkRead", draft.MarkRead);
        notify = Check("RuleDoNotify", draft.Notify);
        forward = Check("RuleDoForward", draft.Forward);
        forwardTo = Box("RuleForwardTo", draft.ForwardTo);

        Panel.Children.Add(name);
        Panel.Children.Add(Section("RuleWhenHeading"));
        foreach (var element in new UIElement[] { from, to, subject, words, attachment, account })
            Panel.Children.Add(element);
        Panel.Children.Add(Section("RuleThenHeading"));
        foreach (var element in new UIElement[] { label, labelName, move, folder, flag, markRead, notify, forward, forwardTo, error })
            Panel.Children.Add(element);
    }

    public void Fail(string message)
    {
        error.Message = message;
        error.IsOpen = true;
    }

    static void Identify(FrameworkElement element, string id)
    {
        AutomationProperties.SetAutomationId(element, id);
        AutomationProperties.SetName(element, Strings.Get(id));
    }

    static TextBox Box(string id, string value)
    {
        var box = new TextBox { Text = value, Header = Strings.Get(id) };
        Identify(box, id);
        return box;
    }

    static CheckBox Check(string id, bool value)
    {
        var box = new CheckBox { Content = Strings.Get(id), IsChecked = value };
        AutomationProperties.SetAutomationId(box, id);
        return box;
    }

    static TextBlock Section(string key) => new()
    {
        Text = Strings.Get(key),
        Margin = new Thickness(0, 6, 0, 0),
        Style = (Style)Application.Current.Resources["AlazyHeading"],
    };

    public void Read()
    {
        draft.Name = name.Text;
        draft.From = from.Text;
        draft.To = to.Text;
        draft.Subject = subject.Text;
        draft.Words = words.Text;
        draft.Attachment = (AttachmentChoice)Math.Max(0, attachment.SelectedIndex);
        draft.Account = account.SelectedItem is ComboBoxItem { Tag: string address and not "" } ? address : null;
        draft.Label = label.IsChecked == true;
        draft.LabelName = labelName.Text;
        draft.Move = move.IsChecked == true;
        draft.Folder = folder.Text;
        draft.Flag = flag.IsChecked == true;
        draft.MarkRead = markRead.IsChecked == true;
        draft.Notify = notify.IsChecked == true;
        draft.Forward = forward.IsChecked == true;
        draft.ForwardTo = forwardTo.Text;
    }
}
