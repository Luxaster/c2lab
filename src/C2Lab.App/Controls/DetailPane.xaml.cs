using c2Lab.App.ViewModels;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace c2Lab.App.Controls;

/// <summary>右侧详情面板：只负责展示与转发按钮事件。</summary>
public sealed partial class DetailPane : UserControl
{
    public static readonly DependencyProperty TileProperty = DependencyProperty.Register(
        nameof(Tile),
        typeof(TileViewModel),
        typeof(DetailPane),
        new PropertyMetadata(null, OnTileChanged));

    public static readonly DependencyProperty OfficialContentProperty = DependencyProperty.Register(
        nameof(OfficialContent),
        typeof(ContentViewModel),
        typeof(DetailPane),
        new PropertyMetadata(null));

    public DetailPane()
    {
        InitializeComponent();
    }

    public ContentViewModel? OfficialContent
    {
        get => (ContentViewModel?)GetValue(OfficialContentProperty);
        set => SetValue(OfficialContentProperty, value);
    }

    public TileViewModel? Tile
    {
        get => (TileViewModel?)GetValue(TileProperty);
        set => SetValue(TileProperty, value);
    }

    public event EventHandler<TileViewModel>? PrimaryRequested;

    public event EventHandler<TileViewModel>? RevealRequested;

    /// <summary>下载中的「取消下载」按钮。</summary>
    public event EventHandler<TileViewModel>? CancelRequested;

    public event EventHandler<TileViewModel>? PickPathRequested;

    /// <summary>三横线菜单里的「卸载游戏」。</summary>
    public event EventHandler<TileViewModel>? UninstallRequested;

    private static void OnTileChanged(DependencyObject sender, DependencyPropertyChangedEventArgs args)
    {
        var pane = (DetailPane)sender;
        if (args.OldValue is TileViewModel oldTile)
        {
            oldTile.PropertyChanged -= pane.OnTilePropertyChanged;
        }
        if (args.NewValue is TileViewModel newTile)
        {
            newTile.PropertyChanged += pane.OnTilePropertyChanged;
        }

        var hasTile = args.NewValue is TileViewModel;
        pane.EmptyState.Visibility = hasTile ? Visibility.Collapsed : Visibility.Visible;
        pane.ContentRoot.Visibility = hasTile ? Visibility.Visible : Visibility.Collapsed;
    }

    private void OnTilePropertyChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        // 目前所有外观都由 x:Bind 直接跟随，这里留作后续需要代码干预的入口
        _ = e;
    }

    private void OnPrimary(object sender, RoutedEventArgs e) => Raise(PrimaryRequested);

    private void OnCancelDownload(object sender, RoutedEventArgs e) => Raise(CancelRequested);

    private void OnReveal(object sender, RoutedEventArgs e) => Raise(RevealRequested);

    private void OnPickPath(object sender, RoutedEventArgs e) => Raise(PickPathRequested);

    private void OnRevealFromMenu(object sender, RoutedEventArgs e) => Raise(RevealRequested);

    private void OnPickPathFromMenu(object sender, RoutedEventArgs e) => Raise(PickPathRequested);

    private void OnUninstallGame(object sender, RoutedEventArgs e) => Raise(UninstallRequested);

    private void Raise(EventHandler<TileViewModel>? handler)
    {
        if (Tile is { } tile)
        {
            handler?.Invoke(this, tile);
        }
    }
}
