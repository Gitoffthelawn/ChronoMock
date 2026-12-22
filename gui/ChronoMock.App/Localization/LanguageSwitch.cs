using System.IO; // The WPF SDK trims System.IO from implicit usings (Path collides with Shapes.Path).
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Documents;
using System.Windows.Media;
using ChronoMock.App.Controls;

namespace ChronoMock.App.Localization;

/// <summary>
/// Changes the language of windows that are already open, without building them again: what the user typed,
/// opened, chose and scrolled to stays as it was.
/// </summary>
/// <remarks>
/// Text reaches the screen by three roads, and each needs its own word that the language changed:
/// <list type="number">
/// <item>a <c>DynamicResource</c> of a translation key follows the dictionary by itself,</item>
/// <item>text a view model composed and kept - a scenario's name, the calculator's answer - is composed again
/// by that view model (<c>Reword</c>),</item>
/// <item>a binding that turns a key into text while it is read (<see cref="TranslationKeyConverter"/> and the
/// others), or reads a property that does, is read again here. Nothing it depends on changed as far as WPF
/// can see, so WPF would leave the old words standing.</item>
/// </list>
/// The proof that no road was missed is a test that puts a switched window beside one that opened in the
/// language, over every state of the panel (<c>LanguageSwitchTests</c>).
/// </remarks>
internal static class LanguageSwitch
{
    /// <summary>
    /// Speak <paramref name="culture"/> in every open window. Null when it does, or why it cannot - the
    /// windows then stay in the language they had, whole, because the strings are read before anything is
    /// replaced.
    /// </summary>
    /// <param name="app">The application whose resources and windows change.</param>
    /// <param name="culture">The language, one of <see cref="LocalizationService.AvailableCultures"/>.</param>
    /// <param name="reword">Has the view models compose the text they keep again.</param>
    internal static string? To(Application app, string culture, Action reword)
    {
        ArgumentNullException.ThrowIfNull(app);
        ArgumentNullException.ThrowIfNull(reword);
        try
        {
            LocalizationService.Apply(app, culture);
        }
        catch (Exception e) when (e is InvalidOperationException or IOException or UnauthorizedAccessException)
        {
            return e.Message;
        }

        reword();
        foreach (Window window in app.Windows)
        {
            Refresh(window);
        }

        return null;
    }

    /// <summary>The properties a view shows text or a list of texts through by a binding. A property missing
    /// here keeps its old words, which is what the test beside a freshly opened window is for.</summary>
    private static readonly DependencyProperty[] Shown =
    [
        TextBlock.TextProperty,
        Run.TextProperty,
        ContentControl.ContentProperty,
        HeaderedContentControl.HeaderProperty,
        ItemsControl.ItemsSourceProperty,
        FrameworkElement.ToolTipProperty,
        AutomationProperties.NameProperty,
        AutomationProperties.HelpTextProperty,
        CopyButton.AccessibleLabelProperty,
    ];

    /// <summary>Read every text binding under <paramref name="root"/> again. None of them writes back to its
    /// source, so nothing the user is in the middle of typing is lost.</summary>
    internal static void Refresh(DependencyObject root)
    {
        var seen = new HashSet<DependencyObject>(ReferenceEqualityComparer.Instance);
        var waiting = new Stack<DependencyObject>();
        waiting.Push(root);
        while (waiting.TryPop(out var element))
        {
            if (!seen.Add(element))
            {
                continue;
            }

            foreach (var property in Shown)
            {
                System.Windows.Data.BindingOperations.GetBindingExpressionBase(element, property)?.UpdateTarget();
            }

            foreach (var child in ChildrenOf(element))
            {
                waiting.Push(child);
            }
        }
    }

    /// <summary>Both trees: a run of text is only in the logical one, what a template drew only in the visual
    /// one, and what a drop-down holds hangs under its popup, which is in neither until it is named.</summary>
    private static IEnumerable<DependencyObject> ChildrenOf(DependencyObject element)
    {
        if (element is Visual or System.Windows.Media.Media3D.Visual3D)
        {
            for (var i = 0; i < VisualTreeHelper.GetChildrenCount(element); i++)
            {
                yield return VisualTreeHelper.GetChild(element, i);
            }
        }

        foreach (var child in LogicalTreeHelper.GetChildren(element).OfType<DependencyObject>())
        {
            yield return child;
        }

        if (element is Popup { Child: { } inside })
        {
            yield return inside;
        }
    }
}
