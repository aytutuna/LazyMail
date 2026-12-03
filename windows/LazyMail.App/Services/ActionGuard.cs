namespace LazyMail;

// Runs one action of the person's through the idle gate; a refused call is shown, not thrown.
sealed class ActionGuard(IdleGate gate, Action clearError, Action<Exception> showError)
{
    public async Task Run(Func<Task> action, bool keepError = false)
    {
        if (!keepError) clearError();
        gate.ActionStarted();
        try
        {
            await action();
        }
        catch (Exception e)
        {
            showError(e);
        }
        finally
        {
            gate.ActionEnded();
        }
    }
}
