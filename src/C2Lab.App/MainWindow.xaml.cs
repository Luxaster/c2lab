using c2Lab.App.Dialogs;
using c2Lab.App.Models;
using c2Lab.App.Services;
using c2Lab.App.ViewModels;
using c2Lab.Diagnostics;
using Microsoft.UI.Composition;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Data;
using Microsoft.UI.Xaml.Hosting;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Animation;
using Microsoft.UI.Xaml.Media.Imaging;
using System.Numerics;
using Windows.Foundation;
using Windows.Graphics;
using Windows.Storage.Pickers;
using WinRT.Interop;

namespace c2Lab.App;

public sealed partial class MainWindow : Window
{
    public MainWindow()
    {
        InitializeComponent();
        Title = "c2Lab";
        ExtendsContentIntoTitleBar = true;
        SetTitleBar(AppTitleBar);
        TryApplyBackdrop();
        TrySetIcon();
        RootGrid.Loaded += OnRootLoaded;
        ViewModel.PropertyChanged += OnViewModelPropertyChanged;
        // 游戏列表是异步填进来的：一到就重铺，否则面板会一直空着
        ViewModel.Groups.CollectionChanged += (_, _) => BuildGameCanvas();
    }

    public MainViewModel ViewModel { get; } = new();

    /// <summary>图标框与格线之间的微缝：一格 86 时视觉 80，两个相邻图标之间缝 6。</summary>
    private const double TileMargin = 3;

