using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;

namespace LazyMail;

// WinUI draws a glyph's marks outside the text's own box, so a stack of them on one letter
// would cover the lines around it. The text inside keeps its ink in its layout slot.
sealed class ClipGrid : Grid
{
    public ClipGrid()
    {
        SizeChanged += (_, e) =>
            Clip = new RectangleGeometry { Rect = new Windows.Foundation.Rect(0, 0, e.NewSize.Width, e.NewSize.Height) };
    }
}
