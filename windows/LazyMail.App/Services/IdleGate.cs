namespace LazyMail;

// Tells a section when nothing is open and nothing is running, so what it skipped behind a dialog can come up.
// A dialog closing in the middle of an action that may open another one does not count.
sealed class IdleGate(Action idle)
{
    int dialogs;
    int running;
    bool owed;

    public bool DialogOpen => dialogs > 0;

    public void DialogOpened() => dialogs++;

    public void DialogClosed()
    {
        dialogs--;
        if (dialogs > 0) return;
        if (running > 0) owed = true;
        else Fire();
    }

    public void ActionStarted() => running++;

    public void ActionEnded()
    {
        running--;
        if (running == 0 && dialogs == 0 && owed) Fire();
    }

    void Fire()
    {
        owed = false;
        idle();
    }
}