    private void OnViewModelPropertyChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(MainViewModel.CurrentBanner))
        {
            // 信息栏轮播：横向平移滑进来
            AnimateBannerSlide();
        }
        if (e.PropertyName is nameof(MainViewModel.SelectedTile))
        {
            // 切换游戏：大图与信息栏淡入
            AnimateGameSwitch();
        }
        if (e.PropertyName is nameof(MainViewModel.HeroName) or nameof(MainViewModel.HeroRegion))
        {
            TitleGame.Text = string.IsNullOrEmpty(ViewModel.HeroName)
                ? string.Empty
                : $"{ViewModel.HeroName}（{ViewModel.HeroRegion}）";
        }
    }

    /// <summary>信息栏头部那个按钮：在国服 / 国际服之间切换当前游戏。</summary>
    private void OnRegionSwitchClick(object sender, RoutedEventArgs e) => ViewModel.ToggleRegion();

    /// <summary>信息栏底部的设置按钮。</summary>
    private void OnSettingsRequested(object? sender, EventArgs e) => _ = ShowSettingsAsync();

    /// <summary>
    /// 图标区按用户手绘的形状摆：小图标从左列往下一列列排（3 个竖排的高度正好等于一块大图标），
    /// 拖动可以换位置，但必须至少有一边挨着另一块图标才吸附得上去。活动框叠在大图右上角。
    /// </summary>
    private void BuildGameCanvas()
    {
        if (_cellSize < 40 || _canvasColumns < 6)
        {
            // 还没量过尺寸：等 SizeChanged 再铺
            return;
        }

        // 重铺过程中大图会重新收紧、活动框会跟着挪：这时不要再回头触发一次重铺
        var nested = _buildingCanvas;
        _buildingCanvas = true;
        if (!nested)
        {
            _relayoutBudget = 2;
        }

        try
        {
            GameCanvas.Children.Clear();
            // 旧的活动框已经离开视觉树：置空，免得重铺途中被当成有效对象去挪
            _activityBox = null;
            _activityFrame = null;

            // 先把大图建出来：图标带的左缘、活动框的右边线都要贴住大图，得先知道大图收成多宽
            HeroHost.Content = CreateHeroStage();
            _bandLeft = ComputeBandLeft();
            _bandColumns = ComputeBandColumns(_bandLeft);

            // 轮播图已经挪到信息栏里，画布上不再给活动框留位置
            var groups = ViewModel.Groups.ToList();
            AssignSlots(groups);

            var height = 0.0;
            foreach (var group in groups)
            {
                var tile = CreateGameTile(group);
                var width = group.TileColumnSpan * _cellSize - TileMargin * 2;
                var tileHeight = group.TileRowSpan * _cellSize - TileMargin * 2;
                tile.Width = width;
                tile.Height = tileHeight;
                Canvas.SetLeft(tile, _bandLeft + group.SlotColumn * _cellSize + TileMargin);
                Canvas.SetTop(tile, group.SlotRow * _cellSize + TileMargin);
                GameCanvas.Children.Add(tile);
                AttachDrag(tile, group);
                height = Math.Max(height, (group.SlotRow + group.TileRowSpan) * _cellSize);
            }

            GameCanvas.Height = height;
            _dropHandled = false;
        }
        finally
        {
            _buildingCanvas = false;
        }
    }

    /// <summary>
    /// 定每块图标落在哪一格：拖过的按记下的位置放（重叠就作废），
    /// 其余的按默认排布——从左到右横着排，一行排满再换下一行。
    /// </summary>
    private void AssignSlots(List<GameGroupViewModel> groups)
    {
        var taken = new List<GameGroupViewModel>();
        foreach (var group in groups)
        {
            if (ViewModel.SavedSlot(group.Game) is not { } slot)
            {
                continue;
            }
            if (FitsIn(taken, group, slot.Column, slot.Row))
            {
                group.SlotColumn = slot.Column;
                group.SlotRow = slot.Row;
                taken.Add(group);
            }
        }

        var next = 0;
        var columns = Math.Max(1, _bandColumns);
        foreach (var group in groups.Where(group => !taken.Contains(group)))
        {
            for (var attempt = 0; attempt < 120; attempt++)
            {
                // 行优先：先把一行从左往右摆满，再往下走
                var row = next / columns;
                var column = next % columns;
                next++;
                if (FitsIn(taken, group, column, row))
                {
                    group.SlotColumn = column;
                    group.SlotRow = row;
                    break;
                }
            }
            taken.Add(group);
        }
    }

    /// <summary>这块图标能不能放在这一格：不出右边界、不和已摆的框重叠、也不压住右边的活动框。</summary>
    private bool FitsIn(List<GameGroupViewModel> taken, GameGroupViewModel moving, int column, int row)
    {
        if (column < 0 || row < 0 || column + moving.TileColumnSpan > _bandColumns)
        {
            return false;
        }
        if (HitsActivityBox(moving, column, row))
        {
            return false;
        }
        return !taken.Any(other => Overlaps(moving, column, row, other));
    }

    private bool HitsActivityBox(GameGroupViewModel moving, int column, int row)
    {
        if (_activityBox is null || _cellSize <= 0)
        {
            return false;
        }

        var activityLeft = Canvas.GetLeft(_activityBox);
        if (double.IsNaN(activityLeft))
        {
            return false;
        }

        // 活动框的左边界落在第几列（相对图标带起点）；跨过它的图标在它占的行里放不下
        var activityColumn = (int)Math.Floor((activityLeft - _bandLeft) / _cellSize);
        var activityRowSpan = Math.Max(1, (int)Math.Ceiling(_activityBox.Height / _cellSize));
        return column + moving.TileColumnSpan > activityColumn && row < activityRowSpan;
    }

    private static bool Overlaps(GameGroupViewModel moving, int column, int row, GameGroupViewModel other) =>
        column < other.SlotColumn + other.TileColumnSpan
        && other.SlotColumn < column + moving.TileColumnSpan
        && row < other.SlotRow + other.TileRowSpan
        && other.SlotRow < row + moving.TileRowSpan;

    /// <summary>拖动落点是否成立：不压住别的图标、不压住活动框，并且至少有一边紧挨着另一块图标。</summary>
    private bool CanDrop(GameGroupViewModel moving, int column, int row)
    {
        if (HitsActivityBox(moving, column, row))
        {
            return false;
        }
        var others = ViewModel.Groups.Where(group => group != moving).ToList();
        if (others.Any(other => Overlaps(moving, column, row, other)))
        {
            return false;
        }
        return others.Any(other => Touches(moving, column, row, other));
    }

    private static bool Touches(GameGroupViewModel moving, int column, int row, GameGroupViewModel other)
    {
        var left = column;
        var right = column + moving.TileColumnSpan;
        var top = row;
        var bottom = row + moving.TileRowSpan;
        var otherLeft = other.SlotColumn;
        var otherRight = other.SlotColumn + other.TileColumnSpan;
        var otherTop = other.SlotRow;
        var otherBottom = other.SlotRow + other.TileRowSpan;

        var verticalOverlap = top < otherBottom && otherTop < bottom;
        var horizontalOverlap = left < otherRight && otherLeft < right;
        var sideBySide = right == otherLeft || otherRight == left;
        var stacked = bottom == otherTop || otherBottom == top;
        return (sideBySide && verticalOverlap) || (stacked && horizontalOverlap);
    }

    /// <summary>按住图标拖动：跟手移动，松手时按落点吸附，吸不上就弹回原位。</summary>
    private void AttachDrag(FrameworkElement tile, GameGroupViewModel group)
    {
        var start = new Point();
        var originLeft = 0.0;
        var originTop = 0.0;
        var dragging = false;
        var captured = false;

        tile.AddHandler(
            UIElement.PointerPressedEvent,
            new PointerEventHandler((_, e) =>
            {
                if (!e.GetCurrentPoint(tile).Properties.IsLeftButtonPressed)
                {
                    return;
                }
                start = e.GetCurrentPoint(GameCanvas).Position;
                originLeft = Canvas.GetLeft(tile);
                originTop = Canvas.GetTop(tile);
                dragging = false;
                captured = tile.CapturePointer(e.Pointer);
                // 不设 Handled：单击仍然要能切游戏
            }),
            true);

        tile.AddHandler(
            UIElement.PointerMovedEvent,
            new PointerEventHandler((_, e) =>
            {
                if (!captured)
                {
                    return;
                }
                var position = e.GetCurrentPoint(GameCanvas).Position;
                var dx = position.X - start.X;
                var dy = position.Y - start.Y;
                if (!dragging && (Math.Abs(dx) > 4 || Math.Abs(dy) > 4))
                {
                    dragging = true;
                    tile.Opacity = 0.7;
                }
                if (!dragging)
                {
                    return;
                }
                Canvas.SetLeft(tile, originLeft + dx);
                Canvas.SetTop(tile, originTop + dy);
            }),
            true);

        tile.AddHandler(
            UIElement.PointerReleasedEvent,
            new PointerEventHandler((_, e) =>
            {
                if (!captured)
                {
                    return;
                }
                captured = false;
                tile.ReleasePointerCapture(e.Pointer);
                tile.Opacity = 1;
                if (!dragging)
                {
                    return;
                }
                dragging = false;
                _dropHandled = true;

                var column = (int)Math.Round((Canvas.GetLeft(tile) - _bandLeft - TileMargin) / _cellSize);
                var row = (int)Math.Round((Canvas.GetTop(tile) - TileMargin) / _cellSize);
                column = Math.Clamp(column, 0, Math.Max(0, _bandColumns - group.TileColumnSpan));
                row = Math.Max(0, row);

                if (CanDrop(group, column, row))
                {
                    group.SlotColumn = column;
                    group.SlotRow = row;
                    ViewModel.RememberSlot(group.Game, column, row);
                }
                BuildGameCanvas();
            }),
            true);
    }

    /// <summary>刚拖完那一下不要当成「点一下切游戏」。</summary>
    private bool _dropHandled;

    /// <summary>正在整块重铺图标区：这期间活动框跟着大图移动，不再触发重铺，避免递归。</summary>
    private bool _buildingCanvas;

    /// <summary>大图变尺寸后最多再主动重铺几次：防止活动框和图标在极端窗口比例下来回互相挤。</summary>
    private int _relayoutBudget = 2;

    /// <summary>图标带的起点（画布坐标）：大图收紧居中后，带子左缘要跟大图左缘对齐。</summary>
    private double _bandLeft;

    /// <summary>图标带右移之后实际还放得下的列数：比整栏少一列左右，格子大小不变。</summary>
    private int _bandColumns;

    /// <summary>活动框的高度占几格：等于一块大图标的边长（2 格）。</summary>
    private const int ActivityRows = 2;

    /// <summary>
    /// 活动框的宽高比（宽 / 高）**固定为 16:9**。
    /// 以前会按当前这张图的真实比例修正，结果换游戏/换图时框的宽度跟着变，
    /// 图标被挤得移动、甚至被框盖住；现在框的大小只跟格子边长走。
    /// </summary>
    private const double BannerAspect = 16.0 / 9.0;

    /// <summary>格子的列数：面板宽 1032 左右时是 12 列，窄窗口往下减，最少 6 列。</summary>
    private int _canvasColumns;

    /// <summary>当前格边长：面板宽度按列数均分，一块大图标（2 格）正好等于 3 个并排的小图标。</summary>
    private double _cellSize = GameGroupViewModel.CellSize;

    private void OnCanvasHostSizeChanged(object sender, SizeChangedEventArgs e)
    {        var width = e.NewSize.Width;
        if (width < 400)
        {
            return;
        }
        var columns = Math.Clamp((int)(width / GameGroupViewModel.CellSize), 6, 16);
        var cell = Math.Floor(width / columns);
        if (columns == _canvasColumns && Math.Abs(cell - _cellSize) < 0.5)
        {
            return;
        }
        _canvasColumns = columns;
        _cellSize = cell;
        BuildGameCanvas();
    }

    /// <summary>可用区域一变，大图框跟着重新收紧（保持原比例）。</summary>
    private void OnHeroHostSizeChanged(object sender, SizeChangedEventArgs e)
    {
        // 每次拉伸重新给一点重铺余量：活动框要跟着大图重新贴边
        _relayoutBudget = 2;
        ApplyHeroSize();
    }

    /// <summary>一块游戏框：官方方图标居中，点它切游戏，右键改大 / 中 / 小，按住可以拖动换位。</summary>
    private Button CreateGameTile(GameGroupViewModel group)
    {
        var card = (Brush)Application.Current.Resources["CardBackgroundFillColorDefaultBrush"];
        var stroke = (Brush)Application.Current.Resources["CardStrokeColorDefaultBrush"];

        var tile = new Button
        {
            Padding = new Thickness(0),
            CornerRadius = new CornerRadius(0),
            BorderThickness = new Thickness(1),
            BorderBrush = stroke,
            Background = card,
            HorizontalContentAlignment = HorizontalAlignment.Stretch,
            VerticalContentAlignment = VerticalAlignment.Stretch,
            HorizontalAlignment = HorizontalAlignment.Left,
            VerticalAlignment = VerticalAlignment.Top,
        };

        var content = new Grid();

        // 官方图标还没下到时框里留空（不显示彩色兜底块），图一到就补上
        var span = Math.Min(group.TileColumnSpan, group.TileRowSpan);
        var iconEdge = span * _cellSize - TileMargin * 2 - 8;
        var icon = new Image
        {
            Stretch = Stretch.Uniform,
            Width = iconEdge,
            Height = iconEdge,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center,
        };
        icon.SetBinding(Image.SourceProperty, OneWay("Icon", group));
        icon.SetBinding(UIElement.VisibilityProperty, OneWay("IconVisibility", group));
        content.Children.Add(icon);

        // 没有官方图标的条目（外部厂商，素材还没接上）用文字标题占位，不让磁贴整个消失
        var title = new TextBlock
        {
            FontSize = 12,
            FontWeight = Microsoft.UI.Text.FontWeights.SemiBold,
            TextWrapping = TextWrapping.Wrap,
            TextAlignment = TextAlignment.Center,
            MaxLines = 3,
            TextTrimming = TextTrimming.CharacterEllipsis,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center,
            Margin = new Thickness(6),
            IsHitTestVisible = false,
        };
        title.SetBinding(TextBlock.TextProperty, OneWay("Name", group));
        title.SetBinding(UIElement.VisibilityProperty, OneWay("TextTitleVisibility", group));
        content.Children.Add(title);

        // 选中态：主色描边；左上角再压一小块主色方标，远看也认得出当前是哪款
        var selection = new Border
        {
            BorderBrush = group.AccentBrush,
            BorderThickness = new Thickness(2),
            IsHitTestVisible = false,
        };
        selection.SetBinding(UIElement.VisibilityProperty, OneWay("SelectionVisibility", group));
        content.Children.Add(selection);

        var badge = new TextBlock
        {
            FontSize = 11,
            FontWeight = Microsoft.UI.Text.FontWeights.SemiBold,
            Foreground = new SolidColorBrush(Microsoft.UI.Colors.White),
            HorizontalAlignment = HorizontalAlignment.Right,
            VerticalAlignment = VerticalAlignment.Bottom,
            Margin = new Thickness(0, 0, 8, 6),
        };
        badge.SetBinding(TextBlock.TextProperty, OneWay("BadgeText", group));
        badge.SetBinding(UIElement.VisibilityProperty, OneWay("BadgeVisibility", group));
        content.Children.Add(badge);

        // 有新版时只在右上角点一个红方块，不写「更新」两个字
        var updateDot = new Border
        {
            Width = 9,
            Height = 9,
            CornerRadius = new CornerRadius(0),
            Background = new SolidColorBrush(Windows.UI.Color.FromArgb(255, 226, 74, 74)),
            HorizontalAlignment = HorizontalAlignment.Right,
            VerticalAlignment = VerticalAlignment.Top,
            Margin = new Thickness(0, 6, 6, 0),
            IsHitTestVisible = false,
        };
        updateDot.SetBinding(UIElement.VisibilityProperty, OneWay("UpdateDotVisibility", group));
        content.Children.Add(updateDot);

        tile.Content = content;

        // 图标还没到位时整块框都不出现，避免留下一个空白方框；
        // 本来就不走官方同步的条目没有图标可等，用文字标题直接显示
        tile.SetBinding(UIElement.VisibilityProperty, OneWay("TileVisibility", group));

        ToolTipService.SetToolTip(tile, $"{group.Name} · {group.ActiveTile.RegionLabel}（按住可拖动换位）");
        AutomationProperties.SetName(tile, $"{group.Name}（{group.ActiveTile.RegionLabel}）");
        tile.Click += (_, _) =>
        {
            if (_dropHandled)
            {
                // 这次松手是拖动收尾，不当作点击
                _dropHandled = false;
                return;
            }
            ViewModel.SelectGroup(group);
        };

        var flyout = new MenuFlyout();
        foreach (var (size, label) in new[]
        {
            (GameTileSize.Large, "大图标"),
            (GameTileSize.Medium, "中图标"),
            (GameTileSize.Small, "小图标"),
        })
        {
            var option = new MenuFlyoutItem
            {
                Text = label,
                Icon = new FontIcon { Glyph = group.TileSize == size ? "\uE73E" : "\uE739" },
            };
            option.Click += (_, _) =>
            {
                ViewModel.SetTileSize(group, size);
                BuildGameCanvas();
            };
            flyout.Items.Add(option);
        }
        tile.ContextFlyout = flyout;
        return tile;
    }

    /// <summary>
    /// 小图活动框：就是原来的轮播图，常态叠在大图右上角。
    /// 高 = 一块大图标的边长（2 格），宽按活动图比例顺出来，所以图正好铺满框；
    /// 图还没到位时整块藏起来，不留空壳。翻页时横向滑动。
    /// </summary>
    private Grid CreateActivityBox()
    {
        var surface = (Brush)Application.Current.Resources["SolidBackgroundFillColorBaseBrush"];
        var dim = new SolidColorBrush(Windows.UI.Color.FromArgb(96, 0, 0, 0));
        var white = new SolidColorBrush(Microsoft.UI.Colors.White);

        var box = new Grid
        {
            HorizontalAlignment = HorizontalAlignment.Left,
            VerticalAlignment = VerticalAlignment.Top,
        };
        box.SetBinding(UIElement.VisibilityProperty, OneWay("ActivityBoxVisibility", ViewModel));
        _activityBox = box;

        var frame = new Border
        {
            BorderThickness = new Thickness(1),
            BorderBrush = (Brush)Application.Current.Resources["CardStrokeColorDefaultBrush"],
            Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent),
        };
        box.Children.Add(frame);
        _activityFrame = frame;
        UpdateActivityBoxSize();

        var grid = new Grid();

        // 舞台上两张图叠着：旧的往左滑出去，新的从右滑进来；Clip 保证不会滑到框外
        var stage = new Grid
        {
            Clip = new RectangleGeometry(),
            HorizontalAlignment = HorizontalAlignment.Stretch,
            VerticalAlignment = VerticalAlignment.Stretch,
        };
        stage.SizeChanged += (_, e) => stage.Clip.Rect = new Rect(0, 0, e.NewSize.Width, e.NewSize.Height);
        var slideA = SlideImage();
        var slideB = SlideImage();
        stage.Children.Add(slideA);
        stage.Children.Add(slideB);
        _slideA = slideA;
        _slideB = slideB;
        _slideStage = stage;
        _slideBannerIndex = ViewModel.Content.SelectedBannerIndex;
        slideA.Source = ViewModel.CurrentBanner;

        var open = new Button
        {
            Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent),
            BorderThickness = new Thickness(0),
            CornerRadius = new CornerRadius(0),
            Padding = new Thickness(0),
            HorizontalAlignment = HorizontalAlignment.Stretch,
            VerticalAlignment = VerticalAlignment.Stretch,
            HorizontalContentAlignment = HorizontalAlignment.Stretch,
            VerticalContentAlignment = VerticalAlignment.Stretch,
            Content = stage,
        };
        open.SetBinding(UIElement.VisibilityProperty, OneWay("BannerVisibility", ViewModel));
        open.Click += (_, _) => ViewModel.OpenCurrentBanner();
        ToolTipService.SetToolTip(open, "官方活动：点击打开活动页");
        AutomationProperties.SetName(open, "官方活动");
        grid.Children.Add(open);

        var previous = NavButton("\uE76B", dim, white);
        ToolTipService.SetToolTip(previous, "上一张活动图");
        AutomationProperties.SetName(previous, "上一张活动图");
        previous.HorizontalAlignment = HorizontalAlignment.Left;
        previous.Click += (_, _) => ViewModel.Content.StepBanner(-1);
        previous.SetBinding(UIElement.VisibilityProperty, OneWay("BannerNavVisibility", ViewModel));
        grid.Children.Add(previous);

        var next = NavButton("\uE76C", dim, white);
        ToolTipService.SetToolTip(next, "下一张活动图");
        AutomationProperties.SetName(next, "下一张活动图");
        next.HorizontalAlignment = HorizontalAlignment.Right;
        next.Click += (_, _) => ViewModel.Content.StepBanner(1);
        next.SetBinding(UIElement.VisibilityProperty, OneWay("BannerNavVisibility", ViewModel));
        grid.Children.Add(next);

        var index = new Border
        {
            Background = surface,
            Opacity = 0.9,
            Padding = new Thickness(6, 2, 6, 2),
            HorizontalAlignment = HorizontalAlignment.Right,
            VerticalAlignment = VerticalAlignment.Bottom,
            Margin = new Thickness(0, 0, 6, 6),
            Child = new TextBlock
            {
                FontSize = 11,
                Foreground = (Brush)Application.Current.Resources["TextFillColorSecondaryBrush"],
            },
        };
        ((TextBlock)index.Child).SetBinding(TextBlock.TextProperty, OneWay("BannerIndexText", ViewModel));
        index.SetBinding(UIElement.VisibilityProperty, OneWay("BannerNavVisibility", ViewModel));
        grid.Children.Add(index);

        frame.Child = grid;
        return box;
    }

    private Image SlideImage()
    {
        var image = new Image
        {
            Stretch = Stretch.Uniform,
            HorizontalAlignment = HorizontalAlignment.Stretch,
            VerticalAlignment = VerticalAlignment.Stretch,
        };
        image.ImageOpened += OnSlideImageOpened;
        return image;
    }

    /// <summary>
    /// 活动图打开时不再修改框的尺寸：框固定 16:9，图片自己按 Uniform 缩进框里。
    /// 这样切游戏、切轮播都不会让图标带重排。
    /// </summary>
    private void OnSlideImageOpened(object sender, RoutedEventArgs e)
    {
        _ = sender;
        _ = e;
    }

    /// <summary>活动框尺寸：高 = 一块大图标的边长（2 格），宽按活动图比例顺出来。</summary>
    private void UpdateActivityBoxSize()
    {
        if (_activityFrame is null)
        {
            return;
        }

        var height = ActivityRows * _cellSize - TileMargin * 2;
        var width = Math.Round(height * BannerAspect);
        _activityFrame.Height = height;
        _activityFrame.Width = width;
        if (_activityBox is not null)
        {
            // Canvas 定位要用框自己的尺寸，等测量回来就晚了
            _activityBox.Width = width;
            _activityBox.Height = height;
        }

        // 宽高变了（首张图打开后按真实比例修正），右边线仍要贴住大图右边线
        PlaceActivityBox();
    }

    /// <summary>
    /// 活动框（轮播图）的右边线贴在「大图的右边线」上：大图按原比例收紧后水平居中，
    /// 右边线不一定落在内容区最右侧，活动框要跟着它走，两条竖线才在一条线上。
    /// </summary>
    private void PlaceActivityBox()
    {
        if (_activityBox is null || _cellSize <= 0)
        {
            return;
        }

        // 大图框在 HeroHost 里水平居中：右边界 = (宿主宽度 + 自身宽度) / 2
        var canvasRight = _canvasColumns * _cellSize;
        var hostWidth = HeroHost.ActualWidth;
        var right = hostWidth > 0 && _heroFrame is { Width: > 0 }
            ? (hostWidth + _heroFrame.Width) / 2
            : canvasRight - TileMargin;

        Canvas.SetLeft(_activityBox, Math.Max(0, right - _activityBox.Width));
        Canvas.SetTop(_activityBox, TileMargin);
    }

    /// <summary>
    /// 图标带的起点：大图按原比例收紧后水平居中，带子左缘要落在它的左边线上；
    /// 大图占满整栏时这里是 0，跟原来的「贴左」完全一致。
    /// </summary>
    private double ComputeBandLeft()
    {
        var hostWidth = HeroHost.ActualWidth;
        if (_heroFrame is not { Width: > 0 } frame || hostWidth <= 0)
        {
            return 0;
        }
        return Math.Max(0, (hostWidth - frame.Width) / 2 - TileMargin);
    }

    /// <summary>带子右移之后还放得下几列：格子大小不变，列数会少一列左右。</summary>
    private int ComputeBandColumns(double bandLeft)
    {
        var hostWidth = HeroHost.ActualWidth;
        if (hostWidth <= 0 || _cellSize <= 0)
        {
            return Math.Max(1, _canvasColumns);
        }
        var fit = (int)Math.Floor((hostWidth - bandLeft) / _cellSize);
        return Math.Clamp(fit, 1, _canvasColumns);
    }

    /// <summary>
    /// 大图尺寸变了（窗口拉伸、或主视觉换图后修正比例）：活动框重贴右边线，
    /// 图标带的起点和可用列数也跟着变。真变了就整块重铺一次，免得轮播图压住图标、
    /// 或者带子还停在旧位置。
    /// </summary>
    private void SyncActivityBoxWithHero()
    {
        if (_activityBox is null)
        {
            return;
        }

        var beforeLeft = Canvas.GetLeft(_activityBox);
        PlaceActivityBox();
        var movedLeft = double.IsNaN(beforeLeft)
            || Canvas.GetLeft(_activityBox) < beforeLeft - 0.5;

        var bandLeft = ComputeBandLeft();
        var bandMoved = Math.Abs(bandLeft - _bandLeft) > 0.5
            || ComputeBandColumns(bandLeft) != _bandColumns;

        if (_buildingCanvas || (!movedLeft && !bandMoved))
        {
            return;
        }

        // 连续重铺的次数有限：极端窗口比例下宁可差几个像素，也不要来回抖
        if (_relayoutBudget <= 0)
        {
            return;
        }
        _relayoutBudget--;
        BuildGameCanvas();
    }

    private Border? _activityFrame;

    private Grid? _activityBox;

    private Grid? _slideStage;

    private Image? _slideA;

    private Image? _slideB;

    /// <summary>舞台上当前显示的是第几张：用来判断轮播往哪个方向滑。</summary>
    private int _slideBannerIndex;

    /// <summary>正在滑动中：这时再来一次就直接切，不排队。</summary>
    private bool _slideBusy;

    /// <summary>轮播换图：旧的滑出去、新的滑进来，方向按序号增减决定（首尾相接时反过来）。</summary>
    private async void OnBannerChanged()
    {
        var a = _slideA;
        var b = _slideB;
        var stage = _slideStage;
        if (a is null || b is null || stage is null)
        {
            return;
        }

        var count = ViewModel.Content.Banners.Count;
        var index = ViewModel.Content.SelectedBannerIndex;
        var delta = count == 0 ? 0 : Math.Abs(index - _slideBannerIndex) == 1
            ? index - _slideBannerIndex
            : -Math.Sign(index - _slideBannerIndex);
        _slideBannerIndex = index;

        var source = ViewModel.CurrentBanner;
        var width = stage.ActualWidth;
        if (source is null
            || a.Source is null
            || width <= 0
            || ReferenceEquals(a.Source, source)
            || _slideBusy)
        {
            // 没有可滑的宽度（框还没量出来）或上一次还没滑完：直接落到最新那张，不排队
            HardSwitch(a, b, source);
            return;
        }

        _slideBusy = true;
        var version = ++_slideVersion;
        var direction = delta < 0 ? -1 : 1;

        b.Source = source;

        // 新图还没解码出来时先等它，否则会滑进来一块空白
        if (source is BitmapImage bitmap && bitmap.PixelWidth <= 0)
        {
            var opened = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
            void OnOpened(object sender, RoutedEventArgs e) => opened.TrySetResult(true);
            b.ImageOpened += OnOpened;
            await Task.WhenAny(opened.Task, Task.Delay(TimeSpan.FromMilliseconds(320)));
            b.ImageOpened -= OnOpened;
            if (version != _slideVersion)
            {
                return;
            }
        }

        // 用合成层动画平移，GPU 上跑，不受 XAML 布局与依赖动画开关影响
        SlideVisual(b, (float)(direction * width), 0f);
        SlideVisual(a, 0f, (float)(-direction * width));

        await Task.Delay(SlideDuration + TimeSpan.FromMilliseconds(60));
        if (version != _slideVersion)
        {
            // 中途又换过图了，新的那次已经把画面收拾好
            return;
        }

        ResetVisual(a);
        ResetVisual(b);
        a.Source = source;
        b.Source = null;
        _slideBusy = false;
    }

    /// <summary>不走动画，直接把画面落到指定那张（首次铺图、宽度未知、连点时的兜底）。</summary>
    private void HardSwitch(Image a, Image b, BitmapImage? source)
    {
        _slideVersion++;
        _slideBusy = false;
        ResetVisual(a);
        ResetVisual(b);
        a.Source = source;
        b.Source = null;
    }

    /// <summary>把一张活动图从 from 平移到 to（单位 DIP，横向）。</summary>
    private static void SlideVisual(UIElement element, float from, float to)
    {
        var visual = ElementCompositionPreview.GetElementVisual(element);
        var compositor = visual.Compositor;
        visual.Offset = new Vector3(from, 0f, 0f);
        var animation = compositor.CreateScalarKeyFrameAnimation();
        animation.InsertKeyFrame(
            1f,
            to,
            compositor.CreateCubicBezierEasingFunction(new Vector2(0.16f, 0.84f), new Vector2(0.24f, 1f)));
        animation.Duration = SlideDuration;
        visual.StartAnimation("Offset.X", animation);
    }

    /// <summary>停掉平移并把元素放回原位，避免动画残值把下一张也带偏。</summary>
    private static void ResetVisual(UIElement element)
    {
        var visual = ElementCompositionPreview.GetElementVisual(element);
        visual.StopAnimation("Offset.X");
        visual.Offset = Vector3.Zero;
    }

    /// <summary>滑动时长：和系统其它切页动画一个量级。</summary>
    private static readonly TimeSpan SlideDuration = TimeSpan.FromMilliseconds(360);

    /// <summary>滑动代数：用来作废过期的收尾。</summary>
    private int _slideVersion;

    private static Button NavButton(string glyph, Brush background, Brush foreground) => new()
    {
        Width = 26,
        Height = 26,
        MinWidth = 0,
        Background = background,
        Foreground = foreground,
        BorderThickness = new Thickness(0),
        CornerRadius = new CornerRadius(0),
        Padding = new Thickness(0),
        Margin = new Thickness(6, 0, 6, 0),
        VerticalAlignment = VerticalAlignment.Center,
        Content = new FontIcon { Glyph = glyph, FontSize = 12 },
    };

    /// <summary>
    /// 大图区：正常时是等比收紧的大图框；外部游戏还没有 key art 时，
    /// 框会收起，中间用小图标占位（不影响框的宽高比，所以图标带不会跟着重排）。
    /// </summary>
    private Grid CreateHeroStage()
    {
        var stage = new Grid();
        stage.Children.Add(CreateHeroBox());

        var fallback = new Image
        {
            Width = 180,
            Height = 180,
            Stretch = Stretch.Uniform,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center,
            IsHitTestVisible = false,
        };
        fallback.SetBinding(Image.SourceProperty, OneWay("HeroFallbackIcon", ViewModel));
        fallback.SetBinding(UIElement.VisibilityProperty, OneWay("HeroFallbackVisibility", ViewModel));
        stage.Children.Add(fallback);
        return stage;
    }

    /// <summary>
    /// 大图显示框：当前区服的官方主视觉，按原比例完整显示、不裁切，框也跟着图的尺寸收紧，
    /// 图底下不垫任何压暗层；图还没到位时整块先不画（loading）。
    /// </summary>
    private Grid CreateHeroBox()
    {
        var box = new Grid
        {
            Margin = new Thickness(TileMargin),
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center,
        };

        var frame = new Border
        {
            BorderThickness = new Thickness(1),
            BorderBrush = (Brush)Application.Current.Resources["CardStrokeColorDefaultBrush"],
            Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent),
        };
        frame.SetBinding(UIElement.VisibilityProperty, OneWay("HeroVisibility", ViewModel));
        box.Children.Add(frame);
        _heroFrame = frame;

        var picture = new Image { Stretch = Stretch.Uniform };
        picture.SetBinding(Image.SourceProperty, OneWay("Hero", ViewModel));
        picture.ImageOpened += OnHeroImageOpened;
        frame.Child = picture;
        _heroPicture = picture;

        AutomationProperties.SetName(frame, "当前游戏主视觉");
        ApplyHeroSize();
        return box;
    }

    /// <summary>浮层离画面边界的呼吸位。</summary>
    private const double HeroInset = 10;


    private Border? _heroFrame;

    private Image? _heroPicture;

    /// <summary>主视觉的宽高比：图打开后按真实像素拿到，没拿到之前先用 16:9。</summary>
    private double _heroAspect = 16.0 / 9.0;

    /// <summary>主视觉的原始像素尺寸：用来避免把低分辨率图（比如方形图标兜底）拉伸放大。</summary>
    private int _heroPixelWidth;

    private int _heroPixelHeight;

    private void OnHeroImageOpened(object sender, RoutedEventArgs e)
    {
        if (sender is not Image image || image.Source is not BitmapImage bitmap
            || bitmap.PixelWidth <= 0 || bitmap.PixelHeight <= 0)
        {
            return;
        }

        var aspect = (double)bitmap.PixelWidth / bitmap.PixelHeight;
        if (Math.Abs(aspect - _heroAspect) < 0.001)
        {
            return;
        }
        _heroAspect = aspect;
        _heroPixelWidth = bitmap.PixelWidth;
        _heroPixelHeight = bitmap.PixelHeight;
        _relayoutBudget = 2;
        ApplyHeroSize();
    }

    /// <summary>把大图框收成「在可用区域里最大、且保持原比例」的尺寸，留白交给页面底色。</summary>
    private void ApplyHeroSize()
    {
        if (_heroFrame is null)
        {
            return;
        }

        // 已解码的缓存图（比如外部游戏的方形图标兜底）不会再触发 ImageOpened，
        // 这里直接从当前图片源补一次像素尺寸与宽高比。
        if (_heroPicture?.Source is BitmapImage source
            && source.PixelWidth > 0
            && source.PixelHeight > 0)
        {
            _heroAspect = (double)source.PixelWidth / source.PixelHeight;
            _heroPixelWidth = source.PixelWidth;
            _heroPixelHeight = source.PixelHeight;
        }

        var availableWidth = HeroHost.ActualWidth - TileMargin * 2;
        var availableHeight = HeroHost.ActualHeight - TileMargin * 2;
        if (availableWidth < 60 || availableHeight < 60)
        {
            return;
        }

        var width = availableWidth;
        var height = width / _heroAspect;
        if (height > availableHeight)
        {
            height = availableHeight;
            width = height * _heroAspect;
        }

        // 不放大：低分辨率素材（外部游戏的方形图标兜底）按原始像素显示，宁可小也别糊
        var scale = RootGrid.XamlRoot?.RasterizationScale ?? 1.0;
        if (_heroPixelWidth > 0 && _heroPixelHeight > 0)
        {
            var maxWidth = _heroPixelWidth / scale;
            var maxHeight = _heroPixelHeight / scale;
            if (width > maxWidth)
            {
                width = maxWidth;
                height = width / _heroAspect;
            }
            if (height > maxHeight)
            {
                height = maxHeight;
                width = height * _heroAspect;
            }
        }

        _heroFrame.Width = Math.Floor(width);
        _heroFrame.Height = Math.Floor(height);

        // 大图收窄/放宽后，轮播图的右边线要跟着重贴
        SyncActivityBoxWithHero();
    }

    private static Binding OneWay(string path, object source) => new()
    {
        Path = new PropertyPath(path),
        Source = source,
        Mode = BindingMode.OneWay,
    };

    private void TryApplyBackdrop()
    {
        try
        {
            SystemBackdrop = new MicaBackdrop();
        }
        catch
        {
            // 老系统没有 Mica：退回默认背景，不影响功能
        }
    }

    private void TrySetIcon()
    {
        try
        {
            AppWindow.SetIcon(Path.Combine(AppContext.BaseDirectory, "Assets", "app.ico"));
        }
        catch
        {
            // 图标缺失不影响启动
        }
    }

    private async void OnRootLoaded(object sender, RoutedEventArgs e)
    {
        RootGrid.Loaded -= OnRootLoaded;
        ResizeForCurrentDpi();
        // 初始焦点放在根容器上：否则第一个可聚焦的工具栏按钮会带一圈焦点框，看着像选中了「刷新」
        RootGrid.Focus(FocusState.Programmatic);
        BuildGameCanvas();
        await ViewModel.InitializeAsync();
        // 素材下来之后再铺一遍：图标缺省时用的是文字兜底，换成官方图标
        BuildGameCanvas();
    }

    /// <summary>
    /// 按当前缩放把窗口提到约 1330×820 DIP，并夹在屏幕工作区内。
    /// 宽度按「主视觉（高度封顶后的宽度）+ 信息栏 + 内边距」算，尽量不留横向空档：
    /// 大图左右留白越小，图标带的左边距也就越贴近窗口。
    /// </summary>
    private void ResizeForCurrentDpi()
    {
        try
        {
            var scale = RootGrid.XamlRoot?.RasterizationScale ?? 1.0;
            var area = DisplayArea.GetFromWindowId(AppWindow.Id, DisplayAreaFallback.Nearest);
            var desiredWidth = (int)(1330 * scale);
            var desiredHeight = (int)(820 * scale);
            var width = Math.Min(desiredWidth, area.WorkArea.Width - 40);
            var height = Math.Min(desiredHeight, area.WorkArea.Height - 40);
            AppWindow.Resize(new SizeInt32(width, height));
        }
        catch
        {
            // 拿不到显示器信息时保留默认尺寸
        }
    }

    /// <summary>轮播换图：从右侧平移滑入（约 220ms，缓出）。</summary>
    private void AnimateBannerSlide()
    {
        var animation = new DoubleAnimation
        {
            From = 34,
            To = 0,
            Duration = new Duration(TimeSpan.FromMilliseconds(220)),
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut },
        };
        Storyboard.SetTarget(animation, BannerShift);
        Storyboard.SetTargetProperty(animation, "X");
        var storyboard = new Storyboard();
        storyboard.Children.Add(animation);
        storyboard.Begin();

        var fade = new DoubleAnimation
        {
            From = 0.35,
            To = 1,
            Duration = new Duration(TimeSpan.FromMilliseconds(220)),
        };
        Storyboard.SetTarget(fade, BannerImage);
        Storyboard.SetTargetProperty(fade, "Opacity");
        var fadeStory = new Storyboard();
        fadeStory.Children.Add(fade);
        fadeStory.Begin();
    }

    /// <summary>切换游戏：大图与信息栏整体淡入（约 180ms），让切换有过渡而不是硬跳。</summary>
    private void AnimateGameSwitch()
    {
        foreach (var element in new FrameworkElement?[] { HeroHost, InfoPanel })
        {
            if (element is null)
            {
                continue;
            }
            var fade = new DoubleAnimation
            {
                From = 0.45,
                To = 1,
                Duration = new Duration(TimeSpan.FromMilliseconds(180)),
                EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut },
            };
            Storyboard.SetTarget(fade, element);
            Storyboard.SetTargetProperty(fade, "Opacity");
            var storyboard = new Storyboard();
            storyboard.Children.Add(fade);
            storyboard.Begin();
        }
    }

    /// <summary>全局设置（标题栏右上角菜单）。</summary>
    private async void OnGlobalSettingsClick(object sender, RoutedEventArgs e) => await ShowSettingsAsync();

    /// <summary>删除启动器：二次确认后清数据并安排删除程序目录，然后退出。</summary>
    private async Task DeleteLauncherAsync()
    {
        var ok = await ConfirmAsync(
            "删除启动器",
            "将删除 c2Lab 的程序文件（含 c2Lab.exe），以及本机的设置与素材缓存。\n\n"
                + "提示：不会删除任何已安装的游戏本体。\n\n确定要删除吗？",
            "确定删除");
        if (!ok)
        {
            return;
        }
        try
        {
            await ViewModel.DeleteAppAsync();
        }
        catch (CoreException ex)
        {
            await ShowMessageAsync("删除失败", ex.Message);
            return;
        }
        Application.Current.Exit();
    }

    /// <summary>三横线菜单：卸载当前这款游戏（优先走官方卸载程序）。</summary>
    private async void OnUninstallGameRequested(object? sender, TileViewModel tile)
    {
        var ok = await ConfirmAsync(
            $"卸载 {tile.Name}",
            $"将删除安装目录：\n{tile.InstallPathText}\n\n这个操作不可撤销，确定吗？",
            "卸载");
        if (!ok)
        {
            return;
        }
        try
        {
            var result = await ViewModel.UninstallGameAsync(tile);
            if (result?.Via == "uninstaller")
            {
                ViewModel.StatusText = $"已启动 {tile.Name} 的官方卸载程序";
                await ShowMessageAsync(
                    "已启动官方卸载程序",
                    $"{tile.Name} 自带的卸载程序已经打开，按它的提示完成即可。\n\n"
                        + "卸载完成后回到这里，磁贴会自动变成「未安装」。");
                return;
            }
            if (result?.Removed == true)
            {
                ViewModel.StatusText = $"已卸载 {tile.Name}";
                await ShowMessageAsync("卸载完成", $"已删除 {tile.Name} 的安装目录：\n{result.Path}");
                return;
            }
            // 没删干净：把卡住的原因说清楚，别让人以为已经好了
            ViewModel.StatusText = $"{tile.Name} 没有删干净";
            await ShowMessageAsync(
                "没有删干净",
                $"{tile.Name} 的安装目录还有文件没删掉（通常是被进程占用，或需要管理员权限）：\n"
                    + $"{result?.Path}\n\n"
                    + (string.IsNullOrWhiteSpace(result?.Failure) ? "" : $"原因：{result!.Failure}\n\n")
                    + "先关掉游戏 / 启动器再试一次，或者到目录里手动删除。");
        }
        catch (CoreException ex)
        {
            await ShowMessageAsync("卸载失败", ex.Message);
        }
    }

    private async Task ShowSettingsAsync()
    {
        var dialog = new SettingsDialog(
            WindowHandle,
            ViewModel.InstallRoot,
            ViewModel.Concurrency,
            ViewModel.DownloadLimitKbps)
        {
            XamlRoot = RootGrid.XamlRoot,
        };
        var choice = await dialog.ShowAsync();
        if (dialog.DeleteLauncherRequested)
        {
            await DeleteLauncherAsync();
            return;
        }
        if (choice != ContentDialogResult.Primary)
        {
            return;
        }
        try
        {
            await ViewModel.SaveSettingsAsync(
                dialog.InstallRoot,
                dialog.Concurrency,
                dialog.DownloadLimitKbps);
            ViewModel.StatusText = "设置已保存";
        }
        catch (CoreException ex)
        {
            await ShowMessageAsync("保存失败", ex.Message);
        }
    }

    /// <summary>主按钮只做「启动 / 安装 / 取消」；需要更新时走旁边的圆形按钮。</summary>
    private async void OnPrimaryRequested(object? sender, TileViewModel tile)
    {
        if (tile.IsInstalling)
        {
            await ViewModel.CancelAsync(tile);
            return;
        }
        if (tile.Installed)
        {
            if (tile.CanQuickUpdate)
            {
                await RunInstallAsync(tile, update: true);
                return;
            }
            await LaunchAsync(tile);
            return;
        }
        await RunInstallAsync(tile, update: false);
    }

    private void OnBannerOpenClick(object sender, RoutedEventArgs e) => ViewModel.OpenCurrentBanner();

    private void OnBannerPrevClick(object sender, RoutedEventArgs e) => ViewModel.Content.StepBanner(-1);

    private void OnBannerNextClick(object sender, RoutedEventArgs e) => ViewModel.Content.StepBanner(1);

    /// <summary>下载中的「取消下载」：交给 ViewModel 走 task.cancel，进度会停在当前值。</summary>
    private async void OnCancelDownloadRequested(object? sender, TileViewModel tile)
    {
        await ViewModel.CancelAsync(tile);
    }

    /// <summary>
    /// 头部「检查更新」：只查这一款的官方版本。
    /// 查到新版本 → 弹确认；确认后按钮立刻变成「更新」，点下去开始下载（下载中同一按钮是「取消」）。
    /// </summary>
    private async void OnCheckUpdateClick(object sender, RoutedEventArgs e)
    {
        if (ViewModel.SelectedTile is not { } tile || tile.IsInstalling)
        {
            return;
        }

        var latest = await ViewModel.CheckUpdateAsync(tile);
        if (latest is null)
        {
            return;
        }

        var message =
            $"{tile.Name} 官方最新版本是 {latest}。\n\n" +
            "要现在下载并更新吗？下载中可以随时点「取消」，已下载的部分会保留。";
        if (!await ConfirmAsync($"发现新版本 {latest}", message, "获取更新"))
        {
            return;
        }
        await RunInstallAsync(tile, update: tile.Installed);
    }

    private async Task LaunchAsync(TileViewModel tile)
    {
        try
        {
            await ViewModel.LaunchAsync(tile);
        }
        catch (CoreException ex) when (ex.Code == "elevation_required")
        {
            // 原神等客户端的 exe 清单要求管理员，普通启动必然 740
            var elevate = await ConfirmAsync(
                "需要管理员权限",
                $"{tile.Name} 的客户端要求以管理员身份运行。\n\n继续会弹出系统 UAC 授权窗口。",
                "以管理员身份启动");
            if (!elevate)
            {
                return;
            }
            try
            {
                await ViewModel.LaunchAsync(tile, asAdmin: true);
            }
            catch (CoreException retry)
            {
                await ShowMessageAsync("启动失败", retry.Message);
            }
        }
        catch (CoreException ex)
        {
            await ShowMessageAsync("启动失败", ex.Message);
        }
    }

    private async void OnRevealRequested(object? sender, TileViewModel tile)
    {
        try
        {
            await ViewModel.RevealAsync(tile);
        }
        catch (CoreException ex)
        {
            await ShowMessageAsync("打开目录失败", ex.Message);
        }
    }

    private async void OnPickPathRequested(object? sender, TileViewModel tile)
    {
        var path = await PickFolderAsync($"选择 {tile.Name} 的安装目录");
        if (path is null)
        {
            return;
        }
        var error = await ViewModel.SetPathAsync(tile, path);
        if (error is not null)
        {
            await ShowMessageAsync("目录不可用", error);
        }
    }

    private async Task RunInstallAsync(TileViewModel tile, bool update)
    {
        // 整包动辄几十 GB，先讲清楚要下多少、装到哪，避免点一下就开下
        if (!await ConfirmDownloadAsync(tile, update))
        {
            return;
        }

        try
        {
            await ViewModel.InstallAsync(tile, update);
            return;
        }
        catch (CoreException ex) when (ex.Code == "install_root_required")
        {
            var root = await PickFolderAsync("先选择一个安装根目录（每个游戏会建独立子目录）");
            if (root is null)
            {
                return;
            }
            await ViewModel.SaveSettingsAsync(
                root,
                ViewModel.Concurrency,
                ViewModel.DownloadLimitKbps);
        }
        catch (CoreException ex)
        {
            await ShowMessageAsync("安装未开始", ex.Message);
            return;
        }

        try
        {
            await ViewModel.InstallAsync(tile, update);
        }
        catch (CoreException retry)
        {
            await ShowMessageAsync("安装未开始", retry.Message);
        }
    }

    private IntPtr WindowHandle => WindowNative.GetWindowHandle(this);

    private async Task<string?> PickFolderAsync(string commitText)
    {
        var picker = new FolderPicker
        {
            CommitButtonText = commitText,
            SuggestedStartLocation = PickerLocationId.ComputerFolder,
        };
        picker.FileTypeFilter.Add("*");
        InitializeWithWindow.Initialize(picker, WindowHandle);
        var folder = await picker.PickSingleFolderAsync();
        return folder?.Path;
    }

    /// <summary>下载前的确认：说明体积与落点。取消则什么都不做。</summary>
    private async Task<bool> ConfirmDownloadAsync(TileViewModel tile, bool update)
    {
        // 文案不出现「更新」二字：需要新版时磁贴上是一个红点，这里说的是实际会装到哪个版本
        var action = update ? "覆盖安装" : "安装";
        var version = tile.DownloadVersion ?? tile.LatestVersion ?? "最新版本";
        var gap = tile.DownloadVersion is not null
            && tile.LatestVersion is not null
            && tile.DownloadVersion != tile.LatestVersion
                ? $"\n官方最新为 {tile.LatestVersion}，当前只能下到全量包 {tile.DownloadVersion}（增量包还没接）。"
                : string.Empty;
        var size = tile.SizeText == "—" ? "体积未知（以接口返回为准）" : $"约 {tile.SizeText}";
        var location = tile.Installed
            ? tile.InstallPath ?? ViewModel.InstallRoot
            : ViewModel.InstallRoot;

        var message =
            $"将{action} {tile.Name} {version}。\n\n" +
            $"需要下载：{size}\n" +
            $"安装位置：{(string.IsNullOrEmpty(location) ? "稍后选择" : location)}\n" +
            gap + "\n\n" +
            "下载过程中可以点「取消」中止，已下载的分卷会保留，下次接着下。";

        return await ConfirmAsync($"{action} {tile.Name}", message, "开始下载");
    }

    /// <summary>双按钮确认框：主按钮返回 true，关闭或取消返回 false。</summary>
    private async Task<bool> ConfirmAsync(string title, string message, string primaryText)
    {
        var dialog = new ContentDialog
        {
            Title = title,
            Content = new TextBlock { Text = message, TextWrapping = TextWrapping.Wrap },
            PrimaryButtonText = primaryText,
            CloseButtonText = "取消",
            DefaultButton = ContentDialogButton.Close,
            XamlRoot = RootGrid.XamlRoot,
        };
        return await dialog.ShowAsync() == ContentDialogResult.Primary;
    }

    private async Task ShowMessageAsync(string title, string message)
    {
        var dialog = new ContentDialog
        {
            Title = title,
            Content = new TextBlock { Text = message, TextWrapping = TextWrapping.Wrap },
            CloseButtonText = "知道了",
            XamlRoot = RootGrid.XamlRoot,
        };
        await dialog.ShowAsync();
    }

    /// <summary>文档/自检入口：等数据加载完，把界面渲染成 PNG，然后退出。</summary>
    /// <param name="switchRegion">为 true 时先切一次区服，自检切换后的名称 / 大图 / 信息栏。</param>
    /// <param name="mixTileSizes">为 true 时把第 2 块改成中图标、第 3 块改成小图标，自检大小混排。</param>
    /// <param name="selectSecond">为 true 时先选第二款游戏，自检选中态与主视觉跟着换。</param>
    /// <param name="selectKey">指定要选中的条目（如 nap_cn），自检红点 / 安装按钮。</param>
    public async Task CaptureThenExitAsync(
        string path,
        bool switchRegion = false,
        bool mixTileSizes = false,
        bool selectSecond = false,
        bool slideShot = false,
        string? selectKey = null)
    {
        await Task.Delay(TimeSpan.FromSeconds(10));
        // 网络慢的时候列表 / 图标 / 大图还没到，等真加载出来再拍，别拍到色块兜底
        for (var i = 0; i < 300; i++)
        {
            var ready = ViewModel.Groups.Count > 0
                && ViewModel.Content.HasContent
                && ViewModel.Hero is not null
                && ViewModel.Groups.All(group => group.Icon is not null);
            if (ready)
            {
                break;
            }
            if (i % 20 == 0)
            {
                Diagnostics.AppLog.Write(
                    $"等待素材 {i}: groups={ViewModel.Groups.Count} content={ViewModel.Content.HasContent} "
                    + $"hero={ViewModel.Hero is not null} "
                    + string.Join(",", ViewModel.Groups.Select(g => $"{g.Game}:{g.Icon is not null}")));
            }
            await Task.Delay(TimeSpan.FromMilliseconds(500));
        }
        await Task.Delay(TimeSpan.FromSeconds(3));

        if (selectKey is { Length: > 0 })
        {
            var pick = ViewModel.Groups.FirstOrDefault(group =>
                group.Regions.Any(item => string.Equals(item.Key, selectKey, StringComparison.OrdinalIgnoreCase)));            if (pick is not null)
            {
                ViewModel.SelectGroup(pick);
                await Task.Delay(TimeSpan.FromMilliseconds(1200));
            }
        }
        else if (selectSecond)
        {
            var pick = ViewModel.Groups.Skip(1).FirstOrDefault() ?? ViewModel.Groups.FirstOrDefault();
            if (pick is not null)
            {
                ViewModel.SelectGroup(pick);
                await Task.Delay(TimeSpan.FromMilliseconds(1200));
            }
        }

        if (mixTileSizes)
        {
            var groups = ViewModel.Groups.ToList();
            if (groups.Count > 1)
            {
                ViewModel.SetTileSize(groups[1], GameTileSize.Medium);
            }
            if (groups.Count > 2)
            {
                ViewModel.SetTileSize(groups[2], GameTileSize.Small);
            }
            if (groups.Count > 0)
            {
                ViewModel.SetTileSize(groups[0], GameTileSize.Large);
            }
            BuildGameCanvas();
            await Task.Delay(TimeSpan.FromMilliseconds(900));
        }

        if (switchRegion)
        {
            // 选一款有两个区服的，点信息栏头部的切换按钮，验证名称 / 大图 / 活动图都跟着换
            var group = ViewModel.Groups.FirstOrDefault(item => item.Regions.Count > 1)
                ?? ViewModel.Groups.FirstOrDefault();
            if (group is not null)
            {
                ViewModel.SelectGroup(group);
                ViewModel.ToggleRegion();
                await Task.Delay(TimeSpan.FromMilliseconds(1200));
            }
        }

        if (slideShot)
        {
            // 抓「滑动进行中」的一帧：翻到下一张后等 170ms 再拍；
            // 同时把两张图的合成层偏移打进日志，作为「动画确实在跑」的硬证据
            ViewModel.Content.StepBanner(1);
            await Task.Delay(TimeSpan.FromMilliseconds(170));
            if (_slideA is not null && _slideB is not null)
            {
                var offsetA = ElementCompositionPreview.GetElementVisual(_slideA).Offset.X;
                var offsetB = ElementCompositionPreview.GetElementVisual(_slideB).Offset.X;
                Diagnostics.AppLog.Write(
                    $"滑动探针: a={offsetA:F1} b={offsetB:F1} stage={_slideStage?.ActualWidth:F1}");
            }
        }

        var previous = RootGrid.Background;
        RootGrid.Background = ResolveBackground();
        await ScreenshotCapture.CaptureAsync(RootGrid, path);
        RootGrid.Background = previous;
        Close();
    }

    private static Brush ResolveBackground()
    {
        try
        {
            if (Application.Current.Resources["SolidBackgroundFillColorBaseBrush"] is Brush brush)
            {
                return brush;
            }
        }
        catch
        {
            // 主题资源缺失时退回纯色
        }
        return new SolidColorBrush(Microsoft.UI.Colors.Black);
    }
}
