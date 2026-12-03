using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Media;

namespace LazyMail;

// WinUI draws a glyph's marks outside the text's own box, so a stack of them on one letter
// would cover the lines around it. A clipped element keeps its ink inside its layout slot.
static class Clipping
{
    public static readonly DependencyProperty ToBoundsProperty =
        DependencyProperty.RegisterAttached("ToBounds", typeof(bool), typeof(Clipping), new PropertyMetadata(false, Changed));

    public static bool GetToBounds(DependencyObject o) => (bool)o.GetValue(ToBoundsProperty);

    public static void SetToBounds(DependencyObject o, bool value) => o.SetValue(ToBoundsProperty, value);

    static void Changed(DependencyObject o, DependencyPropertyChangedEventArgs e)
    {
        if (o is not FrameworkElement element) return;
        element.SizeChanged -= Resize;
        if ((bool)e.NewValue)
        {
            element.SizeChanged += Resize;
            Apply(element);
        }
        else
        {
            element.Clip = null;
        }
    }

    static void Resize(object sender, SizeChangedEventArgs e) => Apply((FrameworkElement)sender);

    static void Apply(FrameworkElement element) =>
        element.Clip = new RectangleGeometry { Rect = new Windows.Foundation.Rect(0, 0, element.ActualWidth, element.ActualHeight) };
}
