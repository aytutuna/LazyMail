namespace LazyMail;

static class TrashReport
{
    // What the status line says once Empty Trash is over: folders left alone because they grew and
    // accounts whose Trash could not be emptied are both named, so neither hides the other.
    public static string Status(IReadOnlyCollection<string> left, IReadOnlyCollection<string> failed)
    {
        var parts = new List<string>();
        if (left.Count > 0) parts.Add(string.Format(Strings.Get("StatusTrashLeft"), string.Join(", ", left)));
        if (failed.Count > 0) parts.Add(string.Format(Strings.Get("StatusTrashNotEmptied"), string.Join(", ", failed)));
        return parts.Count == 0 ? Strings.Get("StatusTrashEmptied") : string.Join(" ", parts);
    }
}
