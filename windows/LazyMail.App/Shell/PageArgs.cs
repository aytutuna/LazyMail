namespace LazyMail;

// What a page gets from the window that shows it.
sealed record PageArgs(CoreHost Host, LocalSettings Settings, MainWindow Window);
