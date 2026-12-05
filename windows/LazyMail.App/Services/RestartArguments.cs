namespace LazyMail;

// A restarted copy is given the old process id and waits for that process to exit before it
// registers as the running instance, so the restart does not depend on how long closing takes.
static class RestartArguments
{
    public const string After = "--after";

    // The command line for the new copy: the old one without its own --after and --tray.
    public static List<string> ForNewCopy(IEnumerable<string> commandLine, int pid)
    {
        var args = new List<string>();
        var skip = false;
        foreach (var arg in commandLine)
        {
            if (skip) { skip = false; continue; }
            if (arg == After) { skip = true; continue; }
            if (arg != StartAtLogin.TrayArgument) args.Add(arg);
        }
        args.Add(After);
        args.Add(pid.ToString());
        return args;
    }

    public static int? PidToWaitFor(IEnumerable<string> commandLine)
    {
        var args = commandLine.ToList();
        var i = args.IndexOf(After);
        return i >= 0 && i + 1 < args.Count && int.TryParse(args[i + 1], out var pid) && pid > 0 ? pid : null;
    }
}
