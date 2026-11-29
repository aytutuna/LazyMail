using uniffi.lazymail_core;

namespace LazyMail;

// The core calls from its own thread; the screens want the event on theirs.
sealed class EventRelay(Action<Action> post, Action<CoreEvent> deliver) : EventListener
{
    public void OnEvent(CoreEvent @event) => post(() => deliver(@event));
}
